//! What a reference holds where it is read: `getFlowTypeOfReference`, walking
//! the graph backwards from the read.
//!
//! The walk stops at the assignment that last wrote the reference, narrows by
//! every condition it passes on the way, and joins at every label. A test is
//! narrowed by the rules `narrow` already has, asked about this one reference
//! under the type the walk reached it with.

use std::rc::Rc;

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use rustc_hash::FxHashMap as HashMap;

use super::{Flow, FlowId, Graph, Source, Target, bind};
use crate::infer::Infer;
use crate::ty::{Nullish, Ty};

/// One question: this reference, keyed the way the narrowing map keys it.
struct Walk<'g, 'a> {
    g: &'g Graph<'a>,
    key: String,
    /// The binding `key` starts at, which a test has to read to say
    /// anything about the reference.
    root: u32,
    declared: Ty,
    /// The loop labels being walked, each with what its antecedents walked
    /// so far answered. A back edge arriving at one again answers that, which
    /// is the path into the loop, rather than walking forever: `tsc`'s
    /// `getTypeAtFlowLoopLabel`.
    open: Vec<(FlowId, Vec<Option<Ty>>)>,
    done: HashMap<FlowId, Option<Ty>>,
    /// A `finally`'s label, walked with the antecedents of the one path out
    /// of it the walk came in by.
    reduced: HashMap<FlowId, Vec<FlowId>>,
    /// Whether the answer being built read a node not yet typed, or a loop's
    /// partial answer, and so is not one to keep past this read.
    incomplete: bool,
    shared: std::rc::Rc<str>,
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
            return g.clone();
        }
        let g = Rc::new(bind(self.graph.unit(file).program));
        self.flows[i] = Some(g.clone());
        g
    }

    /// What `reference` holds where it is read, given the type it was
    /// declared with, or `None` where it is not a reference the graph tagged.
    /// A read no path reaches holds what it was declared.
    pub(in crate::infer) fn flow_ty(&mut self, reference: &'a Expression<'a>, declared: &Ty) -> Option<Ty> {
        let g = self.flow_graph(self.file);
        let at = g.flow_at(reference.node_id())?;
        let key = self.path_key(reference)?;
        let root = self.root_id(key.split('.').next().unwrap_or_default());
        // Nothing in the file tests the binding, and a store cannot narrow
        // a type that is not a union, so the walk could only find the
        // declared type.
        if !reduces_by_store(declared) && !self.file_reads(&g).contains(&root) {
            return Some(declared.clone());
        }
        let mut w = Walk {
            g: &g,
            key,
            root,
            declared: declared.clone(),
            open: Vec::new(),
            done: HashMap::default(),
            reduced: HashMap::default(),
            incomplete: false,
            shared: std::rc::Rc::from(""),
        };
        w.shared = std::rc::Rc::from(w.key.as_str());
        Some(self.flow_walk(&mut w, at, reference).unwrap_or_else(|| declared.clone()))
    }

    /// The type at `f`, or `None` where no path reaches it.
    fn flow_walk(&mut self, w: &mut Walk<'_, 'a>, mut f: FlowId, reference: &'a Expression<'a>) -> Option<Ty> {
        loop {
            match w.g.node(f) {
                Flow::Unreachable => return None,
                Flow::Start(func) => {
                    if let Some(func) = func
                        && let Some(created) = w.g.created.get(func)
                        && self.settled_capture(reference)
                    {
                        f = *created;
                        continue;
                    }
                    return Some(w.declared.clone());
                }
                Flow::Assign { target, source, prev } => match self.writes(&w.g, f, target, w.root, &w.key) {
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
                            return Some(w.declared.clone());
                        }
                        if let Source::Computed = source {
                            let prev = *prev;
                            return self.flow_walk(w, prev, reference).map(|t| t.widen_lits());
                        }
                        if let Source::Value(e) = source
                            && self.ty_at_opt(e.node_id()).is_none()
                        {
                            w.incomplete = true;
                        }
                        let declared = w.declared.clone();
                        let store = matches!(target, Target::Name(_) | Target::Member(_));
                        return Some(self.assigned(source, &declared, store));
                    }
                    Writes::Base => return Some(w.declared.clone()),
                    Writes::No => f = *prev,
                },
                Flow::Cond { test, positive, optional, prev } => {
                    if !self.node_facts(&w.g, f).reads.contains(&w.root) {
                        f = *prev;
                        continue;
                    }
                    let (test, positive, optional, prev) = (*test, *positive, *optional, *prev);
                    let t = self.flow_walk(w, prev, reference)?;
                    return Some(self.narrow_one(&w.key, t, test, positive, optional));
                }
                Flow::Tested { target, positive, optional, prev } => {
                    let (positive, optional, prev) = (*positive, *optional, *prev);
                    if !matches!(self.writes(&w.g, f, target, w.root, &w.key), Writes::This) {
                        f = prev;
                        continue;
                    }
                    let t = self.flow_walk(w, prev, reference)?;
                    return Some(if optional || positive { present_or_absent(t, positive) } else { t });
                }
                Flow::Switch { stmt, start, end, prev } => {
                    if !self.node_facts(&w.g, f).reads.contains(&w.root) {
                        f = *prev;
                        continue;
                    }
                    let (stmt, start, end, prev) = (*stmt, *start, *end, *prev);
                    let t = self.flow_walk(w, prev, reference)?;
                    return Some(self.narrow_switch(&w.key, t, stmt, start, end));
                }
                Flow::Call { call, prev } => {
                    if !self.node_facts(&w.g, f).reads.contains(&w.root) {
                        f = *prev;
                        continue;
                    }
                    let (call, prev) = (*call, *prev);
                    let t = self.flow_walk(w, prev, reference)?;
                    return Some(self.narrow_assertion_one(&w.key, t, call));
                }
                Flow::Branch(ants) => {
                    if let Some(t) = w.done.get(&f) {
                        return t.clone();
                    }
                    let reduced = w.reduced.get(&f).cloned();
                    let cache = reduced.is_none().then(|| self.flow_cache_key(w, f));
                    if let Some(k) = &cache
                        && let Some(t) = self.flow_cached(k)
                    {
                        return t;
                    }
                    let ants = reduced.unwrap_or_else(|| ants.clone());
                    let outer = std::mem::replace(&mut w.incomplete, false);
                    let mut types = Vec::new();
                    for a in &ants {
                        types.push(self.flow_walk(w, *a, reference));
                    }
                    let t = self.join_flow_types(types, &w.declared.clone());
                    w.done.insert(f, t.clone());
                    if let Some(k) = cache
                        && !w.incomplete
                    {
                        self.flow_cache.insert(k, (self.flow_epoch, t.clone()));
                    }
                    w.incomplete |= outer;
                    return t;
                }
                Flow::Loop(ants) => {
                    if let Some(t) = w.done.get(&f) {
                        return t.clone();
                    }
                    if let Some((_, partial)) = w.open.iter().find(|(l, _)| *l == f) {
                        let partial = partial.clone();
                        w.incomplete = true;
                        return self.join_flow_types(partial, &w.declared.clone());
                    }
                    let cache = self.flow_cache_key(w, f);
                    if let Some(t) = self.flow_cached(&cache) {
                        return t;
                    }
                    let outer = std::mem::replace(&mut w.incomplete, false);
                    let ants = ants.clone();
                    w.open.push((f, Vec::new()));
                    let mut types = Vec::new();
                    for a in &ants {
                        let t = self.flow_walk(w, *a, reference);
                        if let Some((_, partial)) = w.open.iter_mut().find(|(l, _)| *l == f) {
                            partial.push(t.clone());
                        }
                        types.push(t);
                    }
                    w.open.retain(|(l, _)| *l != f);
                    let t = self.join_flow_types(types, &w.declared.clone());
                    w.done.insert(f, t.clone());
                    if !w.incomplete {
                        self.flow_cache.insert(cache, (self.flow_epoch, t.clone()));
                    }
                    w.incomplete |= outer;
                    return t;
                }
                Flow::Reduce { target, antecedents, prev } => {
                    let (target, prev) = (*target, *prev);
                    let saved = w.reduced.insert(target, antecedents.clone());
                    let t = self.flow_walk(w, prev, reference);
                    match saved {
                        Some(s) => w.reduced.insert(target, s),
                        None => w.reduced.remove(&target),
                    };
                    return t;
                }
            }
        }
    }

    fn flow_cache_key(&self, w: &Walk<'_, 'a>, f: FlowId) -> super::CacheKey {
        (self.file, f, self.scope, w.shared.clone(), w.declared.clone())
    }

    fn flow_cached(&self, k: &super::CacheKey) -> Option<Option<Ty>> {
        match self.flow_cache.get(k) {
            Some((epoch, t)) if *epoch == self.flow_epoch => Some(t.clone()),
            _ => None,
        }
    }

    /// What every path into a label leaves the reference holding, as one
    /// type: the paths' own where they agree, the members of the declared
    /// type they hold between them where that is a type this program already
    /// has, and the declared type otherwise. A path narrowed to `never` adds
    /// nothing, and none reaching the label is `None`.
    ///
    /// Nothing is interned here. A join is asked once per read, of types the
    /// read may not keep, and a sum made for one would be a layout the
    /// program never asked for.
    fn join_flow_types(&mut self, paths: Vec<Option<Ty>>, declared: &Ty) -> Option<Ty> {
        let reached = paths.iter().any(Option::is_some);
        let mut types: Vec<Ty> = Vec::new();
        for t in paths.into_iter().flatten() {
            if t != Ty::Never && !types.contains(&t) {
                types.push(t);
            }
        }
        match types.len() {
            0 => reached.then_some(Ty::Never),
            1 => types.pop(),
            _ => {
                if types.contains(declared) {
                    return Some(declared.clone());
                }
                let joined = self.join_paths(types, declared);
                Some(match joined {
                    Some(t) if self.related(&t, declared) && !self.covers(&t, declared) => t,
                    _ => declared.clone(),
                })
            }
        }
    }

    fn join_paths(&self, types: Vec<Ty>, declared: &Ty) -> Option<Ty> {
        let mut absent = Nullish { null: false, undef: false };
        let mut present: Vec<Ty> = Vec::new();
        for t in types {
            let core = match t {
                Ty::Null => {
                    absent.null = true;
                    continue;
                }
                Ty::Undef | Ty::Void => {
                    absent.undef = true;
                    continue;
                }
                Ty::Opt(inner, n) => {
                    absent = absent.union(n);
                    *inner
                }
                other => other,
            };
            if !present.contains(&core) {
                present.push(core);
            }
        }
        let core = match present.len() {
            0 => None,
            1 => present.pop(),
            _ => Some(self.join_present(present, declared.inner())?),
        };
        match (core, absent.null || absent.undef) {
            (Some(c), false) => Some(c),
            (Some(c), true) if !c.is_opt() => Some(Ty::Opt(Box::new(c), absent)),
            (None, true) if absent.null && !absent.undef => Some(Ty::Null),
            (None, true) if absent.undef && !absent.null => Some(Ty::Undef),
            _ => None,
        }
    }

    /// Several present types as one: a literal set's members together, or
    /// the members of a declared sum or union of layouts that the program
    /// already has a type for.
    fn join_present(&self, present: Vec<Ty>, declared: &Ty) -> Option<Ty> {
        if present.iter().all(|t| matches!(t, Ty::StrLit(_) | Ty::StrSet(_))) {
            let mut all: Vec<String> = Vec::new();
            for t in &present {
                match t {
                    Ty::StrLit(l) => all.push(l.clone()),
                    Ty::StrSet(ls) => all.extend(ls.iter().cloned()),
                    _ => {}
                }
            }
            all.sort();
            all.dedup();
            return Some(Ty::StrSet(all));
        }
        if present.iter().all(|t| matches!(t, Ty::Bool | Ty::BoolLit(_))) {
            return Some(Ty::Bool);
        }
        if present.iter().all(|t| matches!(t, Ty::NumSet(_))) {
            let mut all: Vec<i64> = present.iter().flat_map(|t| match t {
                Ty::NumSet(n) => n.clone(),
                _ => Vec::new(),
            }).collect();
            all.sort_unstable();
            all.dedup();
            return Some(Ty::NumSet(all));
        }
        let members = self.a.layout_members(declared).or_else(|| self.a.tagged_members(declared))?;
        let mut held: Vec<Ty> = Vec::new();
        for t in &present {
            let parts = self.a.layout_members(t).or_else(|| self.a.tagged_members(t)).unwrap_or_else(|| vec![t.clone()]);
            for p in parts {
                if !members.contains(&p) {
                    return None;
                }
                if !held.contains(&p) {
                    held.push(p);
                }
            }
        }
        if members.iter().filter(|m| **m != Ty::Described).all(|m| held.contains(m)) {
            return Some(declared.clone());
        }
        held.sort();
        if let Some(i) = self.a.sum_of(&held) {
            return Some(Ty::Sum(i));
        }
        let owners: Vec<crate::mir::FieldOwner> = held
            .iter()
            .filter_map(|m| match m {
                Ty::Shape(i) => Some(crate::mir::FieldOwner::Shape(*i)),
                Ty::Class(c) => Some(crate::mir::FieldOwner::Class(c.clone())),
                _ => None,
            })
            .collect();
        if owners.len() == held.len() {
            for (i, u) in self.a.unions.iter().enumerate() {
                let mut have: Vec<&crate::mir::FieldOwner> = u.members.iter().map(|(_, o)| o).collect();
                have.sort();
                let mut want: Vec<&crate::mir::FieldOwner> = owners.iter().collect();
                want.sort();
                if have == want {
                    return Some(Ty::Union(i as u32));
                }
            }
        }
        None
    }

    /// Whether an expression reads anything typed `any`, at any depth.
    fn reads_any(&self, e: &'a Expression<'a>) -> bool {
        struct Find<'s, 'i> {
            inf: &'s Infer<'i>,
            found: bool,
        }
        impl<'i> Visit<'i> for Find<'_, 'i> {
            fn visit_expression(&mut self, e: &Expression<'i>) {
                if self.found {
                    return;
                }
                if self.inf.ty_at_opt(e.node_id()).is_some_and(|t| holds_any(&t, 0)) {
                    self.found = true;
                    return;
                }
                oxc_ast_visit::walk::walk_expression(self, e);
            }
            fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'i>) {}
            fn visit_function(&mut self, _: &Function<'i>, _: oxc_syntax::scope::ScopeFlags) {}
        }
        let mut find = Find { inf: self, found: false };
        find.visit_expression(e);
        find.found
    }

    /// Whether a value of `got` goes where `want` is declared, asked without
    /// recording anything. The relation the checker asks while typing writes
    /// down the boxes, views and widened layouts a store licenses; a question
    /// the flow walk asks of a type it may not keep licenses nothing.
    fn related(&self, got: &Ty, want: &Ty) -> bool {
        let boxed = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let assuming = std::cell::RefCell::new(rustc_hash::FxHashSet::default());
        let widened = std::cell::RefCell::new(rustc_hash::FxHashSet::default());
        let viewed = std::cell::RefCell::new(rustc_hash::FxHashSet::default());
        crate::relation::TypeRelation {
            a: &self.a,
            boxed: &boxed,
            assuming: &assuming,
            widened: &widened,
            viewed: &viewed,
            no_views: false,
            type_level: false,
        }
        .compatible(got, want)
    }

    /// Whether `t` holds every member of a tagged `declared`, the described
    /// box aside, which only a declared type can carry.
    fn covers(&self, t: &Ty, declared: &Ty) -> bool {
        if self.related(declared, t) {
            return true;
        }
        let Some(want) = self.a.tagged_members(declared) else { return false };
        let mut have = match t {
            Ty::Opt(inner, n) => {
                let mut v = self.a.tagged_members(inner).unwrap_or_else(|| vec![(**inner).clone()]);
                if n.null {
                    v.push(Ty::Null);
                }
                if n.undef {
                    v.push(Ty::Undef);
                }
                v
            }
            other => self.a.tagged_members(other).unwrap_or_else(|| vec![other.clone()]),
        };
        have.sort();
        want.iter().filter(|m| **m != Ty::Described).all(|m| have.contains(m))
    }

    /// A captured binding is read at its narrowing where the function was
    /// made only where nothing can have changed it since: a `const`, or a
    /// binding nothing writes.
    fn settled_capture(&self, reference: &'a Expression<'a>) -> bool {
        let mut e = reference;
        loop {
            match e {
                Expression::Identifier(id) => {
                    return self.sym_of(id).is_some_and(|s| !self.a.var_mut.get(&s).copied().unwrap_or(true) || !self.written_anywhere(id));
                }
                Expression::StaticMemberExpression(m) => e = &m.object,
                Expression::PrivateFieldExpression(m) => e = &m.object,
                Expression::ComputedMemberExpression(m) => e = &m.object,
                Expression::ParenthesizedExpression(p) => e = &p.expression,
                _ => return false,
            }
        }
    }

    /// Whether a binding is written from a function other than the one that
    /// declares it, where a call may change it under the reader. `tsc` reads
    /// past that, its types being erased; here a binding narrowed to `null`
    /// at its declaration is a test folded away while compiling.
    fn written_in_another_function(&self, b: &BindingIdentifier<'a>) -> bool {
        let Some(local) = b.symbol_id.get() else { return true };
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
        scoping
            .get_resolved_references(local)
            .filter(|r| r.is_write())
            .any(|r| function_of(nodes.get_node(r.node_id()).scope_id()) != home)
    }

    fn written_anywhere(&self, id: &IdentifierReference<'a>) -> bool {
        let scoping = self.sem().scoping();
        let Some(local) = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()) else {
            return true;
        };
        scoping.get_resolved_references(local).any(|r| r.is_write())
    }

    fn root_id(&mut self, root: &str) -> u32 {
        if let Some(i) = self.flow_root_ids.get(root) {
            return *i;
        }
        let i = self.flow_root_ids.len() as u32;
        self.flow_root_ids.insert(root.to_string(), i);
        i
    }

    /// What a node writes and which bindings its test reads, worked out the
    /// first time a walk passes it.
    fn node_facts(&mut self, g: &Graph<'a>, at: FlowId) -> Rc<Facts> {
        let file = self.file as usize;
        if self.flow_facts.len() <= file {
            self.flow_facts.resize_with(file + 1, Vec::new);
        }
        if self.flow_facts[file].len() < g.nodes.len() {
            self.flow_facts[file].resize(g.nodes.len(), None);
        }
        if let Some(f) = &self.flow_facts[file][at as usize] {
            return f.clone();
        }
        let mut facts = Facts::default();
        match g.node(at) {
            Flow::Assign { target, .. } | Flow::Tested { target, .. } => {
                let written: Option<String> = match target {
                    Target::Name(id) => self.sym_of(id).map(|s| format!("v{}", s.index())),
                    Target::Binding(b) => self.binding_sym(b).map(|s| format!("v{}", self.a.aliased(s).index())),
                    Target::Member(m) => match m {
                        MemberExpression::StaticMemberExpression(s) => self.member_key(s),
                        MemberExpression::PrivateFieldExpression(p) => self.private_key(p),
                        // A store through a key may land on any element, so
                        // what it writes is everything under its base.
                        MemberExpression::ComputedMemberExpression(c) => {
                            facts.anywhere = true;
                            self.path_key(&c.object)
                        }
                    },
                };
                if let Some(w) = written {
                    facts.root = Some(self.root_id(w.split('.').next().unwrap_or_default()));
                    facts.written = Some(Rc::from(w.as_str()));
                }
            }
            Flow::Cond { test, .. } => self.reads_of(g, test, &mut facts.reads, 0),
            Flow::Switch { stmt, .. } => self.reads_of(g, &stmt.discriminant, &mut facts.reads, 0),
            Flow::Call { call, .. } => {
                for a in call.arguments.iter().filter_map(|a| a.as_expression()) {
                    self.reads_of(g, a, &mut facts.reads, 0);
                }
            }
            _ => {}
        }
        let facts = Rc::new(facts);
        self.flow_facts[file][at as usize] = Some(facts.clone());
        facts
    }

    /// The bindings a test reads, as root ids, through any `const` holding a
    /// test that it names.
    fn reads_of(&mut self, g: &Graph<'a>, test: &'a Expression<'a>, out: &mut Vec<u32>, depth: u32) {
        let mut found = Vec::new();
        let mut aliases = Vec::new();
        {
            let mut find = Find { inf: self, g, found: &mut found, aliases: &mut aliases };
            find.visit_expression(test);
        }
        for r in found {
            let id = self.root_id(&r);
            if !out.contains(&id) {
                out.push(id);
            }
        }
        if depth < 8 {
            for a in aliases {
                self.reads_of(g, a, out, depth + 1);
            }
        }
    }

    /// Every binding any test in the file reads.
    fn file_reads(&mut self, g: &Graph<'a>) -> Rc<rustc_hash::FxHashSet<u32>> {
        if let Some(r) = self.flow_file_reads.get(&self.file) {
            return r.clone();
        }
        let mut all = rustc_hash::FxHashSet::default();
        for i in 0..g.nodes.len() {
            if matches!(g.node(i as FlowId), Flow::Cond { .. } | Flow::Switch { .. } | Flow::Call { .. }) {
                all.extend(self.node_facts(g, i as FlowId).reads.iter().copied());
            }
        }
        let all = Rc::new(all);
        self.flow_file_reads.insert(self.file, all.clone());
        all
    }

    fn writes(&mut self, g: &Graph<'a>, at: FlowId, _target: &Target<'a>, root: u32, key: &str) -> Writes {
        let facts = self.node_facts(g, at);
        if facts.root != Some(root) {
            return Writes::No;
        }
        let Some(written) = &facts.written else { return Writes::No };
        let below = |base: &str| key.len() > base.len() && key.starts_with(base) && key.as_bytes()[base.len()] == b'.';
        if facts.anywhere {
            return if below(written) { Writes::Base } else { Writes::No };
        }
        if **written == *key {
            Writes::This
        } else if below(written) {
            Writes::Base
        } else {
            Writes::No
        }
    }

    /// What a store leaves the reference holding: `tsc`'s narrowing by
    /// assignment, which narrows only a declared union, to the members of it
    /// the stored value may be. A declared type that is not one is what the
    /// reference holds whatever was stored, so `const c: Base = new Derived()`
    /// reads as a `Base`.
    fn assigned(&mut self, source: &Source<'a>, declared: &Ty, store: bool) -> Ty {
        let Source::Value(e) = source else { return declared.clone() };
        // A value read out of an `any` is recorded at the type it was read
        // as, which says what was asked for rather than what arrived: `tsc`
        // reduces by `any` itself, which keeps every member.
        if self.reads_any(e) {
            return declared.clone();
        }
        match self.ty_at_opt(e.node_id()) {
            Some(got) if !matches!(got.inner(), Ty::Error) => self.reduced_by(declared, &got, store),
            _ => declared.clone(),
        }
    }

    /// `getAssignmentReducedType`: the members of `declared` a value of type
    /// `got` may be, or `declared` where that is not a set this checker can
    /// write down.
    fn reduced_by(&mut self, declared: &Ty, got: &Ty, store: bool) -> Ty {
        if got == declared {
            return declared.clone();
        }
        if *got == Ty::Never {
            return Ty::Never;
        }
        match declared {
            // Not `tsc`'s rule, which leaves an `any` an `any`: this checker
            // holds what was stored in one, which is how a call through it
            // is typed at all.
            Ty::Any if store => got.clone(),
            Ty::Opt(inner, n) => {
                let (present, absent) = match got {
                    Ty::Opt(g, gn) => (Some(&**g), *gn),
                    Ty::Null => (None, Nullish::NULL),
                    Ty::Undef | Ty::Void => (None, Nullish::UNDEF),
                    other => (Some(other), Nullish { null: false, undef: false }),
                };
                let keep = Nullish { null: n.null && absent.null, undef: n.undef && absent.undef };
                let inner_kept = present.map(|g| self.reduced_by(inner, g, store));
                match (inner_kept, keep.null || keep.undef) {
                    (Some(i), false) => i,
                    (Some(i), true) if !i.is_opt() => Ty::Opt(Box::new(i), keep),
                    (None, true) if keep.null && !keep.undef => Ty::Null,
                    (None, true) if keep.undef && !keep.null => Ty::Undef,
                    _ => declared.clone(),
                }
            }
            Ty::Bool => match got {
                Ty::BoolLit(_) => got.clone(),
                _ => declared.clone(),
            },
            Ty::StrSet(members) => match got {
                Ty::StrLit(l) if members.contains(l) => got.clone(),
                Ty::StrSet(g) if g.iter().all(|l| members.contains(l)) => got.clone(),
                _ => declared.clone(),
            },
            Ty::NumSet(members) => match got {
                Ty::NumSet(g) if g.iter().all(|l| members.contains(l)) => got.clone(),
                _ => declared.clone(),
            },
            // `object` and `{}` are sums here and are not unions to `tsc`:
            // what holds the described box is one of those.
            Ty::Sum(_) | Ty::Union(_) => match self.a.tagged_members(declared) {
                Some(members) if members.contains(got) && !members.contains(&Ty::Described) => got.clone(),
                _ => declared.clone(),
            },
            _ => declared.clone(),
        }
    }

    /// One test, read for one reference that held `t` going into it.
    fn narrow_one(&mut self, key: &str, t: Ty, test: &'a Expression<'a>, positive: bool, optional: bool) -> Ty {
        if optional {
            if self.path_key(test).as_deref() != Some(key) {
                return t;
            }
            return present_or_absent(t, positive);
        }
        let saved = std::mem::take(&mut self.narrowed);
        self.narrowed.insert(key.to_string(), t.clone());
        let _ = self.narrow(test, positive);
        let out = self.narrowed.get(key).cloned().unwrap_or(t);
        self.narrowed = saved;
        out
    }

    /// Clauses `start..end` of a switch, taken: the values they name, or
    /// for a group holding the `default`, every value no other clause names.
    /// Only a clause naming a string literal narrows, as an arm of `tc_stmt`'s
    /// switch does.
    fn narrow_switch(&mut self, key: &str, t: Ty, stmt: &'a SwitchStatement<'a>, start: usize, end: usize) -> Ty {
        let literal = |c: &SwitchCase<'_>| match &c.test {
            Some(Expression::StringLiteral(l)) => Some(l.value.to_string()),
            _ => None,
        };
        let implicit = start == end;
        let group = &stmt.cases[start..end];
        let has_default = implicit || group.iter().any(|c| c.test.is_none());
        let saved = std::mem::take(&mut self.narrowed);
        let out = if has_default {
            let others: Vec<String> = stmt
                .cases
                .iter()
                .enumerate()
                .filter(|(i, _)| implicit || *i < start || *i >= end)
                .filter_map(|(_, c)| literal(c))
                .collect();
            self.narrowed.insert(key.to_string(), t.clone());
            let _ = self.narrow_case(&stmt.discriminant, &others, false);
            self.narrowed.get(key).cloned().unwrap_or(t)
        } else if let Some(lits) = group.iter().map(literal).collect::<Option<Vec<String>>>() {
            let mut found: Vec<Ty> = Vec::new();
            for lit in lits {
                self.narrowed.clear();
                self.narrowed.insert(key.to_string(), t.clone());
                let _ = self.narrow_case(&stmt.discriminant, std::slice::from_ref(&lit), true);
                let got = self.narrowed.get(key).cloned().unwrap_or_else(|| t.clone());
                if !found.contains(&got) {
                    found.push(got);
                }
            }
            match found.len() {
                1 => found.pop().unwrap_or(t),
                _ => match self.join_types(found) {
                    Some(j) if self.related(&j, &t) => j,
                    _ => t,
                },
            }
        } else {
            t
        };
        self.narrowed = saved;
        out
    }

    fn narrow_assertion_one(&mut self, key: &str, t: Ty, call: &'a CallExpression<'a>) -> Ty {
        let saved = std::mem::take(&mut self.narrowed);
        self.narrowed.insert(key.to_string(), t.clone());
        let _ = self.narrow_assertion(call);
        let out = self.narrowed.get(key).cloned().unwrap_or(t);
        self.narrowed = saved;
        out
    }
}

/// Whether a test reads the binding a reference starts at, which it has to
/// for the test to say anything about it.
/// What a flow node says, in terms a walk compares cheaply: the root and
/// key an assignment writes, and the roots a test reads.
#[derive(Default)]
pub(in crate::infer) struct Facts {
    root: Option<u32>,
    written: Option<Rc<str>>,
    /// The store goes through a computed key, so it writes everything under
    /// `written` rather than `written` itself.
    anywhere: bool,
    reads: Vec<u32>,
}

struct Find<'s, 'i> {
    inf: &'s Infer<'i>,
    g: &'s Graph<'i>,
    found: &'s mut Vec<String>,
    aliases: &'s mut Vec<&'i Expression<'i>>,
}

impl<'i> Visit<'i> for Find<'_, 'i> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'i>) {
        let sym = self.inf.sym_of(id);
        let key = sym.map_or_else(|| format!("g{}", id.name), |s| format!("v{}", s.index()));
        if !self.found.contains(&key) {
            self.found.push(key);
        }
        let scoping = self.inf.sem().scoping();
        if let Some(local) = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id())
            && let Some(init) = self.g.aliases.get(&local)
        {
            self.aliases.push(init);
        }
    }
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        if !self.found.iter().any(|r| r == "this") {
            self.found.push("this".into());
        }
    }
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

fn holds_any(t: &Ty, depth: u32) -> bool {
    if depth > 6 {
        return false;
    }
    match t {
        Ty::Any => true,
        Ty::Opt(i, _) | Ty::Array(i) | Ty::Dict(i) | Ty::Set(i) | Ty::Promise(i) | Ty::Iter(i) => holds_any(i, depth + 1),
        Ty::Map(k, v) => holds_any(k, depth + 1) || holds_any(v, depth + 1),
        Ty::Fn(f) => f.any || holds_any(&f.ret, depth + 1),
        _ => false,
    }
}

/// Whether a store can leave a reference of this declared type holding
/// something narrower, which is `tsc`'s rule that only a union narrows by
/// assignment, and this checker's that an `any` holds what was stored.
fn reduces_by_store(t: &Ty) -> bool {
    matches!(t, Ty::Opt(..) | Ty::Sum(_) | Ty::Union(_) | Ty::StrSet(_) | Ty::NumSet(_) | Ty::Bool | Ty::Any)
}
