//! What a reference holds where it is read: `getFlowTypeOfReference`, walking
//! the graph backwards from the read.
//!
//! The walk stops at the assignment that last wrote the reference, narrows by
//! every test it passes that reads the reference, and joins at every label.
//! A loop label reached again from its own back edge answers what the paths
//! walked so far answered, as `getTypeAtFlowLoopLabel` does.

use std::rc::Rc;

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_span::GetSpan;
use oxc_syntax::symbol::SymbolId;

use super::facts::{Facts, FileFacts, NOT_LINEAR, bit};
use super::refs::RefId;
use super::{Flow, FlowId, Graph, Source, Target, bind};
use crate::infer::Infer;
use crate::ty::Ty;

/// One question: this reference, at the node it is read at.
struct Walk<'g, 'a> {
    g: &'g Graph<'a>,
    facts: Rc<FileFacts>,
    reference: RefId,
    /// The binding the reference starts at.
    root: RefId,
    declared: &'g Ty,
    /// The loop labels being walked, each with what its antecedents walked
    /// so far answered.
    open: Vec<(FlowId, Vec<Option<Flowed>>)>,
    /// What each label already walked answered, for a label two paths reach.
    done: Vec<(FlowId, Option<Flowed>)>,
    /// A `finally`'s label, walked with the antecedents of the one path out
    /// of it the walk came in by.
    reduced: Vec<(FlowId, Vec<FlowId>)>,
    /// Whether a read inside a function may see what held where the
    /// function was made, which only a binding nothing can have changed
    /// since may: asked the first time a walk reaches a function's start.
    settled: Settled<'a>,
    /// Whether the answer read a store whose value is not typed yet, or a
    /// loop's partial answer, and so is not one to keep for the next read.
    incomplete: bool,
    /// `declared`, hashed, which an answer kept at a label is kept under:
    /// a member's declared type follows what its object was read as.
    fingerprint: u64,
}

/// What a walk found: the declared type, kept unspelled because it is the
/// common answer and may be large, or something narrower.
#[derive(Clone, PartialEq)]
pub(in crate::infer) enum Flowed {
    Declared,
    Ty(Ty),
}

#[derive(Clone, Copy)]
pub(in crate::infer) enum Settled<'a> {
    Known(bool),
    /// Across a closure written as an expression and not across one that is
    /// hoisted: a `let` read past its last assignment.
    Expressions,
    Of(&'a Expression<'a>),
}

/// How an assignment's target relates to the reference.
enum Writes {
    /// It writes the reference itself.
    This,
    /// It writes something the reference is read through: `o = ...` for
    /// `o.k`.
    Base,
    No,
}

impl<'a> Infer<'a> {
    pub(in crate::infer) fn flow_graph(&mut self, file: u32) -> Rc<Graph<'a>> {
        let i = file as usize;
        if self.flows.len() <= i {
            self.flows.resize_with(i + 1, || None);
        }
        if let Some(g) = &self.flows[i] {
            return Rc::clone(g);
        }
        let g = Rc::new(bind(self.graph.unit(file).program));
        self.flows[i] = Some(Rc::clone(&g));
        g
    }

    /// What `reference` holds where it is read, given the type it was
    /// declared with, or `None` where it is not a reference the graph tagged.
    /// A read no path reaches holds what it was declared.
    pub(in crate::infer) fn flow_ty(&mut self, reference: &'a Expression<'a>, declared: &Ty) -> Option<Ty> {
        let r = self.ref_id(reference)?;
        self.flow_ty_of(reference, r, declared, Settled::Of(reference))
    }

    /// What the reference keyed `key` holds where `at` is read.
    pub(in crate::infer) fn flow_ty_at(&mut self, at: &'a Expression<'a>, key: &str, declared: &Ty, settled: Settled<'a>) -> Option<Ty> {
        let r = self.flow_refs.intern(key);
        self.flow_ty_of(at, r, declared, settled)
    }

    fn flow_ty_of(&mut self, at: &'a Expression<'a>, reference: RefId, declared: &Ty, settled: Settled<'a>) -> Option<Ty> {
        let g = self.flow_graph(self.file);
        let at = g.flow_at(at.node_id())?;
        let facts = self.file_facts(&g);
        if self.untouched(&g, &facts, reference) {
            return Some(declared.clone());
        }
        let root = self.flow_refs.root(reference);
        let mut w = Walk {
            g: &g,
            facts,
            reference,
            root,
            declared,
            open: Vec::new(),
            done: Vec::new(),
            reduced: Vec::new(),
            settled,
            incomplete: false,
            fingerprint: fingerprint(declared),
        };
        Some(match self.flow_walk(&mut w, at) {
            Some(Flowed::Ty(t)) => t,
            _ => declared.clone(),
        })
    }

    /// Whether nothing in the file tests the reference, stores to it, or
    /// stores through a computed key under something it is read through, in
    /// which case the walk could only find the declared type.
    fn untouched(&mut self, g: &Graph<'a>, facts: &FileFacts, r: RefId) -> bool {
        if facts.tested.contains(&r) || facts.written.contains(&r) {
            return false;
        }
        if facts.anywhere.iter().any(|b| self.flow_refs.below(r, *b)) {
            return false;
        }
        let Some(calls) = facts.called.get(&r) else { return true };
        !calls.iter().any(|f| match g.node(*f) {
            Flow::Call { call, .. } => self.call_predicate(call).is_some_and(|p| p.asserts),
            _ => false,
        })
    }

    fn spelled(w: &Walk<'_, 'a>, f: Flowed) -> Ty {
        match f {
            Flowed::Declared => w.declared.clone(),
            Flowed::Ty(t) => t,
        }
    }

    fn writes(&self, facts: &Facts, w: &Walk<'_, 'a>) -> Writes {
        let Some(written) = facts.written else { return Writes::No };
        if self.flow_refs.root(written) != w.root {
            return Writes::No;
        }
        if written == w.reference && !facts.anywhere {
            Writes::This
        } else if self.flow_refs.below(w.reference, written) {
            Writes::Base
        } else {
            Writes::No
        }
    }

    /// The type at `f`, or `None` where no path reaches it.
    fn flow_walk(&mut self, w: &mut Walk<'_, 'a>, mut f: FlowId) -> Option<Flowed> {
        let mask = bit(w.reference) | bit(w.root);
        loop {
            // Past every node that cannot be about the reference.
            loop {
                let (prev, bloom) = w.facts.skip[f as usize];
                if prev == NOT_LINEAR || bloom & mask != 0 {
                    break;
                }
                f = prev;
            }
            match w.g.node(f) {
                Flow::Unreachable => return None,
                Flow::Start(func) => {
                    if let Some(func) = func
                        && let Some(created) = w.g.created.get(func)
                        && self.is_settled(w, *func)
                    {
                        f = *created;
                        continue;
                    }
                    return Some(Flowed::Declared);
                }
                Flow::Assign { target, source, prev } => match self.writes(&w.facts.nodes[f as usize], w) {
                    Writes::This => {
                        // A body typed once per instantiation reads a
                        // declaration at the instance's type, which is
                        // narrower than the one `tsc` checked it at: `const
                        // c: Chunk = chunk` would leave `c` a `string` in the
                        // instance where `chunk` is one, and the arm of the
                        // test on it that `tsc` types as bytes typed as text.
                        if let Target::Binding(b) = target
                            && (!self.type_params.is_empty() || self.written_in_another_function(b))
                        {
                            return Some(Flowed::Declared);
                        }
                        if let Source::Computed = source {
                            let prev = *prev;
                            return self.flow_walk(w, prev).map(|t| match t {
                                Flowed::Ty(t) => Flowed::Ty(t.widen_lits()),
                                Flowed::Declared => Flowed::Declared,
                            });
                        }
                        if let Source::Value(e) = source
                            && self.ty_at_opt(e.node_id()).is_none()
                        {
                            w.incomplete = true;
                        }
                        let store = matches!(target, Target::Name(_) | Target::Member(_));
                        let t = self.assigned(source, w.declared, store);
                        return Some(if t == *w.declared { Flowed::Declared } else { Flowed::Ty(t) });
                    }
                    Writes::Base => return Some(Flowed::Declared),
                    Writes::No => f = *prev,
                },
                Flow::Cond { test, positive, optional, prev } => {
                    if !w.facts.nodes[f as usize].reads.contains(&w.reference) {
                        f = *prev;
                        continue;
                    }
                    let (test, positive, optional, prev) = (*test, *positive, *optional, *prev);
                    // A test a back edge reaches before it was typed says less
                    // than it will once it is.
                    if self.ty_at_opt(test.node_id()).is_none() {
                        w.incomplete = true;
                    }
                    let t = self.flow_walk(w, prev)?;
                    let t = Self::spelled(w, t);
                    let n = if optional {
                        // The base of a `?.` or the left of a `??`.
                        if self.ref_id(test) == Some(w.reference) { present_or_absent(t, positive) } else { t }
                    } else {
                        self.narrow_type(w.reference, t, test, positive)
                    };
                    return Some(Flowed::Ty(n));
                }
                Flow::Tested { positive, optional, prev, .. } => {
                    let (positive, optional, prev) = (*positive, *optional, *prev);
                    if !matches!(self.writes(&w.facts.nodes[f as usize], w), Writes::This) {
                        f = prev;
                        continue;
                    }
                    let t = self.flow_walk(w, prev)?;
                    if !(optional || positive) {
                        return Some(t);
                    }
                    let t = Self::spelled(w, t);
                    return Some(Flowed::Ty(present_or_absent(t, positive)));
                }
                Flow::Switch { stmt, start, end, prev } => {
                    if !w.facts.nodes[f as usize].reads.contains(&w.reference) {
                        f = *prev;
                        continue;
                    }
                    let (stmt, start, end, prev) = (*stmt, *start, *end, *prev);
                    let t = self.flow_walk(w, prev)?;
                    let t = Self::spelled(w, t);
                    return Some(Flowed::Ty(self.narrow_switch(w.reference, t, stmt, start, end)));
                }
                Flow::Call { call, prev } => {
                    if !w.facts.nodes[f as usize].reads.contains(&w.reference) {
                        f = *prev;
                        continue;
                    }
                    let (call, prev) = (*call, *prev);
                    let t = self.flow_walk(w, prev)?;
                    let t = Self::spelled(w, t);
                    return Some(Flowed::Ty(self.narrow_by_assertion(w.reference, t, call)));
                }
                Flow::Branch(ants) => {
                    if let Some((_, t)) = w.done.iter().find(|(d, _)| *d == f) {
                        return t.clone();
                    }
                    let reduced = w.reduced.iter().rev().find(|(l, _)| *l == f).map(|(_, r)| r.clone());
                    let shared = reduced.is_none();
                    if shared && let Some(t) = self.label_cached(w, f) {
                        return t;
                    }
                    let ants = reduced.unwrap_or_else(|| ants.clone());
                    let outer = std::mem::replace(&mut w.incomplete, false);
                    let mut paths = Vec::with_capacity(ants.len());
                    for a in &ants {
                        paths.push(self.flow_walk(w, *a));
                    }
                    let t = self.join_flowed(w, paths);
                    w.done.push((f, t.clone()));
                    if shared {
                        self.label_keep(w, f, &t);
                    }
                    w.incomplete |= outer;
                    return t;
                }
                Flow::Loop(ants) => {
                    if let Some((_, t)) = w.done.iter().find(|(d, _)| *d == f) {
                        return t.clone();
                    }
                    if let Some((_, partial)) = w.open.iter().find(|(l, _)| *l == f) {
                        let partial = partial.clone();
                        w.incomplete = true;
                        return self.join_flowed(w, partial);
                    }
                    if let Some(t) = self.label_cached(w, f) {
                        return t;
                    }
                    let outer = std::mem::replace(&mut w.incomplete, false);
                    let ants = ants.clone();
                    w.open.push((f, Vec::new()));
                    let mut paths = Vec::with_capacity(ants.len());
                    for a in &ants {
                        let t = self.flow_walk(w, *a);
                        if let Some((_, partial)) = w.open.iter_mut().find(|(l, _)| *l == f) {
                            partial.push(t.clone());
                        }
                        paths.push(t);
                    }
                    w.open.retain(|(l, _)| *l != f);
                    let t = self.join_flowed(w, paths);
                    w.done.push((f, t.clone()));
                    self.label_keep(w, f, &t);
                    w.incomplete |= outer;
                    return t;
                }
                Flow::Reduce { target, antecedents, prev } => {
                    let (target, prev) = (*target, *prev);
                    w.reduced.push((target, antecedents.clone()));
                    let t = self.flow_walk(w, prev);
                    w.reduced.pop();
                    return t;
                }
            }
        }
    }

    /// What a label answered for this reference on an earlier read's walk,
    /// which is `tsc`'s cache of a flow type at a node more than one path
    /// reaches. A read late in a long body would otherwise walk every branch
    /// back to its start again.
    fn label_cached(&self, w: &Walk<'_, 'a>, f: FlowId) -> Option<Option<Flowed>> {
        let (epoch, t) = self.flow_labels.get(&(self.file, self.scope, f, w.reference, w.fingerprint))?;
        (*epoch == self.flow_epoch).then(|| t.clone())
    }

    fn label_keep(&mut self, w: &Walk<'_, 'a>, f: FlowId, t: &Option<Flowed>) {
        if w.incomplete {
            return;
        }
        self.flow_labels.insert((self.file, self.scope, f, w.reference, w.fingerprint), (self.flow_epoch, t.clone()));
    }

    fn join_flowed(&mut self, w: &Walk<'_, 'a>, paths: Vec<Option<Flowed>>) -> Option<Flowed> {
        if !paths.iter().any(Option::is_some) {
            return None;
        }
        // Every path left it as declared, which is most joins.
        if paths.iter().flatten().all(|p| *p == Flowed::Declared) {
            return Some(Flowed::Declared);
        }
        let types: Vec<Option<Ty>> = paths.into_iter().map(|p| p.map(|f| Self::spelled(w, f))).collect();
        let joined = self.join_flow_types(types, w.declared)?;
        Some(if joined == *w.declared { Flowed::Declared } else { Flowed::Ty(joined) })
    }

    /// Clauses `start..end` of a switch, taken: the values they name, or for
    /// a group holding the `default`, every value no other clause names. Only
    /// a clause naming a string literal narrows.
    fn narrow_switch(&mut self, r: RefId, t: Ty, stmt: &'a SwitchStatement<'a>, start: usize, end: usize) -> Ty {
        let literal = |c: &SwitchCase<'_>| match &c.test {
            Some(Expression::StringLiteral(l)) => Some(l.value.to_string()),
            _ => None,
        };
        let implicit = start == end;
        let group = &stmt.cases[start..end];
        if implicit || group.iter().any(|c| c.test.is_none()) {
            let others: Vec<String> = stmt
                .cases
                .iter()
                .enumerate()
                .filter(|(i, _)| implicit || *i < start || *i >= end)
                .filter_map(|(_, c)| literal(c))
                .collect();
            return self.narrow_by_case(r, t, &stmt.discriminant, &others, false);
        }
        let Some(lits) = group.iter().map(literal).collect::<Option<Vec<String>>>() else { return t };
        let mut found: Vec<Option<Ty>> = Vec::new();
        for lit in lits {
            let got = Some(self.narrow_by_case(r, t.clone(), &stmt.discriminant, std::slice::from_ref(&lit), true));
            if !found.contains(&got) {
                found.push(got);
            }
        }
        self.join_flow_types(found, &t).unwrap_or(t)
    }

    fn is_settled(&mut self, w: &mut Walk<'_, 'a>, func: oxc_syntax::node::NodeId) -> bool {
        if let Settled::Of(reference) = w.settled {
            w.settled = self.settled_capture(reference);
        }
        match w.settled {
            Settled::Known(b) => b,
            Settled::Expressions => !w.g.hoisted.contains(&func),
            Settled::Of(_) => unreachable!(),
        }
    }

    /// A captured binding is read at its narrowing where the function was
    /// made only where nothing can have changed it since: a `const`, a
    /// binding nothing writes, or `tsc`'s `isPastLastAssignment`, a `let`
    /// every write of which is in its own function and before the read.
    fn settled_capture(&mut self, reference: &'a Expression<'a>) -> Settled<'a> {
        let mut e = reference;
        loop {
            match e {
                Expression::Identifier(id) => {
                    let Some(s) = self.sym_of(id) else { return Settled::Known(false) };
                    if !self.a.var_mut.get(&s).copied().unwrap_or(true) || !self.written_anywhere(id) {
                        return Settled::Known(true);
                    }
                    let scoping = self.sem().scoping();
                    let Some(local) = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()) else {
                        return Settled::Known(false);
                    };
                    return match self.last_write(local) {
                        LastWrite::At(end) if end < id.span.start => Settled::Expressions,
                        _ => Settled::Known(false),
                    };
                }
                Expression::StaticMemberExpression(m) => e = &m.object,
                Expression::PrivateFieldExpression(m) => e = &m.object,
                Expression::ComputedMemberExpression(m) => e = &m.object,
                Expression::ParenthesizedExpression(p) => e = &p.expression,
                _ => return Settled::Known(false),
            }
        }
    }

    fn written_anywhere(&self, id: &IdentifierReference<'a>) -> bool {
        let scoping = self.sem().scoping();
        let Some(local) = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()) else {
            return true;
        };
        scoping.symbol_is_mutated(local)
    }

    /// Whether a binding is written from a function other than the one that
    /// declares it, where a call may change it under the reader. `tsc` reads
    /// past that, its types being erased; here a binding narrowed to `null`
    /// at its declaration is a test folded away while compiling.
    fn written_in_another_function(&mut self, b: &BindingIdentifier<'a>) -> bool {
        let Some(local) = b.symbol_id.get() else { return true };
        matches!(self.last_write(local), LastWrite::Elsewhere)
    }

    /// Where a binding's last write ends, `markNodeAssignments`: a write
    /// inside a statement counts as the end of the outermost statement
    /// between it and the declaration, so one in a loop reaches the loop's
    /// end, and a write from another function, or an `export { x }` that
    /// hands the binding to a reader who sees it change, is never past.
    fn last_write(&mut self, local: SymbolId) -> LastWrite {
        if let Some(known) = self.flow_last_write.get(&(self.file, local)) {
            return *known;
        }
        let scoping = self.sem().scoping();
        let nodes = self.sem().nodes();
        let function_of = |mut scope: oxc_syntax::scope::ScopeId| loop {
            if scoping.scope_flags(scope).is_function() {
                return Some(scope);
            }
            match scoping.scope_parent_id(scope) {
                Some(p) => scope = p,
                None => return None,
            }
        };
        let home = function_of(scoping.symbol_scope_id(local));
        let declared = nodes.kind(scoping.symbol_declaration(local)).span().start;
        let mut last = LastWrite::None;
        let mut exported = false;
        for r in scoping.get_resolved_references(local) {
            let node = r.node_id();
            exported |= matches!(nodes.parent_kind(node), AstKind::ExportSpecifier(_));
            if !r.is_write() {
                continue;
            }
            if function_of(nodes.get_node(node).scope_id()) != home {
                last = LastWrite::Elsewhere;
                break;
            }
            let mut end = nodes.kind(node).span().start;
            let mut at = node;
            loop {
                let kind = nodes.kind(at);
                if kind.span().start <= declared {
                    break;
                }
                if matches!(
                    kind,
                    AstKind::VariableDeclaration(_)
                        | AstKind::ExpressionStatement(_)
                        | AstKind::IfStatement(_)
                        | AstKind::DoWhileStatement(_)
                        | AstKind::WhileStatement(_)
                        | AstKind::ForStatement(_)
                        | AstKind::ForInStatement(_)
                        | AstKind::ForOfStatement(_)
                        | AstKind::WithStatement(_)
                        | AstKind::SwitchStatement(_)
                        | AstKind::TryStatement(_)
                ) || matches!(kind, AstKind::Class(c) if c.is_declaration())
                {
                    end = kind.span().end;
                }
                let parent = nodes.parent_id(at);
                if parent == at {
                    break;
                }
                at = parent;
            }
            last = match last {
                LastWrite::At(prev) => LastWrite::At(prev.max(end)),
                _ => LastWrite::At(end),
            };
        }
        if exported && !matches!(last, LastWrite::Elsewhere) {
            last = LastWrite::Exported;
        }
        self.flow_last_write.insert((self.file, local), last);
        last
    }
}

#[derive(Clone, Copy)]
pub(in crate::infer) enum LastWrite {
    None,
    At(u32),
    /// Named by an `export { x }`, whose reader sees it change.
    Exported,
    Elsewhere,
}

/// The base of a `?.` or the left of a `??`, known present or known absent.
fn present_or_absent(t: Ty, present: bool) -> Ty {
    match (&t, present) {
        (Ty::Null | Ty::Undef | Ty::Void, true) => Ty::Never,
        (Ty::Opt(inner, _), true) => (**inner).clone(),
        (_, true) => t,
        (Ty::Null | Ty::Undef | Ty::Void, false) => t,
        (Ty::Opt(_, n), false) if n.null && !n.undef => Ty::Null,
        (Ty::Opt(_, n), false) if n.undef && !n.null => Ty::Undef,
        (Ty::Opt(..), false) => t,
        (Ty::Unknown | Ty::Any | Ty::Error, false) => t,
        (_, false) => Ty::Never,
    }
}

fn fingerprint(t: &Ty) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    t.hash(&mut h);
    h.finish()
}
