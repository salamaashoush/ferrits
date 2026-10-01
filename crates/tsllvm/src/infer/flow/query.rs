//! What a reference holds where it is read: `getFlowTypeOfReference`, walking
//! the graph backwards from the read.
//!
//! The walk stops at the assignment that last wrote the reference, narrows by
//! every test it passes that reads the reference, and joins at every label.
//! A loop label reached again from its own back edge answers what the paths
//! walked so far answered, as `getTypeAtFlowLoopLabel` does.

use std::rc::Rc;

use oxc_ast::ast::*;

use super::facts::{Facts, FileFacts};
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
}

/// What a walk found: the declared type, kept unspelled because it is the
/// common answer and may be large, or something narrower.
#[derive(Clone, PartialEq)]
enum Flowed {
    Declared,
    Ty(Ty),
}

#[derive(Clone, Copy)]
pub(in crate::infer) enum Settled<'a> {
    Known(bool),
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
        loop {
            match w.g.node(f) {
                Flow::Unreachable => return None,
                Flow::Start(func) => {
                    if let Some(func) = func
                        && let Some(created) = w.g.created.get(func)
                        && self.is_settled(w)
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
                    let ants = match w.reduced.iter().rev().find(|(l, _)| *l == f) {
                        Some((_, r)) => r.clone(),
                        None => ants.clone(),
                    };
                    let mut paths = Vec::with_capacity(ants.len());
                    for a in &ants {
                        paths.push(self.flow_walk(w, *a));
                    }
                    let t = self.join_flowed(w, paths);
                    w.done.push((f, t.clone()));
                    return t;
                }
                Flow::Loop(ants) => {
                    if let Some((_, t)) = w.done.iter().find(|(d, _)| *d == f) {
                        return t.clone();
                    }
                    if let Some((_, partial)) = w.open.iter().find(|(l, _)| *l == f) {
                        let partial = partial.clone();
                        return self.join_flowed(w, partial);
                    }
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

    fn is_settled(&mut self, w: &mut Walk<'_, 'a>) -> bool {
        let known = match w.settled {
            Settled::Known(b) => b,
            Settled::Of(reference) => self.settled_capture(reference),
        };
        w.settled = Settled::Known(known);
        known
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
        if let Some(known) = self.flow_elsewhere.get(&(self.file, local)) {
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
        let elsewhere = scoping
            .get_resolved_references(local)
            .filter(|r| r.is_write())
            .any(|r| function_of(nodes.get_node(r.node_id()).scope_id()) != home);
        self.flow_elsewhere.insert((self.file, local), elsewhere);
        elsewhere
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
