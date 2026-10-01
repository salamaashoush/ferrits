//! What one test proves about one reference: the `narrowType` family in
//! `internal/checker/flow.go`.
//!
//! Every rule here is handed the type the reference held going into the
//! test and answers the type it holds where the test came out `assume`, or
//! `None` where the rule does not apply to this reference, in which case the
//! next rule is asked. A rule applies only where the expression it is about
//! is the reference being asked after, which `is_reference` answers the way
//! `isMatchingReference` does: by the path the two name.

use oxc_ast::ast::*;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

use crate::infer::expr::{typeof_arg, typeof_test, union_tag_of, union_tag_test};
use crate::infer::{Infer, Predicate};
use crate::ty::{Nullish, Ty};

use super::refs::RefId;

impl<'a> Infer<'a> {
    fn is_reference(&mut self, e: &'a Expression<'a>, r: RefId) -> bool {
        self.ref_id(e) == Some(r)
    }

    /// `narrowType`: what `r`, holding `t`, holds where `test` was `assume`.
    pub(in crate::infer) fn narrow_type(&mut self, r: RefId, t: Ty, test: &'a Expression<'a>, assume: bool) -> Ty {
        match self.narrow_rule(r, &t, test, assume) {
            Some(n) => n,
            None => t,
        }
    }

    fn narrow_rule(&mut self, r: RefId, t: &Ty, test: &'a Expression<'a>, assume: bool) -> Option<Ty> {
        use BinaryOperator as B;
        let test = test.without_parentheses();
        // A `const` holding a test narrows as the test does, where every name
        // the test reads is a `const` too, so nothing it proved can have been
        // reassigned since: `const again = own !== undefined; again ? own : r`.
        if let Expression::Identifier(id) = test
            && let Some(s) = self.sym_of(id)
            && let Some((home, alias)) = self.condition_aliases.get(&s).copied()
            && home == self.file
            && self.reads_only_consts(alias)
            && !self.is_reference(test, r)
        {
            return self.narrow_rule(r, t, alias, assume);
        }
        match test {
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                return self.narrow_rule(r, t, &u.argument, !assume);
            }
            Expression::LogicalExpression(l) => return self.by_logical(r, t, l, assume),
            Expression::BinaryExpression(b) => {
                if b.operator == B::Instanceof {
                    return self.is_reference(&b.left, r).then(|| self.by_instanceof(t, &b.right, assume)).flatten();
                }
                if b.operator == B::In {
                    let name = crate::infer::decl::string_literal(&b.left)?;
                    return self.is_reference(&b.right, r).then(|| self.by_in(t, &name, assume)).flatten();
                }
                return self.by_equality(r, t, b, assume);
            }
            Expression::CallExpression(c) => return self.by_call(r, t, c, assume),
            _ => {}
        }
        // `x.done`, a boolean property of a union telling its members apart.
        if let Some((obj, prop)) = union_tag_of(test)
            && self.is_reference(obj, r)
            && let Some(n) = self.by_boolean_property(t, &prop, None, assume)
        {
            return Some(n);
        }
        if self.is_reference(test, r) {
            return self.by_truthiness(t, test, assume);
        }
        // `if (a?.b)` is true only where `a` is there.
        if assume && self.is_chain_base(test, r) {
            return present(t);
        }
        None
    }

    /// `a && b` is true only where both are, so the branch that took it knows
    /// everything either side proved; `a || b` is false only where both are.
    /// The other way round only what both sides prove holds.
    fn by_logical(&mut self, r: RefId, t: &Ty, l: &'a LogicalExpression<'a>, assume: bool) -> Option<Ty> {
        let both = match l.operator {
            LogicalOperator::And => assume,
            LogicalOperator::Or => !assume,
            LogicalOperator::Coalesce => return None,
        };
        if both {
            let left = self.narrow_rule(r, t, &l.left, assume);
            let mid = left.clone().unwrap_or_else(|| t.clone());
            return match self.narrow_rule(r, &mid, &l.right, assume) {
                Some(n) => Some(n),
                None => left,
            };
        }
        let left = self.narrow_rule(r, t, &l.left, assume)?;
        let right = self.narrow_rule(r, t, &l.right, assume)?;
        Some(if left == right { left } else { self.either(l.span, &left, &right) })
    }

    fn by_equality(&mut self, r: RefId, t: &Ty, b: &'a BinaryExpression<'a>, assume: bool) -> Option<Ty> {
        use BinaryOperator as B;
        let (eq, strict) = match b.operator {
            B::StrictEquality => (true, true),
            B::Equality => (true, false),
            B::StrictInequality => (false, true),
            B::Inequality => (false, false),
            _ => return None,
        };
        // `a?.b === x` where `x` cannot be absent: the chain reached its end
        // on the branch where the two are equal, so every base in front of it
        // is there. `state?.hash === hash && state.complete` is the shape.
        if eq == assume {
            for (chain, other) in [(&b.left, &b.right), (&b.right, &b.left)] {
                if matches!(chain.without_parentheses(), Expression::ChainExpression(_))
                    && self.is_chain_base(chain.without_parentheses(), r)
                    && self.never_absent(other, !strict)
                {
                    return present(t);
                }
            }
        }
        // `typeof x === "string"` decides which member of a sum is in the
        // cell, and the other branch keeps the rest.
        if let Some((target, word)) = typeof_test(&b.left, &b.right).or_else(|| typeof_test(&b.right, &b.left)) {
            // `typeof a?.b === "number"`: a chain that stopped answers
            // `"undefined"`, so a branch where it answered anything else is
            // one where every base in front of it is there.
            if (word == "undefined") != (eq == assume)
                && matches!(target.without_parentheses(), Expression::ChainExpression(_))
                && self.is_chain_base(target.without_parentheses(), r)
            {
                return present(t);
            }
            return self.is_reference(target, r).then(|| self.by_typeof(t, &word, eq == assume)).flatten();
        }
        if strict {
            // `r.done === true`, a boolean discriminant.
            let boolean = |e: &Expression<'_>| match e.without_parentheses() {
                Expression::BooleanLiteral(b) => Some(b.value),
                _ => None,
            };
            if let Some((obj, prop, value)) = boolean(&b.right)
                .and_then(|v| union_tag_of(&b.left).map(|(o, p)| (o, p, v)))
                .or_else(|| boolean(&b.left).and_then(|v| union_tag_of(&b.right).map(|(o, p)| (o, p, v))))
                && self.is_reference(obj, r)
                && let Some(n) = self.by_boolean_property(t, &prop, Some(value), eq == assume)
            {
                return Some(n);
            }
            // `r.status === "fulfilled"`, the discriminant of a union.
            if let Some((obj, prop, lit)) = union_tag_test(&b.left, &b.right).or_else(|| union_tag_test(&b.right, &b.left))
                && self.is_reference(obj, r)
                && let Some(n) = self.by_union_tags(t, &prop, std::slice::from_ref(&lit), eq == assume)
            {
                return Some(n);
            }
            // `a === "help"`, one member of a set of string literals.
            let lit = |e: &Expression<'_>| match e {
                Expression::StringLiteral(s) => Some(s.value.to_string()),
                _ => None,
            };
            if let Some((target, want)) = lit(&b.right).map(|l| (&b.left, l)).or_else(|| lit(&b.left).map(|l| (&b.right, l)))
                && self.is_reference(target, r)
                && let Some(n) = self.by_str_lits(t, std::slice::from_ref(&want), eq == assume)
            {
                return Some(n);
            }
            // `x === k` where `k` is a unique symbol, which tells a sentinel
            // from the element beside it.
            let keep = eq == assume;
            let unique = |me: &Self, e: &Expression<'a>| {
                me.written_key(e).filter(|k| k.starts_with("@@sym:") || k.starts_with("@@unique:"))
            };
            if let Some((target, k)) = unique(self, &b.right)
                .map(|k| (&b.left, k))
                .or_else(|| unique(self, &b.left).map(|k| (&b.right, k)))
                && self.is_reference(target, r)
                && let Some(n) = self.by_shape(t, keep, |m| {
                    matches!(m, Ty::UniqueSym(n) if *n == k) || (keep && *m == Ty::Symbol)
                })
            {
                return Some(n);
            }
        }
        // `x !== null` rules out only null; `x != null` is loose and rules
        // out undefined as well, exactly as JavaScript does.
        let kind = |e: &Expression<'_>| -> Option<Nullish> {
            if matches!(e, Expression::NullLiteral(_)) {
                Some(if strict { Nullish::NULL } else { Nullish::BOTH })
            } else if matches!(e, Expression::Identifier(i) if i.name == "undefined") {
                Some(if strict { Nullish::UNDEF } else { Nullish::BOTH })
            } else {
                None
            }
        };
        let (target, remove) = match kind(&b.right) {
            Some(k) => (&b.left, k),
            None => (&b.right, kind(&b.left)?),
        };
        let target = target.without_parentheses();
        let present_branch = eq != assume;
        if self.is_reference(target, r) {
            return self.by_nullish(t, remove, present_branch, true);
        }
        // The branch on which a chain's value is not `undefined` is one on
        // which every base in front of it was there.
        if present_branch && remove.undef && self.is_chain_base(target, r) {
            return present(t);
        }
        None
    }

    /// A reference tested for truth: a boolean is the half the test took, and
    /// the branch that took it is one where the value is there.
    fn by_truthiness(&mut self, t: &Ty, test: &'a Expression<'a>, assume: bool) -> Option<Ty> {
        // Only of a binding nothing writes. The builder takes the literal at
        // its word, and a property can change under a call between the test
        // and the read: `window.close()` makes `window.closed` true inside
        // `while (!window.closed)`.
        let settled = matches!(test, Expression::Identifier(id)
            if self.sym_of(id).is_some_and(|s| !self.written(s)));
        if settled && matches!(t.inner(), Ty::Bool) {
            let part = if assume { self.truthy_part(t) } else { self.falsy_part(t) };
            if let Some(p) = part
                && p != *t
            {
                return Some(p);
            }
        }
        // `getTypeWithFacts(t, Truthy)` and `Falsy` over a union's members:
        // `false | Module` is the module where the test passed, and an
        // object is never what failed one.
        if matches!(t.inner(), Ty::Sum(_))
            && let Some(n) = self.by_truth_facts(t, assume)
        {
            return Some(if assume { self.by_nullish(&n, Nullish::BOTH, true, false).unwrap_or(n) } else { n });
        }
        // A failed truth test can still be zero, false or an empty string, so
        // only the branch that passed says the value is there.
        if !assume {
            return None;
        }
        self.by_nullish(t, Nullish::BOTH, true, false)
    }

    /// The members of a tagged union a truth test rules out: those never
    /// truthy where it passed, those never falsy where it failed. Each
    /// member is kept whole, so `boolean` stays `boolean` and not `true`.
    fn by_truth_facts(&mut self, t: &Ty, assume: bool) -> Option<Ty> {
        let members = self.a.tagged_members(t.inner())?;
        let mut gone = Vec::new();
        for m in members {
            let possible = if assume { self.truthy_part(&m).is_some() } else { self.falsy_part(&m).is_some() };
            if !possible && !matches!(m, Ty::Null | Ty::Undef) {
                gone.push(m);
            }
        }
        if gone.is_empty() {
            return None;
        }
        self.by_shape(t, false, |m| gone.contains(m))
    }

    /// `remove` ruled out of `t` on the branch where the value is there
    /// (`present`), or kept on the one where it is not. A tagged value carries
    /// `null` as one of its shapes rather than as an option around it.
    fn by_nullish(&mut self, t: &Ty, remove: Nullish, present: bool, explicit: bool) -> Option<Ty> {
        let tagged = matches!(t.inner(), Ty::Sum(_)) || *t == Ty::Unknown;
        if tagged && (present || explicit) {
            let n = self.by_shape(t, !present, |m| (*m == Ty::Null && remove.null) || (*m == Ty::Undef && remove.undef));
            if n.is_some() {
                return n;
            }
        }
        if !present {
            return None;
        }
        if !t.is_opt() || matches!(t, Ty::Null | Ty::Undef) {
            return None;
        }
        let have = t.nullish()?;
        let left = Nullish { null: have.null && !remove.null, undef: have.undef && !remove.undef };
        let n = if left.null || left.undef { t.inner().clone().opt_with(left) } else { t.inner().clone() };
        (n != *t).then_some(n)
    }

    /// Whether `r` is a base of the optional chain `e`: `a` and `a.b` in
    /// `a?.b?.c`.
    fn is_chain_base(&mut self, e: &'a Expression<'a>, r: RefId) -> bool {
        let mut cur = e;
        loop {
            let inner = match cur {
                Expression::ChainExpression(c) => match &c.expression {
                    ChainElement::StaticMemberExpression(m) => &m.object,
                    ChainElement::ComputedMemberExpression(m) => &m.object,
                    ChainElement::PrivateFieldExpression(m) => &m.object,
                    _ => return false,
                },
                Expression::StaticMemberExpression(m) => &m.object,
                Expression::ComputedMemberExpression(m) => &m.object,
                Expression::PrivateFieldExpression(m) => &m.object,
                Expression::ParenthesizedExpression(p) => &p.expression,
                _ => return false,
            };
            if self.is_reference(inner, r) {
                return true;
            }
            cur = inner;
        }
    }

    /// `x instanceof C`.
    fn by_instanceof(&mut self, t: &Ty, right: &'a Expression<'a>, assume: bool) -> Option<Ty> {
        let of = t.inner().clone();
        if let Some(named) = self.builtin_value(right) {
            // One `TsEvent` under five surfaces, so a value declared `Event`
            // may be any of them and only the true branch says anything.
            if of == Ty::Event && crate::ty::event_subtype_test(&named).is_some() {
                return assume.then_some(named);
            }
            // A described box holds its type rather than being one of the
            // tags, so the test proves it outright, and the branch that failed
            // rules out only the members that are the type named.
            let boxed = matches!(of, Ty::Unknown | Ty::Iface(_))
                || self.a.tagged_members(&of).is_some_and(|m| m.iter().any(|ty| matches!(ty, Ty::Described | Ty::Iface(_))));
            if boxed && crate::ty::boxable(&named) {
                if !assume {
                    return self.by_shape(t, false, |m| crate::ty::is_builtin_instance(m, &named));
                }
                return Some(self.one_boxed(named));
            }
            return self.by_shape(t, assume, |m| crate::ty::is_builtin_instance(m, &named));
        }
        let to = self.class_value(right)?;
        // A sum carrying the described box proves the class outright, the
        // way an `unknown` does.
        if let Some(members) = self.a.tagged_members(&of)
            && (crate::ty::shape_tagged(&of, &members) || members.iter().any(|m| matches!(m, Ty::Iface(_))))
            && of != Ty::Unknown
        {
            if !assume {
                let hits: Vec<Ty> = members
                    .iter()
                    .filter(|m| matches!(m, Ty::Class(c) if *c == to || Self::derives_from(&self.a, c, &to)))
                    .cloned()
                    .collect();
                if hits.is_empty() {
                    return None;
                }
                return self.by_shape(t, false, move |m| hits.contains(m));
            }
            return Some(Ty::Class(to));
        }
        // A sum of classes is decided by its tag, so both branches narrow.
        if matches!(of, Ty::Sum(_)) {
            let members = self.a.tagged_members(&of).unwrap_or_default();
            let hits: Vec<Ty> = members
                .iter()
                .filter(|m| matches!(m, Ty::Class(c) if *c == to || Self::derives_from(&self.a, c, &to)))
                .cloned()
                .collect();
            return self.by_shape(t, assume, move |m| hits.contains(m));
        }
        if !assume {
            return None;
        }
        // An `unknown` narrows to the class outright: what the test asked is
        // exactly what the box records.
        if matches!(of, Ty::Unknown | Ty::Shape(_) | Ty::Iface(_)) {
            return Some(Ty::Class(to));
        }
        // The runtime value a program's class extends, narrowed to the class.
        if Self::native_of(&self.a, &to).is_some_and(|n| n == of) {
            return Some(Ty::Class(to));
        }
        let Ty::Class(from) = of else { return None };
        // Only a downcast tells anything the declared type did not.
        if from == to || !Self::derives_from(&self.a, &to, &from) {
            return None;
        }
        Some(Ty::Class(to))
    }

    /// `isThing(x)`, `Array.isArray(x)` and `ArrayBuffer.isView(x)`.
    fn by_call(&mut self, r: RefId, t: &Ty, c: &'a CallExpression<'a>, assume: bool) -> Option<Ty> {
        if let Some(p) = self.call_predicate(c)
            && !p.asserts
        {
            let arg = self.predicate_argument(c, &p)?;
            if !self.is_reference(arg, r) {
                return None;
            }
            self.note_predicate_target(arg);
            return self.by_type(t, &p.ty, assume);
        }
        let Expression::StaticMemberExpression(m) = &c.callee else { return None };
        let arg = c.arguments.first().and_then(|a| a.as_expression())?;
        if !self.is_reference(arg, r) {
            return None;
        }
        let is_array = m.property.name == "isArray" && matches!(&m.object, Expression::Identifier(i) if i.name == "Array");
        if is_array {
            return self.by_shape(t, assume, |m| matches!(m, Ty::Array(_)));
        }
        let is_view = m.property.name == "isView"
            && matches!(&m.object, Expression::Identifier(i) if i.name == "ArrayBuffer" && self.sym_of(i).is_none());
        if !is_view {
            return None;
        }
        let known = self.a.tagged_members(t.inner());
        if matches!(t.inner(), Ty::Iface(_)) {
            return if assume { self.by_type(t, &t.inner().clone(), true) } else { None };
        }
        if t.inner() != &Ty::Unknown && !known.as_ref().is_some_and(|members| members.contains(&Ty::Described)) {
            // A structural witness can hold a real view or a lookalike, so
            // its brand test can take either branch.
            return self.by_shape(t, assume, |m| {
                if matches!(m, Ty::Iface(_)) { assume } else { matches!(m, Ty::TypedArray(_) | Ty::DataView) }
            });
        }
        if !assume {
            return None;
        }
        let view = self.array_buffer_view_ty(None);
        self.by_type(t, &view, true)
    }

    fn predicate_argument(&self, c: &'a CallExpression<'a>, p: &Predicate) -> Option<&'a Expression<'a>> {
        if p.on_this {
            let Expression::StaticMemberExpression(m) = &c.callee else { return None };
            return Some(&m.object);
        }
        c.arguments.get(p.param)?.as_expression()
    }

    /// An `asserts` guard, which holds from the call on.
    pub(in crate::infer) fn narrow_by_assertion(&mut self, r: RefId, t: Ty, c: &'a CallExpression<'a>) -> Ty {
        let Some(p) = self.call_predicate(c) else { return t };
        if !p.asserts {
            return t;
        }
        let Some(arg) = self.predicate_argument(c, &p) else { return t };
        if !self.is_reference(arg, r) {
            return t;
        }
        self.note_predicate_target(arg);
        let n = if p.bare { self.by_nullish(&t, Nullish::BOTH, true, true) } else { self.by_type(&t, &p.ty, true) };
        n.unwrap_or(t)
    }

    /// A `switch` arm's literals, or a `default`'s with `keep` false: the
    /// narrowing a chain of `===` on the discriminant makes.
    pub(in crate::infer) fn narrow_by_case(&mut self, r: RefId, t: Ty, disc: &'a Expression<'a>, lits: &[String], keep: bool) -> Ty {
        if lits.is_empty() {
            return t;
        }
        if let Some(target) = typeof_arg(disc) {
            // One word at a time, because that is what `typeof` decides.
            if (keep && lits.len() > 1) || !self.is_reference(target, r) {
                return t;
            }
            let mut cur = t;
            for w in lits {
                if let Some(n) = self.by_typeof(&cur, w, keep) {
                    cur = n;
                }
            }
            return cur;
        }
        if let Some((obj, prop)) = union_tag_of(disc)
            && self.is_reference(obj, r)
            && let Some(n) = self.by_union_tags(&t, &prop, lits, keep)
        {
            return n;
        }
        if self.is_reference(disc, r)
            && let Some(n) = self.by_str_lits(&t, lits, keep)
        {
            return n;
        }
        t
    }

    /// Members of a set of string literals ruled in or out.
    fn by_str_lits(&mut self, t: &Ty, want: &[String], keep: bool) -> Option<Ty> {
        let members: Vec<String> = match t.inner() {
            Ty::StrSet(ms) => ms.clone(),
            Ty::StrLit(l) => vec![l.clone()],
            _ => return None,
        };
        if !want.iter().any(|w| members.contains(w)) {
            return None;
        }
        let left: Vec<String> = members.into_iter().filter(|m| want.contains(m) == keep).collect();
        let inner = match left.len() {
            // Nothing left to be, which is what the `default` of a switch
            // naming every member reaches. Only where the type had no absent
            // case: ruling out every string leaves `undefined` rather than
            // nothing.
            0 if t.nullish().is_none() => Ty::Never,
            0 => return None,
            1 => Ty::StrLit(left.into_iter().next().expect("one member")),
            _ => Ty::StrSet(left),
        };
        Some(match (keep, t.nullish()) {
            (false, Some(n)) => Ty::Opt(Box::new(inner), n),
            _ => inner,
        })
    }

    /// The members of a tagged type a predicate keeps, or rules out where
    /// `keep` is false. A type that is not a union is its own one member on
    /// the branch the test took, and the other branch rules nothing out of
    /// it, which is `tsc`'s rule: `Array.isArray(c)` on a `Set` leaves
    /// `Array.from(c)` a call.
    fn by_shape(&mut self, t: &Ty, keep: bool, pred: impl Fn(&Ty) -> bool) -> Option<Ty> {
        let of = t.inner().clone();
        let members = match self.a.tagged_members(&of) {
            Some(m) => m,
            None if keep || t.nullish().is_some() => vec![of.clone()],
            None => return None,
        };
        let kept: Vec<Ty> = members.iter().filter(|m| pred(m) == keep).cloned().collect();
        let nullish = t.nullish().unwrap_or(Nullish { null: false, undef: of == Ty::Unknown });
        let left = Nullish {
            null: nullish.null && pred(&Ty::Null) == keep,
            undef: nullish.undef && pred(&Ty::Undef) == keep,
        };
        let n = self.tagged_of(kept, &members, &of, left);
        (n != *t).then_some(n)
    }

    /// The variants whose boolean property can take this branch. An optional
    /// boolean may survive both: absence is falsy, not a false tag.
    fn by_boolean_property(&mut self, t: &Ty, prop: &str, expected: Option<bool>, assume: bool) -> Option<Ty> {
        let Ty::Sum(_) = t.inner() else { return None };
        let members = self.a.tagged_members(t.inner())?;
        let mut kept = Vec::new();
        for member in &members {
            let field = self.a.declared_field(member, prop)?.ty.clone();
            let possible = if !matches!(field.inner(), Ty::Bool | Ty::BoolLit(_) | Ty::Null | Ty::Undef) {
                true
            } else if let Some(expected) = expected {
                let present = field.inner();
                let truthy = self.truthy_part(present).is_some();
                let falsy = !matches!(present, Ty::Null | Ty::Undef) && self.falsy_part(present).is_some();
                let absent = field.nullish().is_some();
                if assume {
                    if expected { truthy } else { falsy }
                } else {
                    absent || if expected { falsy } else { truthy }
                }
            } else if assume {
                self.truthy_part(&field).is_some()
            } else {
                self.falsy_part(&field).is_some()
            };
            if possible {
                kept.push(member.clone());
            }
        }
        let left = if assume { Nullish { null: false, undef: false } } else { t.nullish().unwrap_or(Nullish { null: false, undef: false }) };
        let n = self.tagged_of(kept, &members, t.inner(), left);
        (n != *t).then_some(n)
    }

    /// The members of a discriminated union a set of tag literals leaves.
    fn by_union_tags(&mut self, t: &Ty, prop: &str, lits: &[String], keep: bool) -> Option<Ty> {
        let Ty::Union(u) = t.inner() else { return None };
        let info = self.a.unions.get(*u as usize)?.clone();
        if prop != info.tag {
            return None;
        }
        let left: Vec<(String, crate::mir::FieldOwner)> =
            info.members.iter().filter(|(l, _)| lits.contains(l) == keep).cloned().collect();
        self.union_of(&info.tag, left)
    }

    /// `"a" in x`: the members that carry the property, or the rest.
    fn by_in(&mut self, t: &Ty, name: &str, keep: bool) -> Option<Ty> {
        if matches!(t.inner(), Ty::Sum(_)) {
            let members = self.a.tagged_members(t.inner())?;
            let with: Vec<Ty> = members.iter().filter(|m| self.a.property_branch_possible(m, name, keep)).cloned().collect();
            return self.by_shape(t, true, move |m| with.contains(m));
        }
        // A class without the field holds one of the classes below it that
        // declares it where the test passes, which is a type only where one
        // class does.
        if let Ty::Class(c) = t.inner()
            && self.a.classes.get(c).is_some_and(|ci| ci.field(name).is_none())
        {
            if !keep {
                return None;
            }
            let roots = Infer::field_roots(&self.a, c, name, false);
            let [root] = roots.as_slice() else { return None };
            return Some(if t.is_opt() { Ty::Class(root.clone()).opt() } else { Ty::Class(root.clone()) });
        }
        let Ty::Union(u) = t.inner() else { return None };
        let info = self.a.unions.get(*u as usize)?.clone();
        let left: Vec<(String, crate::mir::FieldOwner)> = info
            .members
            .iter()
            .filter(|(_, o)| {
                let ty = match o {
                    crate::mir::FieldOwner::Shape(id) => Ty::Shape(*id),
                    crate::mir::FieldOwner::Class(name) => Ty::Class(name.clone()),
                    _ => unreachable!("union member is an object layout"),
                };
                self.a.property_branch_possible(&ty, name, keep)
            })
            .cloned()
            .collect();
        self.union_of(&info.tag, left)
    }

    /// A reference narrowed to a named type, which a guard and an assertion
    /// both come down to. A described box proves its type outright and its
    /// other branch proves nothing; a tagged value keeps the members the type
    /// admits; anything else is the named type on the branch the guard
    /// proved.
    fn by_type(&mut self, t: &Ty, want: &Ty, keep: bool) -> Option<Ty> {
        let of = t.inner().clone();
        let members = self.a.tagged_members(&of);
        let boxed = of == Ty::Unknown || members.as_ref().is_some_and(|m| m.contains(&Ty::Described));
        if boxed && crate::ty::boxable(want.inner()) {
            return keep.then(|| want.clone());
        }
        if members.is_some() || t.nullish().is_some() {
            let mut wants: Vec<Ty> = match self.a.tagged_members(want.inner()) {
                Some(ms) => ms,
                None => vec![want.inner().clone()],
            };
            if let Some(n) = want.nullish() {
                if n.null {
                    wants.push(Ty::Null);
                }
                if n.undef {
                    wants.push(Ty::Undef);
                }
            }
            return self.by_shape(t, keep, |m| wants.iter().any(|w| m.assignable_to(w)));
        }
        if !keep || t.inner() == want.inner() {
            return None;
        }
        Some(want.clone())
    }

    /// `typeof x` answered `word`, or answered something else where `keep`
    /// is false.
    fn by_typeof(&mut self, t: &Ty, word: &str, keep: bool) -> Option<Ty> {
        let of = t.inner().clone();
        let members = match self.a.tagged_members(&of) {
            Some(m) => m,
            // A plain option is one member and its absence. A type with no
            // nullish part has nothing this can say that the declaration did
            // not.
            None if t.nullish().is_some() => vec![of.clone()],
            None => return None,
        };
        let nullish = t.nullish().unwrap_or(Nullish { null: false, undef: false });
        // An `unknown` is `undefined` when its pointer is null.
        let nullish = if of == Ty::Unknown { Nullish { null: nullish.null, undef: true } } else { nullish };
        // `typeof null` is `"object"` and `typeof undefined` its own word.
        let left = Nullish {
            null: nullish.null && (("object" == word) == keep),
            undef: nullish.undef && (("undefined" == word) == keep),
        };
        let kept: Vec<Ty> = members.iter().filter(|m| (crate::ty::type_of_name(m) == word) == keep).cloned().collect();
        // A described box is one member however many types it holds, so the
        // branch that keeps a word only the boxed types answer narrows to
        // those types.
        if keep && kept.is_empty() && members.contains(&Ty::Described) {
            let hit: Vec<Ty> = self.a.described.iter().filter(|d| crate::ty::type_of_name(d) == word).cloned().collect();
            if !hit.is_empty() {
                let n = match hit.len() {
                    1 => hit.into_iter().next().unwrap_or(Ty::Error),
                    _ => Ty::Sum(self.intern_sum(hit)),
                };
                return (n != *t).then_some(n);
            }
        }
        let n = self.tagged_of(kept, &members, &of, left);
        (n != *t).then_some(n)
    }
}

/// What the base of an optional chain is where the chain reached its end:
/// there, `?.` stopping at `null` as well as at `undefined`.
pub(in crate::infer) fn present(t: &Ty) -> Option<Ty> {
    t.nullish()?;
    if matches!(t, Ty::Null | Ty::Undef) {
        return Some(Ty::Never);
    }
    Some(t.inner().clone())
}
