//! Putting types together where paths meet, and what a store leaves: the
//! union a label answers, and `getAssignmentReducedType`.
//!
//! Nothing here interns a type or records what the relation would license.
//! A join is asked once per read, of types the read may not keep, and a sum
//! made for one would be a layout the program never asked for.

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;

use super::Source;
use crate::infer::Infer;
use crate::ty::{Nullish, Ty};

impl<'a> Infer<'a> {
    /// What every path into a label leaves the reference holding, as one
    /// type: the paths' own where they agree, the members of the declared
    /// type they hold between them where that is a type this program already
    /// has, and the declared type otherwise. A path narrowed to `never` adds
    /// nothing, and none reaching the label is `None`.
    pub(in crate::infer) fn join_flow_types(&mut self, paths: Vec<Option<Ty>>, declared: &Ty) -> Option<Ty> {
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
                Some(match self.join_paths(types, declared) {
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
            let mut all: Vec<i64> = present
                .iter()
                .flat_map(|t| match t {
                    Ty::NumSet(n) => n.clone(),
                    _ => Vec::new(),
                })
                .collect();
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
        let mut owners: Vec<crate::mir::FieldOwner> = held
            .iter()
            .filter_map(|m| match m {
                Ty::Shape(i) => Some(crate::mir::FieldOwner::Shape(*i)),
                Ty::Class(c) => Some(crate::mir::FieldOwner::Class(c.clone())),
                _ => None,
            })
            .collect();
        if owners.len() != held.len() {
            return None;
        }
        owners.sort();
        self.a.unions.iter().position(|u| {
            let mut have: Vec<&crate::mir::FieldOwner> = u.members.iter().map(|(_, o)| o).collect();
            have.sort();
            have.len() == owners.len() && have.iter().zip(&owners).all(|(a, b)| *a == b)
        })
        .map(|i| Ty::Union(i as u32))
    }

    /// Whether a value of `got` goes where `want` is declared, asked without
    /// recording anything. The relation the checker asks while typing writes
    /// down the boxes, views and widened layouts a store licenses; a question
    /// the flow walk asks of a type it may not keep licenses nothing.
    pub(in crate::infer) fn related(&self, got: &Ty, want: &Ty) -> bool {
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
    /// box aside, which only a declared type can carry: `unknown` split by a
    /// test and joined again is `unknown`, not a sum of its six shapes.
    fn covers(&self, t: &Ty, declared: &Ty) -> bool {
        if self.related(declared, t) {
            return true;
        }
        let Some(want) = self.a.tagged_members(declared) else { return false };
        let have = match t {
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
        want.iter().filter(|m| **m != Ty::Described).all(|m| have.contains(m))
    }

    /// What a store leaves the reference holding: `tsc`'s narrowing by
    /// assignment, which narrows only a declared union, to the members of it
    /// the stored value may be. A declared type that is not one is what the
    /// reference holds whatever was stored, so `const c: Base = new Derived()`
    /// reads as a `Base`. `delete` leaves the declared type too: a field is
    /// read through its declared slot, and a read of a `number | undefined`
    /// field at `undefined` is not one the builder has.
    pub(in crate::infer) fn assigned(&mut self, source: &Source<'a>, declared: &Ty, store: bool) -> Ty {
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

    /// Whether an expression reads anything typed `any`, at any depth, asked
    /// once per node and scope.
    fn reads_any(&mut self, e: &'a Expression<'a>) -> bool {
        let at = (self.file, self.scope, e.node_id());
        if let Some(b) = self.flow_any.get(&at) {
            return *b;
        }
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
        let found = find.found;
        // Kept only once the value is typed: a store a back edge reaches
        // before its right side was typed is asked again after.
        if self.ty_at_opt(e.node_id()).is_some() {
            self.flow_any.insert(at, found);
        }
        found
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
