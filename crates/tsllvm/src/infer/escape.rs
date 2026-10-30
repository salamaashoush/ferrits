//! Pass D: escape analysis. Which locals outlive the frame that made them,
//! which is what decides where a value can be stack-allocated.

use oxc_ast::AstKind;
use oxc_ast_visit::Visit;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use super::*;

/// What a body does with the references it is handed.
///
/// The caller's question is the one this answers: a value the caller owns and
/// hands over is still the caller's when the call returns, unless the callee
/// put it somewhere. A nominal class has a closed method set, so which of the
/// two it is, is decidable by reading the body.
#[derive(Clone, Default)]
pub(super) struct Escapes {
    /// The receiver outlives the call.
    keeps_this: bool,
    /// Argument `i` outlives the call. An index past the end is `true`: a
    /// `...rest` packs what it is given into an array, and a body this pass
    /// declined to read says nothing at all.
    keeps: Vec<bool>,
    /// The layout every `return` in this body builds on the spot: a class
    /// through `new`, or a shape through an object literal.
    ///
    /// Such a body has nothing to say about where the object lives: it cannot
    /// put one in its own frame, that frame being gone before the caller reads
    /// it, and nothing else in the body ever sees it. So the storage is the
    /// caller's, and `a.add(b)` costs an allocation only where the caller
    /// needed one anyway.
    fresh: Option<Ty>,
    /// The bodies this one's answers come from, where a `return` hands on what
    /// another call built. Each needs its own storage-taking variant, or this
    /// one has nothing to write into what it was given.
    delegates: Vec<String>,
    /// The body may answer with nothing, so the storage it was given may go
    /// unwritten and its variant says which it did.
    ///
    /// Only where the class owns nothing. The caller ends up holding either the
    /// storage or `undefined`, and one local that is sometimes an object and
    /// sometimes absent is not a frame object the release walk can read fields
    /// out of. Where there are no fields to release the question does not
    /// arise, and a geometry answer that may be absent is exactly that shape.
    fresh_opt: bool,
    /// The body's `...rest` array outlives the call or changes size: it is
    /// kept the way any argument is, written through a member, which is what
    /// grows it, or read through `arguments`. A body with no rest parameter
    /// answers `true` too, there being no array to place. What is false here
    /// is what lets a caller pack the array in its own frame.
    rest_escapes: bool,
}

impl Escapes {
    /// A body this pass did not read, or one it read and could not settle.
    /// Everything handed over is kept and nothing is answered freshly.
    fn unknown() -> Escapes {
        Escapes {
            keeps_this: true,
            keeps: Vec::new(),
            fresh: None,
            delegates: Vec::new(),
            fresh_opt: false,
            rest_escapes: true,
        }
    }

    fn keeps(&self, i: usize) -> bool {
        self.keeps.get(i).copied().unwrap_or(true)
    }
}

pub(super) type Summaries = HashMap<String, Escapes>;

/// What one walk of a body is asking about, and what it found.
///
/// The question is always the same shape: here is a set of references the
/// frame owns, which of them reach somewhere that outlives it. What varies is
/// where the set came from. The candidate pass asks it of the objects a body
/// builds; the summary pass asks it of the ones a body is handed.
struct Scan<'s> {
    cands: &'s HashMap<SymbolId, Site>,
    sums: &'s Summaries,
    escaped: HashSet<SymbolId>,
    /// The candidates that are arrays, which is the rest parameter under the
    /// summary pass. A write through a member of one is an escape: `push`
    /// and a store past the end grow the payload, and a payload in a frame
    /// cannot grow.
    arrays: HashSet<SymbolId>,
    /// `this` reached somewhere that outlives the frame. Only the summary pass
    /// asks, the receiver being one of the references in question there.
    this: bool,
    /// Allocations with no name, whose whole fate is the position they sit in:
    /// `a.add(new Vector2(2, 3))` builds one for the call and nothing else can
    /// ever see it. Empty during the summary rounds, where the answers those
    /// positions are read from are still moving.
    unnamed: Option<Vec<Site>>,
}

/// Every candidate a subtree so much as names.
///
/// This is what the walk falls back to for syntax it does not model. The
/// alternative default, that an unrecognised construct carries nothing out,
/// is a dangling pointer rather than a missed optimisation: a `try`, a
/// `switch` and a closure were each unmodelled and each promoted a value that
/// a global then held after the frame was gone.
struct Mentions<'x, 'a> {
    sem: &'x Semantic<'a>,
    /// This file's symbol numbering shifted into the program's, which is what
    /// every table in `Analysis` is keyed on.
    base: usize,
    out: Vec<SymbolId>,
    this: bool,
}

impl<'a> Visit<'a> for Mentions<'_, 'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(rid) = it.reference_id.get()
            && let Some(s) = self.sem.scoping().get_reference(rid).symbol_id()
        {
            self.out.push(SymbolId::from_usize(s.index() + self.base));
        }
    }
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.this = true;
    }
}

/// Whether every `return` in a body hands back an object built where it left,
/// and whether the body is one that can be emitted twice.
struct FreshCheck<'x, 'a> {
    inf: &'x Infer<'a>,
    sums: &'x Summaries,
    want: &'x Ty,
    /// The declared answer admits `undefined`, so a `return undefined` is one
    /// of the shapes rather than the end of the question.
    optional: bool,
    ok: bool,
    seen: usize,
    delegates: Vec<String>,
}

impl<'a> FreshCheck<'_, 'a> {
    /// The three ways a `return` can answer with an object nothing has had a
    /// chance to keep: build one, hand on what a body that does the same built,
    /// or choose between two of those.
    fn answers_fresh(&mut self, e: &Expression<'a>) -> bool {
        match e {
            // Not one whose constructor hands `this` to something that keeps
            // it: the object is reachable from there, so no caller's frame can
            // be where it lives.
            Expression::NewExpression(n) => {
                matches!(self.want, Ty::Class(d) if self.inf.new_class_name(n).as_deref() == Some(d))
                    && !self.inf.ctor_keeps_this(self.inf.new_class_name(n).as_deref().unwrap_or(""), self.sums)
            }
            // A literal written out in full, each property a name and a
            // value: a spread, a computed key or an accessor is a literal the
            // caller's storage cannot be built into one field at a time.
            Expression::ObjectExpression(o) => {
                matches!(self.want, Ty::Shape(_))
                    && self.inf.ty_at(o.node_id()).inner() == self.want
                    && o.properties.iter().all(|p| match p {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            !p.computed && !p.method && p.kind == PropertyKind::Init
                        }
                        ObjectPropertyKind::SpreadProperty(_) => false,
                    })
            }
            Expression::CallExpression(c) => {
                let Some(key) = self.inf.callee_key(c) else { return false };
                let Some(sum) = self.sums.get(&key) else { return false };
                if sum.fresh.as_ref() != Some(self.want) {
                    return false;
                }
                // A body that may answer with nothing cannot stand in for one
                // that may not, and this pass does not thread the flag through
                // a hand-off.
                if sum.fresh_opt {
                    return false;
                }
                self.delegates.push(key);
                true
            }
            // `undefined`, which is a name rather than a literal.
            Expression::Identifier(id)
                if self.optional
                    && id.name == "undefined"
                    && self.inf.sym_of(id).is_none() => true,
            Expression::ConditionalExpression(c) => {
                // Both, and in this order: `answers_fresh` records what it
                // found, so short-circuiting would leave one arm's delegate
                // out of the list that decides which variants are emitted.
                let a = self.answers_fresh(&c.consequent);
                let b = self.answers_fresh(&c.alternate);
                a && b
            }
            Expression::ParenthesizedExpression(p) => self.answers_fresh(&p.expression),
            Expression::TSAsExpression(p) => self.answers_fresh(&p.expression),
            Expression::TSSatisfiesExpression(p) => self.answers_fresh(&p.expression),
            Expression::TSNonNullExpression(p) => self.answers_fresh(&p.expression),
            _ => false,
        }
    }
}

impl<'a> Visit<'a> for FreshCheck<'_, 'a> {
    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.seen += 1;
        match &it.argument {
            Some(e) if self.answers_fresh(e) => {}
            _ => self.ok = false,
        }
        oxc_ast_visit::walk::walk_return_statement(self, it);
    }
    fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {
        self.ok = false;
    }
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {
        self.ok = false;
    }
    fn visit_class(&mut self, _: &Class<'a>) {
        self.ok = false;
    }
}

/// One body a call site can name, with the key its signature is filed under.
pub(super) struct Callable<'a> {
    pub(super) key: String,
    pub(super) file: FileId,
    pub(super) func: &'a Function<'a>,
    ret: Ty,
    /// The type scope the body is read under: an instantiation of a generic
    /// function is the declaration's body under the scope the checker typed
    /// that instantiation in, and is a callable of its own under its own key.
    pub(super) scope: u32,
}

/// What reading one body's `return`s found: the class its answers are built
/// out of, the bodies it hands the building on to, and whether it may answer
/// with nothing at all.
#[derive(Default)]
struct Fresh {
    storage: Option<Ty>,
    delegates: Vec<String>,
    optional: bool,
}

/// A body with a frame of its own, which is what the question is asked once
/// per. A concise arrow has an expression where the others have statements,
/// and that expression is its answer rather than a value it throws away.
enum Scope<'a> {
    Block(&'a [Statement<'a>]),
    Answer(&'a Expression<'a>),
}

/// Where a frame-local object comes from.
#[derive(Clone, PartialEq)]
enum Site {
    /// The `new` that built it.
    New(NodeId),
    /// The call that built one and handed it back, the body that did, the
    /// layout of the storage, and whether that body may answer with nothing.
    Call(NodeId, String, Ty, bool),
    /// The call whose rest array the callee neither keeps nor resizes.
    Rest(NodeId),
}

impl<'a> Infer<'a> {
    /// A `const p = new C(...)` whose every use is a field access cannot outlive
    /// its frame, so it becomes an `alloca` and SROA usually deletes it
    /// outright. Nominal class types are what make this cheap: the set of
    /// operations that can be applied to a `C` is closed and known, so
    /// "every use is a field access" is decidable by inspection.
    ///
    /// A call is where that stops being local. `a.add(b)` hands `a` over as a
    /// receiver and `b` as an argument, and whether either survives the call is
    /// a question about `add` rather than about this line. So the bodies are
    /// read first, once each, and what they do with what they are handed is
    /// what the walk below consults.
    pub fn escape_all(&mut self) {
        self.escape_callees.get_mut().clear();
        let (sums, bodies) = self.escape_summaries();
        let holds = self.hold_summaries(&bodies, &sums);
        self.a.rest_read_only = sums.iter().filter(|(_, e)| !e.rest_escapes).map(|(k, _)| k.clone()).collect();
        for f in self.code.clone() {
            self.file = f;
            let p = self.graph.unit(f).program;
            self.escape_program(p, &sums, &holds);
        }
        self.escape_callees.get_mut().clear();
    }

    fn escape_program(&mut self, program: &'a Program<'a>, sums: &Summaries, holds: &super::groups::HoldSums) {
        // Every body in the file, taken from the node table rather than by
        // walking the declarations, so a lambda and a function nested in
        // another are each a frame of their own. Reached the other way they
        // were syntax the enclosing walk had to be conservative about, and
        // nothing inside one was ever placed.
        //
        // The enclosing walk stays conservative about them, which is a
        // different question: a local of *its* named inside a body that may
        // outlive it has left.
        let mut bodies: Vec<Scope<'a>> = Vec::new();
        for node in self.sem().nodes().iter() {
            match node.kind() {
                AstKind::Function(f) => {
                    if suspends(f) {
                        continue;
                    }
                    if let Some(b) = &f.body {
                        bodies.push(Scope::Block(&b.statements));
                    }
                }
                AstKind::ArrowFunctionExpression(a) => {
                    if a.r#async {
                        continue;
                    }
                    match &a.body {
                        ArrowFunctionBody::FunctionBody(b) => {
                            bodies.push(Scope::Block(&b.statements))
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                bodies.push(Scope::Answer(e));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // A body is typed once per instantiation of whatever generic encloses
        // it, a method of `Context<E>` under each `E`, and only there: walked
        // under the program's own scope it had no types at all, and nothing in
        // a generic class was ever placed. Placement is recorded by node, so
        // one body's instances share it, and a site goes in the frame only
        // where every instance's walk puts it there.
        let probes: Vec<Option<NodeId>> = bodies.iter().map(first_expression).collect();
        let typed_in = self.scopes_typing(&probes);
        let outer = self.scope;
        for (b, probe) in bodies.into_iter().zip(probes) {
            let Some(probe) = probe else { continue };
            let mut agreed: Option<Vec<Site>> = None;
            for &scope in typed_in.get(&probe).map(Vec::as_slice).unwrap_or_default() {
                self.scope = scope;
                let sites = match b {
                    Scope::Block(stmts) => self.escape_body(stmts, sums, holds),
                    Scope::Answer(e) => self.escape_answer(e, sums),
                };
                agreed = Some(match agreed {
                    None => sites,
                    Some(prev) => prev.into_iter().filter(|s| sites.contains(s)).collect(),
                });
            }
            self.scope = outer;
            for site in agreed.unwrap_or_default() {
                self.keep_in_frame(site, sums);
            }
        }
        let top: Vec<&Statement<'a>> = crate::loader::top_level(&program.body)
            .into_iter()
            .filter_map(|t| match t {
                crate::loader::Top::Stmt(s) => Some(s),
                _ => None,
            })
            .collect();
        // Under a browser the top level is a coroutine, `main.body` in
        // `build_top_level`, and a body that suspends keeps nothing in its
        // frame, the rule `suspends` applies to every other one: it is
        // re-entered on a stack that is not the one it left. A `Holder`
        // built at the top level and read after an `await` was whatever the
        // new stack held, which printed as fifty-two million.
        if self.a.target.browser {
            return;
        }
        for site in self.escape_slice(&top, sums, holds) {
            self.keep_in_frame(site, sums);
        }
    }

    /// The scopes each probed node was typed in: the program's own where the
    /// unscoped table has it, and every instance scope that typed it.
    fn scopes_typing(&self, probes: &[Option<NodeId>]) -> HashMap<NodeId, Vec<u32>> {
        let wanted: HashSet<NodeId> = probes.iter().flatten().copied().collect();
        let mut out: HashMap<NodeId, Vec<u32>> = HashMap::default();
        for node in &wanted {
            if self.a.ty.contains_key(node) {
                out.entry(*node).or_default().push(0);
            }
        }
        for (scope, node) in self.a.scoped_ty.keys() {
            if wanted.contains(node) {
                out.entry(*node).or_default().push(*scope);
            }
        }
        for scopes in out.values_mut() {
            scopes.sort_unstable();
            scopes.dedup();
        }
        out
    }

    fn escape_body(&mut self, stmts: &'a [Statement<'a>], sums: &Summaries, holds: &super::groups::HoldSums) -> Vec<Site> {
        let refs: Vec<&Statement<'a>> = stmts.iter().collect();
        self.escape_slice(&refs, sums, holds)
    }

    /// A concise arrow, whose one expression is what it answers with. Nothing
    /// is declared, so there is nothing to name; what the walk is here for is
    /// the allocations written inside it, which a chain in this position is
    /// made of.
    fn escape_answer(&mut self, e: &'a Expression<'a>, sums: &Summaries) -> Vec<Site> {
        let cands: HashMap<SymbolId, Site> = HashMap::default();
        let mut sc = Scan {
            cands: &cands,
            sums,
            escaped: HashSet::default(),
            arrays: HashSet::default(),
            this: false,
            unnamed: Some(Vec::new()),
        };
        self.esc_expr(e, &mut sc, true);
        sc.unnamed.take().unwrap_or_default()
    }

    fn escape_slice(&mut self, stmts: &[&'a Statement<'a>], sums: &Summaries, holds: &super::groups::HoldSums) -> Vec<Site> {
        let mut cands: HashMap<SymbolId, Site> = HashMap::default();
        for s in stmts {
            self.collect_candidates(s, sums, &mut cands);
        }
        let mut sc = Scan {
            cands: &cands,
            sums,
            escaped: HashSet::default(),
            arrays: HashSet::default(),
            this: false,
            unnamed: Some(Vec::new()),
        };
        for s in stmts {
            self.scan_escapes(s, &mut sc);
        }
        let Scan { escaped, unnamed, .. } = sc;
        let mut kept = unnamed.unwrap_or_default();
        for (sym, site) in cands {
            // A binding read from inside any function becomes a module global,
            // and a module global outlives every frame and is never dropped.
            // So it is not only that the pointer would dangle: what it holds
            // would never be released either, which is what a leak of one
            // array under an object that was never allocated looks like.
            if escaped.contains(&sym) || self.a.captured.contains(&sym) {
                continue;
            }
            kept.push(site);
        }
        // What one object's walk calls an escape may be a store into another
        // object of the same group, which dies with it: a request and a
        // response that point at each other, and the closures over both.
        let first = self.a.stack_group.values().max().map_or(0, |m| m + 1);
        for (node, group) in self.frame_groups(stmts, holds, sums, first) {
            if kept.contains(&Site::New(node)) {
                continue;
            }
            self.a.stack_group.insert(node, group);
            kept.push(Site::New(node));
        }
        kept
    }

    fn keep_in_frame(&mut self, site: Site, sums: &Summaries) {
        match site {
            Site::New(node) => {
                self.a.stack_new.insert(node);
            }
            Site::Call(node, func, storage, optional) => {
                self.a
                    .stack_call
                    .insert(node, StackCall { func: func.clone(), storage, optional });
                self.need_out_body(func, sums);
            }
            Site::Rest(node) => {
                self.a.stack_rest.insert(node);
            }
        }
    }

    /// A body that takes its answer's storage as a parameter, and everything it
    /// hands that storage on to.
    fn need_out_body(&mut self, key: String, sums: &Summaries) {
        let mut queue = vec![key];
        while let Some(k) = queue.pop() {
            if !self.a.out_bodies.insert(k.clone()) {
                continue;
            }
            if let Some(e) = sums.get(&k) {
                queue.extend(e.delegates.iter().cloned());
            }
        }
    }

    /// What every body in the program does with the references it is handed.
    ///
    /// Optimistic to a fixpoint: nothing is kept until a body is read that
    /// keeps it, and one round's answer feeds the next, so an escape three
    /// calls deep still arrives. Monotone, so it settles; a program that has
    /// not settled by the cap is answered pessimistically rather than left
    /// half-propagated, which would be a stack address in a global.
    fn escape_summaries(&mut self) -> (Summaries, Vec<Callable<'a>>) {
        let mut bodies: Vec<Callable<'a>> = Vec::new();
        for f in self.code.clone() {
            self.file = f;
            let p = self.graph.unit(f).program;
            self.collect_callables(p, &mut bodies);
        }
        // A name two bodies answer to is a name this pass cannot decide, so it
        // decides nothing about it.
        let mut seen: HashSet<&str> = HashSet::default();
        let ambiguous: Vec<String> = bodies
            .iter()
            .filter(|c| !seen.insert(c.key.as_str()))
            .map(|c| c.key.clone())
            .collect();
        let mut sums: Summaries = Summaries::default();
        for c in &bodies {
            let e = sums.entry(c.key.clone()).or_default();
            // Sized to the parameters from the start, because an entry past
            // the end reads as kept. With every summary empty in the first
            // round, an argument handed on to another body was kept by that
            // round's reading and, `keeps` only ever growing, never let go:
            // `t.draw(new V())` whose body is `f(this.raw, at)` heap-allocated
            // what a direct `f(r, new V())` kept in the frame.
            let params = c.func.params.items.len();
            if e.keeps.len() < params {
                e.keeps.resize(params, false);
            }
        }
        for k in &ambiguous {
            sums.insert(k.clone(), Escapes::unknown());
        }
        // The two halves move in opposite directions and both are monotone.
        // Nothing is kept until a body is read that keeps it, so `keeps` starts
        // empty and grows; nothing answers freshly until it is proved to, so
        // `fresh` starts absent and grows. A body that hands on what another
        // built is why the second one iterates at all.
        for _ in 0..64 {
            let mut round: Vec<(usize, Escapes, Fresh)> = Vec::new();
            for (i, c) in bodies.iter().enumerate() {
                if ambiguous.contains(&c.key) {
                    continue;
                }
                self.file = c.file;
                let saved_scope = std::mem::replace(&mut self.scope, c.scope);
                let e = self.body_escapes(c.func, &sums);
                let fresh = self.body_fresh(c.func, &c.ret, &sums);
                self.scope = saved_scope;
                round.push((i, e, fresh));
            }
            let mut changed = false;
            for (i, e, fresh) in round {
                let cur = sums.get_mut(&bodies[i].key).expect("summary for a collected body");
                if e.keeps_this && !cur.keeps_this {
                    cur.keeps_this = true;
                    changed = true;
                }
                if cur.keeps.len() < e.keeps.len() {
                    cur.keeps.resize(e.keeps.len(), false);
                }
                for (slot, k) in e.keeps.iter().enumerate() {
                    if *k && !cur.keeps[slot] {
                        cur.keeps[slot] = true;
                        changed = true;
                    }
                }
                if fresh.storage.is_some() {
                    changed |= cur.fresh.is_none();
                    cur.fresh = fresh.storage;
                    cur.delegates = fresh.delegates;
                    cur.fresh_opt = fresh.optional;
                }
                if e.rest_escapes && !cur.rest_escapes {
                    cur.rest_escapes = true;
                    changed = true;
                }
            }
            if !changed {
                self.unfresh_kept(&mut sums);
                return (sums, bodies);
            }
        }
        for e in sums.values_mut() {
            *e = Escapes::unknown();
        }
        (sums, bodies)
    }

    /// Takes back a fresh answer whose class's constructor hands `this` out.
    ///
    /// A body is read as answering fresh in whatever round proves it, and a
    /// constructor's `keeps_this` may only settle rounds later, so the two are
    /// reconciled once both have: a body that builds such a class, or hands
    /// on what one built, answers into the heap.
    fn unfresh_kept(&self, sums: &mut Summaries) {
        loop {
            let gone: Vec<String> = sums
                .iter()
                .filter(|(_, e)| {
                    let built = matches!(&e.fresh, Some(Ty::Class(d)) if self.ctor_keeps_this(d, sums));
                    let handed = e.fresh.is_some()
                        && e.delegates.iter().any(|k| sums.get(k).is_none_or(|d| d.fresh.is_none()));
                    built || handed
                })
                .map(|(k, _)| k.clone())
                .collect();
            if gone.is_empty() {
                return;
            }
            for k in gone {
                if let Some(e) = sums.get_mut(&k) {
                    e.fresh = None;
                }
            }
        }
    }

    /// Every body in this file a call site can resolve to by name.
    ///
    /// A generic one is left out. Its instantiations each compile to a body of
    /// their own under a name this does not have, so a summary filed under the
    /// declaration's name would be read by a call that runs different code.
    fn collect_callables(&self, program: &'a Program<'a>, out: &mut Vec<Callable<'a>>) {
        let top = crate::loader::top_level(&program.body);
        // An instantiation is the declaration's body under the scope it was
        // typed in, filed under the key the call sites resolve to, so a call
        // to `pair<number>` reads what that body does with numbers.
        for inst in &self.a.instances {
            if inst.file != self.file {
                continue;
            }
            let Some(f) = top.iter().filter_map(|t| t.as_fn()).find(|f| f.node_id() == inst.node) else {
                continue;
            };
            if f.body.is_none() {
                continue;
            }
            let Some(sig) = self.a.fns.get(&inst.key) else { continue };
            out.push(Callable {
                key: sig.ll_name.clone(),
                file: self.file,
                func: f,
                ret: sig.ret.clone(),
                scope: inst.scope,
            });
        }
        // A method with type parameters of its own is a member per set of
        // them, the declaration's body under the scope that instance was
        // typed in: `emit<"data">` is read for what it does with its rest.
        for inst in &self.a.method_instances {
            if inst.file != self.file {
                continue;
            }
            let Some(sig) = self.a.classes.get(&inst.class).and_then(|ci| ci.methods.get(&inst.member)) else {
                continue;
            };
            let found = top.iter().filter_map(|t| t.as_class()).flat_map(|(c, _)| c.body.body.iter()).find_map(|el| match el {
                ClassElement::MethodDefinition(m) if m.node_id() == inst.node => Some(&*m.value),
                _ => None,
            });
            let Some(f) = found.filter(|f| f.body.is_some()) else { continue };
            out.push(Callable { key: sig.ll_name.clone(), file: self.file, func: f, ret: sig.ret.clone(), scope: inst.scope });
        }
        // An instance of a generic class is the declaration's members under
        // the instance's scope, filed under the instance's keys, which is
        // what a call through a value of it resolves to.
        for inst in &self.a.class_instances {
            if inst.file != self.file {
                continue;
            }
            let (Some(c), Some(info)) = (self.graph.unit(self.file).class_at(inst.node), self.a.classes.get(&inst.key)) else {
                continue;
            };
            self.class_callables(c, info, inst.scope, out);
        }
        for stmt in top {
            match stmt {
                crate::loader::Top::Fn(f) => {
                    if f.type_parameters.is_some() || f.body.is_none() {
                        continue;
                    }
                    let Some(name) = f.id.as_ref().map(|i| i.name.as_str()) else { continue };
                    let Some(sig) = self.fn_sig(name) else { continue };
                    out.push(Callable {
                        key: sig.ll_name.clone(),
                        file: self.file,
                        func: f,
                        ret: sig.ret.clone(),
                        scope: self.scope,
                    });
                }
                // A generic arrow is a generic function, and the sentence
                // above about leaving one out is why this is skipped whole.
                crate::loader::Top::Arrow(..) => continue,
                crate::loader::Top::Class(c, name) => {
                    if c.type_parameters.is_some() {
                        continue;
                    }
                    let Some(info) = self.class_key(name).and_then(|k| self.a.classes.get(k))
                    else {
                        continue;
                    };
                    self.class_callables(c, info, self.scope, out);
                }
                crate::loader::Top::Stmt(_) => {}
            }
        }
    }

    /// One class's bodies, read under `scope`: the scope it was typed in,
    /// which for an instance of a generic class is the instance's own.
    fn class_callables(&self, c: &'a Class<'a>, info: &ClassInfo, scope: u32, out: &mut Vec<Callable<'a>>) {
        for el in &c.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            if m.value.body.is_none() {
                continue;
            }
            let name = match &m.key {
                PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                PropertyKey::PrivateIdentifier(id) => format!("#{}", id.name),
                _ => continue,
            };
            // A method with type parameters of its own is one
            // member per set of arguments, under a mangled name.
            // A summary filed under the written one would be read
            // by a call that runs a different body.
            if m.value.type_parameters.is_some() {
                continue;
            }
            if m.r#static {
                // A static has no receiver, so `keeps_this` never
                // comes up and its parameters are its own.
                let Some(sig) = self.a.static_method(&info.name, &name)
                else {
                    continue;
                };
                out.push(Callable {
                    key: sig.ll_name.clone(),
                    file: self.file,
                    func: &m.value,
                    ret: sig.ret.clone(),
                    scope,
                });
                continue;
            }
            let table = match m.kind {
                MethodDefinitionKind::Method => &info.methods,
                MethodDefinitionKind::Get => &info.getters,
                MethodDefinitionKind::Set => &info.setters,
                // Read for whether it lets `this` out, under a key
                // no call names: `new` is where it is asked.
                MethodDefinitionKind::Constructor => {
                    out.push(Callable {
                        key: ctor_key(&info.name),
                        file: self.file,
                        func: &m.value,
                        ret: Ty::Void,
                        scope,
                    });
                    continue;
                }
            };
            let Some(sig) = table.get(&name) else { continue };
            // An inherited member's signature belongs to the class
            // that declared it, and so does its body.
            if !sig.ll_name.starts_with(&format!("@ts.{}.", info.name)) {
                continue;
            }
            out.push(Callable {
                key: sig.ll_name.clone(),
                file: self.file,
                func: &m.value,
                ret: sig.ret.clone(),
                scope,
            });
        }
    }

    /// The class a body builds every one of its answers out of, if it does.
    ///
    /// Every `return` has to be a `new` of the declared return class and
    /// nothing else, which is what makes the object unaliased: it comes into
    /// existence at the point it leaves, so nothing in the body has had a
    /// chance to keep it. The body must also hold no lambda and no nested
    /// declaration, because it is emitted a second time and a lifted function
    /// emitted twice is two definitions of one symbol.
    fn body_fresh(
        &self,
        f: &'a Function<'a>,
        ret: &Ty,
        sums: &Summaries,
    ) -> Fresh {
        let none = Fresh::default();
        if suspends(f) {
            return none;
        }
        let (storage, optional) = match ret {
            Ty::Class(_) | Ty::Shape(_) => (ret.clone(), false),
            // `T | undefined` and nothing else: `| null` would need the caller
            // to know which absence it was handed, and one absent answer is
            // what the shape is for.
            Ty::Opt(inner, n) if n.undef && !n.null => match &**inner {
                Ty::Class(_) | Ty::Shape(_) => ((**inner).clone(), true),
                _ => return none,
            },
            _ => return none,
        };
        let counted_fields: Vec<Ty> = match &storage {
            Ty::Class(d) => {
                let Some(info) = self.a.classes.get(d) else { return none };
                // A class in a hierarchy is released through its vtable, and
                // that path ends in `ts_free` on the block. Handing a caller's
                // frame slot to it is a double free, which is what lifting
                // this line produced: the TUI golden scenes died in `free():
                // double free detected in tcache 2` before any of them drew a
                // frame. The receiver of such a call may still stay in the
                // frame; it is the storage for the *answer* that cannot,
                // because only the answer is released as an object.
                if info.polymorphic || info.is_abstract || !info.has_ctor {
                    return none;
                }
                info.fields.iter().map(|f| f.ty.clone()).collect()
            }
            Ty::Shape(i) => {
                let Some(shape) = self.a.shapes.get(*i as usize) else { return none };
                shape.fields.iter().map(|f| f.ty.clone()).collect()
            }
            _ => return none,
        };
        // See `Escapes::fresh_opt`: an answer that may be absent is a local
        // that is sometimes an object, and the release walk reads fields out
        // of a frame object without asking whether it is there.
        if optional && counted_fields.iter().any(crate::mir::rc_managed) {
            return none;
        }
        let Some(body) = f.body.as_ref() else { return none };
        let mut v = FreshCheck {
            inf: self,
            sums,
            want: &storage,
            optional,
            ok: true,
            seen: 0,
            delegates: Vec::new(),
        };
        v.visit_function_body(body);
        let (ok, seen, delegates) = (v.ok, v.seen, v.delegates);
        if ok && seen > 0 {
            Fresh { storage: Some(storage), delegates, optional }
        } else {
            none
        }
    }

    /// Which of the references one body is handed outlive the call.
    fn body_escapes(&self, f: &'a Function<'a>, sums: &Summaries) -> Escapes {
        let Some(body) = &f.body else { return Escapes::unknown() };
        // A body that suspends is re-entered on a stack that is not the one it
        // left, so nothing about where its locals live carries over.
        if suspends(f) {
            return Escapes::unknown();
        }
        let mut cands: HashMap<SymbolId, Site> = HashMap::default();
        let mut slots: Vec<Option<SymbolId>> = Vec::new();
        for p in &f.params.items {
            let sym = match &p.pattern {
                // A parameter property is stored into the instance before
                // the body runs, with no statement for this walk to read.
                _ if super::decl::is_param_property(p) => None,
                BindingPattern::BindingIdentifier(id) => self.binding_sym(id),
                // A pattern binds pieces of the argument rather than the
                // argument, and following which piece is which is not what
                // this pass does.
                _ => None,
            };
            if let Some(s) = sym {
                cands.insert(s, Site::New(NodeId::DUMMY));
            }
            slots.push(sym);
        }
        // The rest array is a candidate of its own: what the caller wants to
        // know is whether the body keeps or resizes the array, which is the
        // same walk with member writes counted as escapes.
        let rest_sym = f.params.rest.as_ref().and_then(|r| match &r.rest.argument {
            BindingPattern::BindingIdentifier(id) => self.binding_sym(id),
            _ => None,
        });
        let mut arrays: HashSet<SymbolId> = HashSet::default();
        if let Some(s) = rest_sym {
            cands.insert(s, Site::New(NodeId::DUMMY));
            arrays.insert(s);
        }
        let mut sc = Scan {
            cands: &cands,
            sums,
            escaped: HashSet::default(),
            arrays,
            this: false,
            unnamed: None,
        };
        for s in &body.statements {
            self.scan_escapes(s, &mut sc);
        }
        // A rest parameter is an array built out of what it was handed, so
        // everything from there on is kept whatever the body then does.
        let rest = f.params.rest.is_some();
        // `arguments` reads the rest array back through a route this walk
        // does not model.
        let rest_escapes = match rest_sym {
            Some(s) => sc.escaped.contains(&s) || uses_arguments(body),
            None => true,
        };
        Escapes {
            keeps_this: sc.this,
            // A parameter held as a witness or read as a view keeps what it
            // was handed whatever the body does: the caller's conversion wraps
            // the value in a witness holding a reference to it, and releasing
            // that witness releases the value, so it cannot live in a frame.
            keeps: slots
                .iter()
                .map(|s| match s {
                    Some(sym) => {
                        rest || sc.escaped.contains(sym)
                            || self.a.var_ty.get(sym).is_some_and(|t| match t.inner() {
                                Ty::Iface(_) => true,
                                Ty::Shape(i) => self.a.viewed.contains(i) || self.viewed.borrow().contains(i),
                                _ => false,
                            })
                    }
                    None => true,
                })
                .collect(),
            fresh: None,
            delegates: Vec::new(),
            fresh_opt: false,
            rest_escapes,
        }
    }

    fn collect_candidates(
        &self,
        s: &'a Statement<'a>,
        sums: &Summaries,
        out: &mut HashMap<SymbolId, Site>,
    ) {
        match s {
            Statement::VariableDeclaration(d) => {
                if d.kind != VariableDeclarationKind::Const {
                    return;
                }
                for x in &d.declarations {
                    let BindingPattern::BindingIdentifier(id) = &x.id else { continue };
                    let Some(init) = &x.init else { continue };
                    let Some(sym) = self.binding_sym(id) else { continue };
                    if let Some(site) = self.allocation_site(init, sums) {
                        out.insert(sym, site);
                    }
                }
            }
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.collect_candidates(x, sums, out);
                }
            }
            Statement::IfStatement(i) => {
                self.collect_candidates(&i.consequent, sums, out);
                if let Some(a) = &i.alternate {
                    self.collect_candidates(a, sums, out);
                }
            }
            Statement::WhileStatement(w) => self.collect_candidates(&w.body, sums, out),
            Statement::DoWhileStatement(w) => self.collect_candidates(&w.body, sums, out),
            Statement::LabeledStatement(l) => self.collect_candidates(&l.body, sums, out),
            Statement::ForStatement(f) => self.collect_candidates(&f.body, sums, out),
            Statement::ForOfStatement(f) => self.collect_candidates(&f.body, sums, out),
            Statement::ForInStatement(f) => self.collect_candidates(&f.body, sums, out),
            Statement::SwitchStatement(s) => {
                for c in &s.cases {
                    for x in &c.consequent {
                        self.collect_candidates(x, sums, out);
                    }
                }
            }
            Statement::TryStatement(t) => {
                for x in &t.block.body {
                    self.collect_candidates(x, sums, out);
                }
                if let Some(h) = &t.handler {
                    for x in &h.body.body {
                        self.collect_candidates(x, sums, out);
                    }
                }
                if let Some(f) = &t.finalizer {
                    for x in &f.body {
                        self.collect_candidates(x, sums, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn scan_escapes(&self, s: &'a Statement<'a>, sc: &mut Scan) {
        match s {
            Statement::VariableDeclaration(d) => {
                for x in &d.declarations {
                    let is_cand_init = matches!(&x.id, BindingPattern::BindingIdentifier(id)
                        if self.binding_sym(id).is_some_and(|s| sc.cands.contains_key(&s)));
                    let Some(i) = &x.init else { continue };
                    if !is_cand_init {
                        self.esc_expr(i, sc, true);
                        continue;
                    }
                    // The allocation itself is what the binding names, and
                    // whether it escapes is decided by the uses of that binding
                    // rather than here. What is left on this line is what the
                    // allocation was handed, which is kept where the
                    // constructor's summary says so: Hono's `Context` reads
                    // its options object's fields and lets go of it.
                    match i {
                        Expression::NewExpression(n) => {
                            let ctor = self.new_class_name(n).or_else(|| match self.ty_at(i.node_id()).inner() {
                                Ty::Class(c) => Some(c.clone()),
                                _ => None,
                            }).and_then(|class| sc.sums.get(&ctor_key(&class)).cloned());
                            for (k, a) in n.arguments.iter().enumerate() {
                                if let Some(e) = a.as_expression() {
                                    self.esc_expr(e, sc, ctor.as_ref().is_none_or(|s| s.keeps(k)));
                                }
                            }
                        }
                        Expression::CallExpression(c) => self.esc_call_parts(c, sc),
                        other => self.esc_expr(other, sc, true),
                    }
                }
            }
            // The value is thrown away, so only what the expression does on the
            // way to producing it can carry anything out.
            Statement::ExpressionStatement(e) => self.esc_expr(&e.expression, sc, false),
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.esc_expr(e, sc, true);
                }
            }
            Statement::ThrowStatement(t) => self.esc_expr(&t.argument, sc, true),
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.scan_escapes(x, sc);
                }
            }
            Statement::IfStatement(i) => {
                self.esc_expr(&i.test, sc, false);
                self.scan_escapes(&i.consequent, sc);
                if let Some(a) = &i.alternate {
                    self.scan_escapes(a, sc);
                }
            }
            Statement::WhileStatement(w) => {
                self.esc_expr(&w.test, sc, false);
                self.scan_escapes(&w.body, sc);
            }
            Statement::DoWhileStatement(w) => {
                self.scan_escapes(&w.body, sc);
                self.esc_expr(&w.test, sc, false);
            }
            Statement::LabeledStatement(l) => self.scan_escapes(&l.body, sc),
            Statement::SwitchStatement(s) => {
                self.esc_expr(&s.discriminant, sc, false);
                for c in &s.cases {
                    if let Some(t) = &c.test {
                        self.esc_expr(t, sc, false);
                    }
                    for x in &c.consequent {
                        self.scan_escapes(x, sc);
                    }
                }
            }
            Statement::TryStatement(t) => {
                for x in &t.block.body {
                    self.scan_escapes(x, sc);
                }
                if let Some(h) = &t.handler {
                    for x in &h.body.body {
                        self.scan_escapes(x, sc);
                    }
                }
                if let Some(f) = &t.finalizer {
                    for x in &f.body {
                        self.scan_escapes(x, sc);
                    }
                }
            }
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(d)) = &f.init {
                    for x in &d.declarations {
                        if let Some(i) = &x.init {
                            self.esc_expr(i, sc, true);
                        }
                    }
                } else if let Some(init) = &f.init
                    && let Some(e) = init.as_expression()
                {
                    self.esc_expr(e, sc, false);
                }
                if let Some(t) = &f.test {
                    self.esc_expr(t, sc, false);
                }
                if let Some(u) = &f.update {
                    self.esc_expr(u, sc, false);
                }
                self.scan_escapes(&f.body, sc);
            }
            // A walk over an array is an index loop that keeps nothing;
            // anything else is an iterator handed the value.
            Statement::ForOfStatement(f) => {
                let array = matches!(self.ty_at(f.right.node_id()).inner(), Ty::Array(_));
                self.esc_expr(&f.right, sc, !array);
                self.esc_left(&f.left, sc);
                self.scan_escapes(&f.body, sc);
            }
            Statement::ForInStatement(f) => {
                self.esc_expr(&f.right, sc, true);
                self.esc_left(&f.left, sc);
                self.scan_escapes(&f.body, sc);
            }
            Statement::BreakStatement(_)
            | Statement::ContinueStatement(_)
            | Statement::EmptyStatement(_)
            | Statement::DebuggerStatement(_) => {}
            other => self.esc_all(|v| v.visit_statement(other), sc),
        }
    }

    /// The binding half of a `for ... of`. A declaration binds something new,
    /// and nothing a candidate holds can reach it; a pattern assigns into
    /// places this walk does not model, so it takes the conservative answer.
    fn esc_left(&self, left: &'a ForStatementLeft<'a>, sc: &mut Scan) {
        match left {
            ForStatementLeft::VariableDeclaration(_) => {}
            other => self.esc_all(|v| v.visit_for_statement_left(other), sc),
        }
    }

    /// Walks an expression, marking every candidate that leaves the frame
    /// through it. `out` says whether the value this expression produces
    /// outlives the expression itself: a `return` argument does, an `if` test
    /// does not.
    fn esc_expr(&self, e: &'a Expression<'a>, sc: &mut Scan, out: bool) {
        match e {
            Expression::Identifier(id) => {
                if out
                    && let Some(s) = self.sym_of(id)
                    && sc.cands.contains_key(&s)
                {
                    sc.escaped.insert(s);
                }
            }
            Expression::StaticMemberExpression(m) => self.esc_static_member(m, sc, false),
            Expression::PrivateFieldExpression(p) => self.esc_private_field(p, sc, false),
            Expression::ComputedMemberExpression(m) => self.esc_computed_member(m, sc),
            Expression::AssignmentExpression(a) => {
                match &a.left {
                    AssignmentTarget::StaticMemberExpression(m) => {
                        self.esc_array_write(&m.object, sc);
                        self.esc_static_member(m, sc, true)
                    }
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        self.esc_array_write(&m.object, sc);
                        self.esc_computed_member(m, sc)
                    }
                    AssignmentTarget::PrivateFieldExpression(p) => self.esc_private_field(p, sc, true),
                    AssignmentTarget::AssignmentTargetIdentifier(_) => {}
                    other => self.esc_all(|v| v.visit_assignment_target(other), sc),
                }
                // Whatever is stored is reachable from wherever it was stored,
                // which this walk does not follow. A candidate written anywhere
                // but into a place it already owns has left.
                self.esc_expr(&a.right, sc, true);
            }
            Expression::CallExpression(c) => self.esc_call(c, sc, out),
            // Comparison reads the reference and cannot hold on to it. Every
            // other operator may reach a `valueOf` or a `toString`, which is a
            // call and answered like one.
            Expression::BinaryExpression(b) if compares(b.operator) => {
                self.esc_expr(&b.left, sc, false);
                self.esc_expr(&b.right, sc, false);
            }
            Expression::BinaryExpression(b) => {
                self.esc_expr(&b.left, sc, true);
                self.esc_expr(&b.right, sc, true);
            }
            // `a ?? b` and its two siblings answer with one of their operands,
            // so what the whole expression does with the answer is what each
            // of them does.
            Expression::LogicalExpression(b) => {
                self.esc_expr(&b.left, sc, out);
                self.esc_expr(&b.right, sc, out);
            }
            Expression::ConditionalExpression(c) => {
                self.esc_expr(&c.test, sc, false);
                self.esc_expr(&c.consequent, sc, out);
                self.esc_expr(&c.alternate, sc, out);
            }
            // `typeof p`, `!p` and `void p` each read the reference and answer
            // with something that is not it.
            Expression::UnaryExpression(u) => self.esc_expr(&u.argument, sc, false),
            Expression::UpdateExpression(u) => match &u.argument {
                SimpleAssignmentTarget::StaticMemberExpression(m) => self.esc_array_write(&m.object, sc),
                SimpleAssignmentTarget::ComputedMemberExpression(m) => self.esc_array_write(&m.object, sc),
                _ => {}
            },
            Expression::SequenceExpression(s) => {
                let last = s.expressions.len().saturating_sub(1);
                for (i, x) in s.expressions.iter().enumerate() {
                    self.esc_expr(x, sc, out && i == last);
                }
            }
            Expression::ParenthesizedExpression(p) => self.esc_expr(&p.expression, sc, out),
            Expression::TSAsExpression(p) => self.esc_expr(&p.expression, sc, out),
            Expression::TSSatisfiesExpression(p) => self.esc_expr(&p.expression, sc, out),
            Expression::TSNonNullExpression(p) => self.esc_expr(&p.expression, sc, out),
            Expression::TSInstantiationExpression(p) => self.esc_expr(&p.expression, sc, out),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(x) => self.esc_call(x, sc, out),
                ChainElement::StaticMemberExpression(m) => self.esc_static_member(m, sc, false),
                ChainElement::ComputedMemberExpression(m) => self.esc_computed_member(m, sc),
                ChainElement::PrivateFieldExpression(p) => self.esc_private_field(p, sc, false),
                other => self.esc_all(|v| v.visit_chain_element(other), sc),
            },
            // A template's holes are converted to strings, which for anything
            // but a primitive is a call.
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.esc_expr(x, sc, true);
                }
            }
            // An allocation nothing binds. Where it stands is the whole of what
            // can happen to it, so the position this walk arrived in is the
            // answer: `a.add(new Vector2(2, 3))` builds one for a callee that
            // does not keep it, and the frame is where it belongs.
            Expression::NewExpression(n) => {
                // An argument the constructor does not keep is the caller's
                // still once it returns, which an options object is.
                let ctor = self.new_class_name(n).or_else(|| match self.ty_at(e.node_id()).inner() {
                    Ty::Class(c) => Some(c.clone()),
                    _ => None,
                }).and_then(|class| sc.sums.get(&ctor_key(&class)).cloned());
                for (i, a) in n.arguments.iter().enumerate() {
                    if let Some(x) = a.as_expression() {
                        self.esc_expr(x, sc, ctor.as_ref().is_none_or(|s| s.keeps(i)));
                    }
                }
                if !out
                    && self.new_class_name(n).is_some_and(|class| !self.ctor_keeps_this(&class, sc.sums))
                    && let Some(u) = &mut sc.unnamed
                {
                    u.push(Site::New(e.node_id()));
                }
            }
            // A literal nothing binds, written out a name and a value at a
            // time, handed where it is not kept: `getPath(request, { env })`.
            // Its values are stored into it, so each has left as far as this
            // walk can say.
            Expression::ObjectExpression(o)
                if matches!(self.ty_at(e.node_id()).inner(), Ty::Shape(_))
                    && o.properties.iter().all(|p| match p {
                        ObjectPropertyKind::ObjectProperty(p) => !p.computed && !p.method && p.kind == PropertyKind::Init,
                        ObjectPropertyKind::SpreadProperty(_) => false,
                    }) =>
            {
                for p in &o.properties {
                    if let ObjectPropertyKind::ObjectProperty(p) = p {
                        self.esc_expr(&p.value, sc, true);
                    }
                }
                if !out && let Some(u) = &mut sc.unnamed {
                    u.push(Site::New(e.node_id()));
                }
            }
            Expression::ArrayExpression(a) => {
                for x in &a.elements {
                    if let Some(x) = x.as_expression() {
                        self.esc_expr(x, sc, true);
                    }
                }
            }
            Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::Super(_)
            | Expression::ImportMeta(_)
            | Expression::NewTarget(_) => {}
            Expression::ThisExpression(_) => {
                if out {
                    sc.this = true;
                }
            }
            other => self.esc_all(|v| v.visit_expression(other), sc),
        }
    }

    /// A write through a member of an array candidate: an index past the end
    /// or `length` grows or shrinks the payload, which a payload in a frame
    /// cannot do, so the array has left.
    fn esc_array_write(&self, object: &'a Expression<'a>, sc: &mut Scan) {
        if sc.arrays.is_empty() {
            return;
        }
        if let Expression::Identifier(id) = object.without_parentheses()
            && let Some(s) = self.sym_of(id)
            && sc.arrays.contains(&s)
        {
            sc.escaped.insert(s);
        }
    }

    /// `p.x` consumes `p` safely: the value that flows on is the field, not the
    /// object. A getter is not that, being a call that is handed the receiver,
    /// and the field a setter stands for does not exist.
    fn esc_static_member(&self, m: &'a StaticMemberExpression<'a>, sc: &mut Scan, write: bool) {
        let keeps = self.accessor_keeps(&m.object, m.property.name.as_str(), write, sc.sums);
        self.esc_expr(&m.object, sc, keeps);
    }

    // A private name is a field of the class that declares it, or an
    // accessor, which is answered as a public one is.
    fn esc_private_field(&self, p: &'a PrivateFieldExpression<'a>, sc: &mut Scan, write: bool) {
        let keeps = self.accessor_keeps(&p.object, &format!("#{}", p.field.name), write, sc.sums);
        self.esc_expr(&p.object, sc, keeps);
    }

    fn esc_computed_member(&self, m: &'a ComputedMemberExpression<'a>, sc: &mut Scan) {
        self.esc_expr(&m.object, sc, false);
        self.esc_expr(&m.expression, sc, true);
    }

    /// A method call receives `this`, so the receiver is treated as escaping
    /// unless the callee is known not to keep it, and each argument likewise.
    fn esc_call(&self, c: &'a CallExpression<'a>, sc: &mut Scan, out: bool) {
        self.esc_call_parts(c, sc);
        if out {
            return;
        }
        if let Some(site) = self.fresh_call_site(c, sc.sums)
            && let Some(u) = &mut sc.unnamed
        {
            u.push(site);
        }
    }

    /// The receiver and the arguments, at whatever the callee does with each.
    ///
    /// A spread argument makes every position after it unknown, so a call with
    /// one is answered the way a call to nothing in particular is.
    fn esc_call_parts(&self, c: &'a CallExpression<'a>, sc: &mut Scan) {
        let sum = self.call_summary(c, sc.sums);
        // The rest array this call packs is the callee's to read and nothing
        // more, so it can be the caller's frame. A spread makes the count a
        // runtime value, which is not an array a frame can hold.
        if !sum.rest_escapes
            && c.arguments.iter().all(|a| a.as_expression().is_some())
            && let Some(u) = &mut sc.unnamed
        {
            u.push(Site::Rest(c.node_id()));
        }
        match &c.callee {
            // An array method that reads its receiver and builds whatever it
            // answers anew keeps nothing of the receiver: `args.slice()` is a
            // second array, and the first is still the frame's.
            Expression::StaticMemberExpression(m)
                if self.reads_array_receiver(&m.object, m.property.name.as_str()) =>
            {
                self.esc_expr(&m.object, sc, false)
            }
            Expression::StaticMemberExpression(m) => {
                self.esc_expr(&m.object, sc, sum.keeps_this)
            }
            Expression::PrivateFieldExpression(p) => self.esc_expr(&p.object, sc, sum.keeps_this),
            Expression::ComputedMemberExpression(m) => {
                self.esc_expr(&m.object, sc, true);
                self.esc_expr(&m.expression, sc, true);
            }
            other => self.esc_expr(other, sc, true),
        }
        let applied = self.a.function_applies.contains(&c.node_id());
        for (i, a) in c.arguments.iter().enumerate() {
            if let Some(x) = a.as_expression() {
                self.esc_expr(x, sc, sum.keeps(i) && !(applied && i == 1));
            }
        }
    }

    /// Whether `object.method(...)` is one of the array methods that only
    /// read the array they are called on, on a binding typed as an array.
    fn reads_array_receiver(&self, object: &Expression<'a>, method: &str) -> bool {
        const READS: &[&str] = &[
            "slice", "at", "indexOf", "lastIndexOf", "includes", "join", "concat", "keys", "values",
            "entries", "toString", "toReversed", "toSorted", "toSpliced", "with",
        ];
        let Expression::Identifier(id) = object else { return false };
        READS.contains(&method)
            && self.sym_of(id).and_then(|s| self.a.var_ty.get(&s)).is_some_and(|t| matches!(t.inner(), Ty::Array(_)))
    }

    fn call_summary(&self, c: &'a CallExpression<'a>, sums: &Summaries) -> Escapes {
        let spread = c.arguments.iter().any(|a| a.as_expression().is_none());
        if spread {
            return Escapes::unknown();
        }
        if let Some(k) = self.callee_key(c) {
            return sums.get(&k).cloned().unwrap_or_else(Escapes::unknown);
        }
        self.dispatched_summary(c, sums).unwrap_or_else(Escapes::unknown)
    }

    /// A call through a vtable slot keeps what any body the slot can reach
    /// keeps. The program is closed, so those bodies are all there is, and
    /// what none of them keeps stays the caller's: an emitter handing its
    /// arguments to whichever listener list a name holds.
    fn dispatched_summary(&self, c: &'a CallExpression<'a>, sums: &Summaries) -> Option<Escapes> {
        let Expression::StaticMemberExpression(m) = &c.callee else { return None };
        if self.a.call_target.contains_key(&(self.scope, c.node_id())) {
            return None;
        }
        let Ty::Class(name) = self.ty_at(m.object.node_id()).inner().clone() else { return None };
        self.a.classes.get(&name)?;
        let impls = Self::method_impls(&self.a, &name, &VSlot::Method(m.property.name.as_str().to_string()));
        let mut joined: Option<Escapes> = None;
        for key in &impls {
            let e = sums.get(key)?;
            joined = Some(match joined {
                None => Escapes { fresh: None, delegates: Vec::new(), fresh_opt: false, ..e.clone() },
                Some(mut j) => {
                    j.keeps_this |= e.keeps_this;
                    if j.keeps.len() < e.keeps.len() {
                        j.keeps.resize(e.keeps.len(), false);
                    }
                    for (slot, k) in e.keeps.iter().enumerate() {
                        j.keeps[slot] |= *k;
                    }
                    j.rest_escapes |= e.rest_escapes;
                    j
                }
            });
        }
        joined
    }
    /// Where an expression builds an object this frame is the only holder of.
    fn allocation_site(&self, e: &'a Expression<'a>, sums: &Summaries) -> Option<Site> {
        match e {
            Expression::NewExpression(n) => {
                let class = self.new_class_name(n)?;
                (!self.ctor_keeps_this(&class, sums)).then(|| Site::New(e.node_id()))
            }
            Expression::CallExpression(c) => self.fresh_call_site(c, sums),
            _ => None,
        }
    }

    fn fresh_call_site(&self, c: &'a CallExpression<'a>, sums: &Summaries) -> Option<Site> {
        let key = self.callee_key(c)?;
        let sum = sums.get(&key)?;
        let storage = sum.fresh.clone()?;
        Some(Site::Call(c.node_id(), key, storage, sum.fresh_opt))
    }

    /// The body a call names, where one name reaches one body.
    ///
    /// A polymorphic receiver is not that: which override runs is the object's
    /// answer and not the type's, so a class in a hierarchy is left alone.
    pub(super) fn callee_key(&self, c: &CallExpression<'a>) -> Option<String> {
        // A call to a generic function reaches the instantiation the checker
        // picked, which is a body under a key of its own.
        if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id())) {
            if let Some(sig) = self.a.fns.get(key) {
                return Some(sig.ll_name.clone());
            }
            // A generic method's instance, which is a member rather than a
            // function, and one body only where one class registered it.
            let mut owners = self.a.method_instances.iter().filter(|m| m.member == *key);
            let first = owners.next()?;
            if owners.any(|m| m.class != first.class) {
                return None;
            }
            return self.a.classes.get(&first.class)?.methods.get(key).map(|sig| sig.ll_name.clone());
        }
        match &c.callee {
            Expression::Identifier(id) => {
                let shadowed =
                    self.sym_of(id).is_some_and(|s| self.a.var_ty.contains_key(&s));
                if shadowed || self.sym_of(id).is_some_and(|s| self.a.imports.contains_key(&s)) {
                    return None;
                }
                self.fn_sig(id.name.as_str()).map(|s| s.ll_name.clone())
            }
            Expression::StaticMemberExpression(m) => {
                // `ns.f(...)` through `import * as ns` is the same body an
                // `import { f }` reaches, under the export's own key. Left
                // unresolved it read as a call to nothing in particular, so
                // every argument escaped: `tex.drawTextureV(this.raw, at, WHITE)`
                // in the shaped layer put the caller's `Vector2` on the heap
                // where the raw layer's `drawTextureV(tex, at, WHITE)` kept it
                // in the frame, which was 40 instructions a sprite.
                if let Some(crate::loader::Dep::File(file)) = self.module_of(&m.object) {
                    return self.exports[file as usize]
                        .get(m.property.name.as_str())
                        .and_then(|e| e.func.as_ref())
                        .and_then(|k| self.a.fns.get(k))
                        .map(|sig| sig.ll_name.clone());
                }
                // A static is a function the class gives a name to, and has no
                // receiver at all, so it resolves before the instance path
                // rather than through a type.
                if let Some(cls) = self.class_value(&m.object) {
                    return self
                        .a
                        .static_method(&cls, m.property.name.as_str())
                        .map(|s| s.ll_name);
                }
                let Ty::Class(name) = self.ty_at(m.object.node_id()).inner().clone() else {
                    return None;
                };
                self.a.classes.get(&name)?;
                // The written name is not the member a call to a method with
                // type parameters of its own reaches; see `call_target`.
                if self.a.call_target.contains_key(&(self.scope, c.node_id())) {
                    return None;
                }
                // The same question the builder asks before it emits a direct
                // call: how many implementations of *this member* a receiver of
                // this type could reach. A hierarchy is not the obstacle, an
                // override is, and a widget library is a hierarchy in which
                // almost nothing is overridden. Both halves read `method_impls`
                // so neither can decide a call the other did not.
                let key = (name, m.property.name.as_str().to_string());
                if let Some(callee) = self.escape_callees.borrow().get(&key) {
                    return callee.clone();
                }
                let member = VSlot::Method(key.1.clone());
                let impls = Self::method_impls(&self.a, &key.0, &member);
                let callee = match impls.as_slice() {
                    [only] => Some(only.clone()),
                    _ => None,
                };
                self.escape_callees.borrow_mut().insert(key, callee.clone());
                callee
            }
            // A private method is the one body its class declares: nothing
            // outside the class can name it, so nothing can override it.
            Expression::PrivateFieldExpression(p) => {
                let Ty::Class(name) = self.ty_at(p.object.node_id()).inner().clone() else {
                    return None;
                };
                let sig = self.a.classes.get(&name)?.methods.get(&format!("#{}", p.field.name))?;
                Some(sig.ll_name.clone())
            }
            _ => None,
        }
    }

    /// The conservative answer, for syntax this walk does not model: every
    /// candidate the subtree names has left the frame.
    fn esc_all(&self, walk: impl FnOnce(&mut Mentions<'_, 'a>), sc: &mut Scan) {
        let mut m = Mentions {
            sem: self.sem(),
            base: self.graph.unit(self.file).sym_base,
            out: Vec::new(),
            this: false,
        };
        walk(&mut m);
        for s in m.out {
            // An imported binding and the one it was exported from are one
            // variable, the same way `sym_of` reads them.
            let g = self.a.aliased(s);
            if sc.cands.contains_key(&g) {
                sc.escaped.insert(g);
            }
        }
        sc.this |= m.this;
    }

    /// Whether building one of `class` lets the new object out before `new`
    /// answers: a constructor here or in any base that hands `this` to
    /// something that keeps it, `this.mapper = new Mapper(this)` being the
    /// shape. Such an object is reachable from what it handed itself to, so
    /// the frame that ran `new` cannot be where it lives.
    pub(super) fn ctor_keeps_this(&self, class: &str, sums: &Summaries) -> bool {
        let mut cur = Some(class.to_string());
        while let Some(k) = cur {
            if sums.get(&ctor_key(&k)).is_some_and(|e| e.keeps_this) {
                return true;
            }
            cur = self.a.classes.get(&k).and_then(|c| c.base.clone());
        }
        false
    }

    /// The class a `new` builds, where the program declares it. A builtin
    /// surface with a constructor is not one: what it lays out is the runtime's
    /// and not this compiler's.
    pub(super) fn new_class_name(&self, n: &NewExpression<'_>) -> Option<String> {
        let Expression::Identifier(c) = &n.callee else { return None };
        let key = self.class_key(c.name.as_str())?;
        self.a.classes.contains_key(key).then(|| key.clone())
    }

    /// Whether reading or writing `prop` on this expression carries the
    /// receiver out of the frame.
    ///
    /// A field does not: what flows on is the field and not the object. An
    /// accessor is a call that is handed the receiver, so it is answered the
    /// way any other call is, by reading the body.
    fn accessor_keeps(
        &self,
        obj: &'a Expression<'a>,
        prop: &str,
        write: bool,
        sums: &Summaries,
    ) -> bool {
        let Ty::Class(name) = self.ty_at(obj.node_id()).inner().clone() else {
            return false;
        };
        let Some(info) = self.a.classes.get(&name) else { return false };
        let table = if write { &info.setters } else { &info.getters };
        let Some(sig) = table.get(prop) else { return false };
        // Which body runs is the object's answer in a hierarchy, and this has
        // only the type.
        if info.polymorphic {
            return true;
        }
        sums.get(&sig.ll_name).is_none_or(|e| e.keeps_this)
    }
}

/// Whether a body reads `arguments`, anywhere in it: an arrow inside reads the
/// enclosing function's, so nesting is not a boundary here.
fn uses_arguments(body: &FunctionBody<'_>) -> bool {
    struct Finder(bool);
    impl<'a> Visit<'a> for Finder {
        fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
            if it.name == "arguments" {
                self.0 = true;
            }
        }
    }
    let mut f = Finder(false);
    f.visit_function_body(body);
    f.0
}

/// Whether a body is re-entered after suspending, in which case its locals are
/// a heap frame rather than a stack one.
///
/// An `alloca` promoted inside a coroutine is a slot on whatever stack resumed
/// it, which is not the stack that ran the statement before the `await`. The
/// value read back after one is whatever that stack holds now.
pub(super) fn suspends(f: &Function<'_>) -> bool {
    f.r#async || f.generator
}

pub(super) fn compares(op: BinaryOperator) -> bool {
    matches!(
        op,
        BinaryOperator::Equality
            | BinaryOperator::Inequality
            | BinaryOperator::StrictEquality
            | BinaryOperator::StrictInequality
            | BinaryOperator::LessThan
            | BinaryOperator::LessEqualThan
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterEqualThan
            | BinaryOperator::Instanceof
            | BinaryOperator::In
    )
}

/// The summary key a class's constructor is read under, which no call site
/// can name.
pub(super) fn ctor_key(class: &str) -> String {
    format!("ctor {class}")
}

/// The first expression a body holds, which is typed wherever the body is.
fn first_expression(body: &Scope<'_>) -> Option<NodeId> {
    struct First(Option<NodeId>);
    impl<'a> Visit<'a> for First {
        fn visit_expression(&mut self, it: &Expression<'a>) {
            if self.0.is_none() {
                self.0 = Some(it.node_id());
            }
        }
    }
    let mut f = First(None);
    match body {
        Scope::Block(stmts) => {
            for s in *stmts {
                f.visit_statement(s);
                if f.0.is_some() {
                    break;
                }
            }
        }
        Scope::Answer(e) => f.visit_expression(e),
    }
    f.0
}
