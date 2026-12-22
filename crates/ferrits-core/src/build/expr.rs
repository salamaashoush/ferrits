//! Expressions: operators, conversions between representations, and the
//! ownership rules that decide when a value is copied and when it is borrowed.

use std::sync::Arc;
use crate::build::stmt::SyncIterator;
use super::*;

impl<'a> Builder<'a> {
    /// `x as T`, and where `bail` is given, a `?.` after it: an absent
    /// value leaves the chain before the assertion is asked of it, as
    /// node's would read nothing off it.
    pub(in crate::build) fn assertion(
        &mut self, e: &'a Expression<'a>, t: &'a TSAsExpression<'a>, bail: Option<BlockId>,
    ) -> R<(RValue, Ty, Repr)> {
        let want = self.node_ty_opt(e.node_id());
        if let Some(want) = &want
            && let Some(read) = self.json_parse_as(&t.expression, want, Repr::F64)?
        {
            return Ok(read);
        }
        if let (Some(want), Expression::CallExpression(call)) = (&want, &t.expression)
            && !matches!(want, Ty::Void | Ty::Never | Ty::Any)
            && let Some(result) = self.direct_dynamic_call(call, want)?
        {
            return Ok(result);
        }
        if let (Some(want), Expression::CallExpression(call)) = (&want, &t.expression)
            && let Some(result) = self.dynamic_map_narrow(call, want)?
        {
            return Ok(result);
        }
        // `x as unknown as T` over an object or a function is that value
        // read at `T`, and `null as unknown as T` is a null of it: the
        // first assertion changed nothing about the value, so the
        // conversion starts from what `x` is rather than from a box it
        // was never put in.
        let object = |t: &Ty| matches!(t.inner(), Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_));
        let source = match t.expression.without_parentheses() {
            Expression::TSAsExpression(inner)
                if matches!(self.node_ty(t.expression.node_id()).inner(), Ty::Unknown | Ty::Any)
                    && want.as_ref().is_some_and(|w| !matches!(w.inner(), Ty::Unknown | Ty::Any))
                    && {
                        let from = self.node_ty(inner.expression.node_id());
                        let to = want.as_ref().map(|w| w.inner().clone()).unwrap_or(Ty::Void);
                        (object(&from) && object(&to))
                            || (matches!(from.inner(), Ty::Null | Ty::Undef) && to.is_ptr())
                            || (from.is_opt() && from.inner().is_ptr() && *from.inner() == to)
                    } =>
            {
                &inner.expression
            }
            _ => &t.expression,
        };
        let (rv, got, r) = self.expr(source)?;
        let (rv, got, r) = match bail {
            Some(bail) if want.as_ref().is_some_and(|w| !w.is_opt()) && (got.is_opt() || matches!(got.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_))) => {
                let held = self.materialise(rv, got.clone(), r);
                let nullish = self.is_nullish(held.clone(), &got);
                let present = self.fresh();
                self.terminate(Term::If { cond: nullish, then: bail, else_: present });
                self.start(present);
                let narrowed = if got.is_opt() { got.inner().clone() } else { got };
                (RValue::Use(held), narrowed, r)
            }
            _ => (rv, got, r),
        };
        if got == Ty::Never {
            return Ok((rv, Ty::Never, r));
        }
        if self.a.deferred_casts.contains(&e.node_id())
            && let Some(w) = &want
            && matches!(self.asserted(&got, w), Some(crate::relation::Asserted::Instance(_)))
        {
            return Ok((rv, w.clone(), r));
        }
        let reading = want.as_ref().and_then(|w| self.asserted(&got, w));
        let narrows_nullish = want.as_ref().is_some_and(|w| {
            matches!(
                (&got, w),
                (Ty::Opt(_, has), Ty::Opt(_, keeps))
                    if (has.null && !keeps.null) || (has.undef && !keeps.undef)
            )
        });
        if let Some(w) = &want
            && narrows_nullish
        {
            let plan = match &reading {
                Some(r @ crate::relation::Asserted::Optional(_)) => Some(r.clone()),
                Some(
                    r @ (crate::relation::Asserted::Widened
                    | crate::relation::Asserted::Renamed
                    | crate::relation::Asserted::Tagged),
                ) => Some(crate::relation::Asserted::Optional(Box::new(r.clone()))),
                _ => self
                    .asserted(got.inner(), w.inner())
                    .map(|r| crate::relation::Asserted::Optional(Box::new(r))),
            };
            if let Some(plan) = plan {
                let wr = self.node_repr(e.node_id());
                let held = self.materialise(rv, got.clone(), r);
                let read = self.read_asserted(&plan, held, &got, r, w, wr)?;
                return Ok((RValue::Use(read), w.clone(), wr));
            }
        }
        if let (Some(reading), Some(w)) = (reading.as_ref().filter(|r| r.composite()), &want) {
            let wr = self.node_repr(e.node_id());
            let held = self.materialise(rv, got.clone(), r);
            let read = self.read_asserted(reading, held, &got, r, w, wr)?;
            return Ok((RValue::Use(read), w.clone(), wr));
        }
        match want {
            // A sum every member of which is walked, asserted to be
            // an `AsyncIterable`: a widening, which `convert` makes
            // member by member, and not the test that one member is
            // in there.
            Some(w)
                if matches!(got, Ty::Sum(_))
                    && matches!(w, Ty::AsyncGen(_))
                    && self.asserted(&got, &w) == Some(crate::relation::Asserted::Widened) =>
            {
                let wr = self.node_repr(e.node_id());
                Ok(self.convert(rv, got, r, &w, wr))
            }
            Some(w)
                if matches!(got.inner(), Ty::Sum(_) | Ty::Unknown)
                    && !matches!(w.inner(), Ty::Sum(_) | Ty::Unknown | Ty::Any) =>
            {
                self.checked_narrow(rv, got, r, &w)
            }
            // `x as T` over a `T | undefined` is `x!` written the other
            // way round, and the value is looked at where `!` looks.
            Some(w) if got.is_opt()
                && !w.is_opt()
                && !matches!(got.inner(), Ty::Sum(_) | Ty::Unknown)
                && (*got.inner() == w || got.inner().assignable_to(&w))
                && crate::infer::Infer::downcast_base(self.a, &got, &w).is_none() =>
            {
                let node = e.node_id();
                let wr = self.node_repr(node);
                let r = if got.inner().is_ptr() { r } else { Repr::F64 };
                let read = self.read_after(node);
                if !got.inner().is_ptr() && read.is_none() {
                    return Ok(self.convert(rv, got, r, &w, wr));
                }
                let o = self.materialise(rv, got.clone(), r);
                self.assert_present_reading(o.clone(), &got, read)?;
                let from = if got.inner().is_ptr() || got.inner().is_num() { got.inner().clone() } else { got.clone() };
                Ok(self.convert(RValue::Use(o), from, r, &w, wr))
            }
            Some(w) if matches!(w.inner(), Ty::Iface(_)) => {
                let wr = self.node_repr(e.node_id());
                Ok(self.convert(rv, got, r, &w, wr))
            }
            // `u as string[]` after `Array.isArray(u)`: the slots are
            // `unknown`s, so each is narrowed into a new array rather
            // than the old one being read at a type its slots are not.
            Some(w) if !got.is_opt() && !w.is_opt() && crate::ty::reads_unknown_slots(&got, &w) => {
                let source = self.materialise(rv, got, r);
                let built = match &w {
                    Ty::Array(elem) => self.array_typed(&source, elem)?,
                    Ty::Dict(elem) => self.record_typed(&source, elem)?,
                    _ => unreachable!("`reads_unknown_slots` admits these two"),
                };
                Ok((RValue::Use(built), w, Repr::F64))
            }
            // `u as object`: the tag has to be one of the sum's, or
            // the value is not what the assertion named and stops.
            Some(w) if *got.inner() == Ty::Unknown
                && matches!(w.inner(), Ty::Sum(_))
                && self.a.tagged_members(w.inner()).is_some_and(|ms| {
                    let within = self.a.tagged_members(&Ty::Unknown).unwrap_or_default();
                    ms.iter().all(|m| within.contains(m))
                }) =>
            {
                let v = self.materialise(rv, got.clone(), r);
                let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
                let mut ok = Operand::Const(Const::Bool(false));
                for m in self.a.tagged_members(w.inner()).unwrap_or_default() {
                    let Some((_, t)) = self.a.slot_of(&Ty::Unknown, &m) else { continue };
                    let one = self.into_temp(RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(t)))), Ty::Bool, Repr::Int);
                    ok = self.into_temp(RValue::Binary(BinOp::BitOr, ok, one), Ty::Bool, Repr::Int);
                }
                let (good, bad) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: ok, then: good, else_: bad });
                self.start(bad);
                let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                self.start(good);
                let wr = self.node_repr(e.node_id());
                Ok(self.convert(RValue::Use(v), got, r, &w, wr))
            }
            // A record of `unknown`s read at a layout, which is the
            // record as an `unknown` read at it: `"k" in u` narrowed
            // the `unknown` to the record it holds. One that may be
            // absent, read at a layout that may be, is the same read with
            // the absence passed through.
            Some(w) if matches!(got.inner(), Ty::Dict(v) if **v == Ty::Unknown)
                && (!got.is_opt() || w.is_opt())
                && !matches!(w.inner(), Ty::Dict(_))
                && self.a.reads_from_unknown(&w) =>
            {
                let (urv, ut, ur) = self.convert(rv, got, r, &Ty::Unknown, Repr::F64);
                self.checked_narrow(urv, ut, ur, &w)
            }
            // `T | undefined as T`, which is `x!` written the other
            // way round. A payload that is not a pointer is in a box,
            // so this is the read back out of it rather than a
            // forward: `TSNonNullExpression` is the same two lines.
            Some(w) if got.is_opt() && (*got.inner() == w || (!w.is_opt() && matches!((got.inner(), &w), (Ty::Fn(_), Ty::Fn(_))))) => {
                let wr = self.node_repr(e.node_id());
                Ok(self.convert(rv, got, r, &w, wr))
            }
            // Anything else the assertion names is what the value is
            // converted to: `d as unknown` boxes a class the way an
            // assignment to an `unknown` does, and `d as { x?: number }`
            // is the layout an assignment would build. Handing the value
            // on as it was left the node's type and the value's
            // disagreeing, and whatever read it next read the class's
            // memory as the layout's.
            Some(Ty::Any)
                if got != Ty::Unknown
                    && got != Ty::Never
                    && !matches!(got.inner(), Ty::Module(_)) =>
            {
                Ok(self.convert(rv, got, r, &Ty::Unknown, Repr::F64))
            }
            Some(w) if w != got && !matches!(w, Ty::Any | Ty::Void | Ty::Never) && got != Ty::Never => {
                let wr = self.node_repr(e.node_id());
                Ok(self.convert(rv, got, r, &w, wr))
            }
            _ => Ok((rv, got, r)),
        }
    }
    /// Lower an expression, returning its rvalue and the type it produced.
    pub(in crate::build) fn expr(&mut self, e: &'a Expression<'a>) -> R<(RValue, Ty, Repr)> {
        let (rv, ty, repr) = self.expr_inner(e)?;
        if let Some((span, why)) = self.refused.take() {
            return err(self.file, span, why);
        }
        if let Expression::Identifier(id) = e
            && let Some(sym) = self.sym_of_ref(id)
            && let Some(base) = self.a.deferred_bindings.get(&sym).cloned()
            && let Ty::Class(class) = ty.inner().clone()
        {
            return self.deferred_cast_read(e.node_id(), rv, ty, repr, &base, &class);
        }
        if ty.is_opt() && self.a.implied_present.contains(&e.node_id()) {
            let want = ty.inner().clone();
            return self.asserted_present(e.node_id(), want, rv, ty, repr);
        }
        if let Some(want) = self.a.implied_narrow.get(&(self.scope, e.node_id())).cloned()
            && ty != want
            && let Some(plan) = self.asserted(&ty, &want)
        {
            let held = self.materialise(rv, ty.clone(), repr);
            let read = self.read_asserted(&plan, held, &ty, repr, &want, Repr::F64)?;
            return Ok((RValue::Use(read), want, Repr::F64));
        }
        Ok((rv, if ty == Ty::Any { Ty::Unknown } else { ty }, repr))
    }

    fn expr_inner(&mut self, e: &'a Expression<'a>) -> R<(RValue, Ty, Repr)> {
        self.span = e.span();
        if let Some(class) = self.class_value(e) {
            return self.constructor_value(&class, e.span());
        }
        match e {
            Expression::ClassExpression(class) => {
                let Some(key) = self.a.local_class_nodes.get(&(self.scope, class.node_id())).cloned() else {
                    return err(self.file, class.span, "this class expression has no layout");
                };
                let made = self.constructor_value(&key, class.span)?;
                self.class_expression(class, &key, made)
            }
            Expression::BigIntLiteral(n) => {
                let text = n.raw.as_ref().map_or("0", |r| r.as_str());
                let digits = text.strip_suffix('n').unwrap_or(text);
                let clean = digits.replace('_', "");
                let (radix, value) = match clean.get(..2) {
                    Some("0x" | "0X") => (16, &clean[2..]),
                    Some("0o" | "0O") => (8, &clean[2..]),
                    Some("0b" | "0B") => (2, &clean[2..]),
                    _ => (10, clean.as_str()),
                };
                // Only immediate values bypass the persistent slot: boxing a larger
                // literal here would allocate on every evaluation instead of once.
                let inline_max = (1u64 << (self.a.target.ptr_bytes * 8 - 2)) - 1;
                if let Ok(value) = u64::from_str_radix(value, radix)
                    && value <= inline_max
                {
                    let rv = self.rt_call(
                        "ts_bigint_from_i64",
                        vec![Operand::Const(Const::Int(value as i64))],
                        Ty::BigInt,
                        Repr::F64,
                    );
                    return Ok((rv, Ty::BigInt, Repr::F64));
                }
                let i = self.intern(digits);
                // Through a slot the emitter declares per literal, so the
                // digits are parsed once for the program rather than once per
                // evaluation. Two literals spelled the same share the slot,
                // interning having already made them one string.
                let rv = self.rt_call(
                    "ts_bigint_literal",
                    vec![Operand::Const(Const::BigIntSlot(i)), Operand::Const(Const::Str(i))],
                    Ty::BigInt,
                    Repr::F64,
                );
                Ok((rv, Ty::BigInt, Repr::F64))
            }
            Expression::NumericLiteral(n) => {
                let ty = Ty::Num;
                let repr = self.node_repr(node_id_of(e));
                let c = match repr {
                    Repr::Int => Const::Int(n.value as i64),
                    Repr::F64 => Const::F64(n.value.to_bits()),
                };
                Ok((RValue::Use(Operand::Const(c)), ty, repr))
            }
            // A pattern is not a value: what a use of it compiles to is the
            // matcher emitted for it, which the call site reaches by the index
            // rather than through anything the expression produced. So this is
            // a placeholder, and a local holding one is never read.
            Expression::RegExpLiteral(_) => {
                // A pattern written down where a value is wanted. The checker
                // answered `RegExp` for this node, which is the object over
                // the matcher the emitter wrote; everywhere else a pattern is
                // the matcher itself and there is nothing to store.
                if self.node_ty(e.node_id()).inner() == &Ty::RegExp
                    && let Some(i) = self.regex_at(e)
                {
                    return Ok(self.compiled_regexp(i));
                }
                // The pattern written back out, interned. Nothing that matches
                // reads it, the matcher being code; what does is the printer,
                // which has the operand and not the expression it came from.
                // An interned literal is persistent and `Ty::Regex` is not
                // counted, so carrying one costs nothing a placeholder did not.
                let text = self
                    .regex_at(e)
                    .map(|i| {
                        let re = &self.a.regexes[i as usize];
                        format!("/{}/{}", re.source, re.flags.text())
                    })
                    .unwrap_or_default();
                let i = self.intern(&text);
                Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Regex, Repr::F64))
            }
            Expression::BooleanLiteral(b) => {
                Ok((RValue::Use(Operand::Const(Const::Bool(b.value))), Ty::Bool, Repr::Int))
            }
            Expression::StringLiteral(s) => {
                let i = self.intern(s.value.as_str());
                // An unpaired surrogate has no UTF-8, so the parser spells one
                // and the runtime reads the spelling back into the code unit.
                if s.lone_surrogates {
                    let text = self.rt_call("ts_str_lone", vec![Operand::Const(Const::Str(i))], Ty::Str, Repr::F64);
                    return Ok((text, Ty::Str, Repr::F64));
                }
                Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::Int))
            }
            Expression::NullLiteral(_) => {
                Ok((RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::Int))
            }
            Expression::ParenthesizedExpression(p) => self.expr(&p.expression),
            // `as`, `as const` and `satisfies` are all checks: what they lower
            // to is what they were applied to.
            // `x as T` on a tagged value is the programmer naming which
            // member is in there. The tag is what says whether they were
            // right, so it is tested and a value that is something else stops
            // the program by name: an assertion that read the member without
            // asking would be a wrong load.
            Expression::TSAsExpression(t) if self.a.ctor_inits.contains(&t.node_id()) => {
                self.expr(crate::infer::cast_inner(&t.expression))
            }
            // What a field that holds it is stored, from under assertions
            // through `unknown` that say nothing the value is.
            Expression::TSAsExpression(t)
                if self.a.cast_stores.contains(&t.node_id())
                    && let Some(source) = crate::infer::cast_to_any(&t.expression) =>
            {
                self.expr(source)
            }
            Expression::TSAsExpression(t) => self.assertion(e, t, None),
            Expression::TSSatisfiesExpression(t) => self.expr(&t.expression),
            Expression::TSInstantiationExpression(inst) => {
                if let Some(key) = self.a.fn_value.get(&(self.scope, inst.node_id())).cloned()
                    && let Some(sig) = self.a.fns.get(&key).cloned()
                {
                    Ok(self.fn_as_value(&key, &sig))
                } else {
                    self.expr(&inst.expression)
                }
            }
            // `x!` strips the nullish part, which for a payload that is not a
            // pointer means reading the value back out of its box. Forwarding
            // the inner expression unchanged left the box in hand and used it
            // as the number.
            Expression::TSNonNullExpression(t) => {
                let (rv, ty, repr) = self.expr(&t.expression)?;
                self.asserted_present(e.node_id(), self.node_ty(e.node_id()), rv, ty, repr)
            }
            Expression::Identifier(id)
                if matches!(id.name.as_str(), "NaN" | "Infinity")
                    && self
                        .sem()
                        .scoping()
                        .get_reference(id.reference_id())
                        .symbol_id()
                        .is_none() =>
            {
                let v = if id.name == "NaN" { f64::NAN } else { f64::INFINITY };
                Ok((
                    RValue::Use(Operand::Const(Const::F64(v.to_bits()))),
                    Ty::Num,
                    Repr::F64,
                ))
            }
            Expression::Identifier(id)
                if id.name == "undefined"
                    && self
                        .sem()
                        .scoping()
                        .get_reference(id.reference_id())
                        .symbol_id()
                        .is_none() =>
            {
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64))
            }
            Expression::Identifier(id) => self.ident(id),
            Expression::BinaryExpression(b) => self.binary(b),
            Expression::PrivateInExpression(p) => self.private_in(p),
            Expression::LogicalExpression(l) => self.logical(l),
            Expression::PrivateFieldExpression(p) => {
                let name = format!("#{}", p.field.name);
                if let Some(of) = self.private_statics_of(&p.object, &name, p.span)? {
                    return match self.static_get(&of, &name, None, p.span)? {
                        Some(read) => Ok(read),
                        None => err(self.file, p.span, format!("`{}` has no static `{name}`", of.class())),
                    };
                }
                let (orv, ot, or_) = self.expr(&p.object)?;
                let o = self.materialise(orv, ot.clone(), or_);
                self.member_on((o, ot, or_), &name, p.node_id(), p.span)
            }
            // A tagged template is a call whose first argument is a constant:
            // the cooked strings are known here, so nothing builds them at run
            // time.
            Expression::TaggedTemplateExpression(t) => self.tagged(t),
            // A comma expression evaluates each operand and is the last one.
            // The rest land in temporaries nothing reads, which is where the
            // release pass lets them go.
            Expression::SequenceExpression(sq) => {
                let Some((last, rest)) = sq.expressions.split_last() else {
                    return err(self.file, sq.span, "an empty comma expression has no value");
                };
                for e in rest {
                    let (rv, t, r) = self.expr(e)?;
                    let _ = self.materialise(rv, t, r);
                }
                self.expr(last)
            }
            Expression::UnaryExpression(u) => self.unary(u),
            Expression::AssignmentExpression(a) => {
                // The definition site of an extension, wherever it is written:
                // a shipped polyfill guards its own writes, so this is as
                // likely to be the live side of an `||` as a statement of its
                // own. It emits nothing either way; the body is a function
                // `build_extensions` writes and there is no prototype object
                // here to store into.
                if let AssignmentTarget::StaticMemberExpression(m) = &a.left
                    && self.is_ext_write(m)
                {
                    return Ok((
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Void,
                        Repr::Int,
                    ));
                }
                if self.a.ignored_proto_writes.contains(&a.node_id()) {
                    let ty = self.node_ty(a.node_id());
                    let zero = zero_of(&ty, Repr::F64);
                    return Ok((RValue::Use(zero), ty, Repr::F64));
                }
                self.assign(a)
            }
            Expression::ConditionalExpression(c) => self.conditional(c),
            Expression::UpdateExpression(u) => self.update(u),
            Expression::CallExpression(c) if self.a.mixin_calls.contains(&c.node_id()) => {
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            }
            Expression::CallExpression(c) => self.call(c),
            Expression::StaticMemberExpression(m) => self.static_member(m),
            Expression::ComputedMemberExpression(m) => self.computed_member(m),
            Expression::ArrayExpression(a) => self.array_lit(a),
            Expression::TemplateLiteral(t) => self.template(t),
            Expression::NewExpression(n) => {
                if let Expression::Identifier(id) = n.callee.without_parentheses()
                    && id.name == "Proxy"
                    && self.sym_of_ref(id).is_none()
                {
                    return self.new_proxy(n);
                }
                self.new_expr(n)
            }
            Expression::ObjectExpression(o) => self.object_lit(o),
            Expression::ChainExpression(c) => self.chain(c),
            Expression::YieldExpression(y) => {
                // A `yield` always suspends, so it is a terminator like an
                // `await` and `coro.rs` splits the body here. What comes back
                // in is what `next(v)` sent, read only where something reads
                // it: what nobody took is released when the step ends.
                let used = !std::mem::take(&mut self.discard);
                let ty = self.node_ty(y.node_id());
                let wanted = (used && !matches!(ty, Ty::Void | Ty::Undef)).then(|| (ty.clone(), Repr::F64));
                if y.delegate {
                    let Some(inner) = &y.argument else {
                        return err(self.file, y.span, "`yield*` needs something to delegate to");
                    };
                    if self.node_ty_opt(inner.node_id()).is_some_and(|t| matches!(t.inner(), Ty::Union(_) | Ty::Sum(_))) {
                        let (rv, ity, ir) = self.expr(inner)?;
                        let subject = self.materialise(rv, ity.clone(), ir);
                        let (res_ty, res_repr) = wanted.clone().unwrap_or((Ty::Void, Repr::Int));
                        let (rv, _, _) = self.dispatch_members(
                            subject,
                            ity.inner(),
                            res_ty,
                            res_repr,
                            y.span,
                            |b, held, member| b.delegate_union_member(held, member, y.span, wanted.clone()),
                        )?;
                        return Ok(match wanted {
                            Some(_) => (rv, ty, Repr::F64),
                            None => (RValue::Use(Operand::Const(Const::Undef)), ty, Repr::F64),
                        });
                    }
                    return Ok(match self.yield_delegate(inner, y.span, wanted)? {
                        Some(value) => (RValue::Use(value), ty, Repr::F64),
                        None => (RValue::Use(Operand::Const(Const::Undef)), ty, Repr::F64),
                    });
                }
                // A generator carries its value as raw bits and reads them
                // back as a double, so an integer widens before it is packed.
                // Without that, `yield i * 10` handed over its own bit
                // pattern and 10 came out as 5e-323.
                let value = match &y.argument {
                    Some(e) => {
                        let (rv, t, r) = self.expr(e)?;
                        let o = self.owned(rv, t.clone(), r);
                        // An async generator waits on its value before handing
                        // it over, which is what `AsyncGeneratorYield` does and
                        // where the turn a consumer spends per step comes from.
                        let (o, t, r) = if self.body.is_async {
                            let (arv, at, ar) = self.await_settled(o, t, r)?;
                            let ao = self.materialise(arv, at.clone(), ar);
                            (ao, at, ar)
                        } else {
                            (o, t, r)
                        };
                        // To what the generator declares it hands over, the
                        // way a `return` goes to `body.ret`. Without it a
                        // `yield "a"` in a `Generator<string | Uint8Array>`
                        // handed the pointer over untagged, and the low three
                        // bits a sum keeps its member in read back as the
                        // wrong one.
                        let (o, t, r) = match self.body.yields.clone() {
                            Some(w) => {
                                let (rv, t, r) =
                                    self.convert(RValue::Use(o), t, r, &w, Repr::F64);
                                let o = self.materialise(rv, t.clone(), r);
                                (o, t, r)
                            }
                            None => (o, t, r),
                        };
                        self.coerce(o, t, r, Repr::F64)
                    }
                    None => Operand::Const(Const::Undef),
                };
                self.suspend_yield(value)?;
                match wanted {
                    Some((t, r)) if !self.body.is_async => {
                        let sent = self.take_sent(&t, r)?;
                        Ok((RValue::Use(sent), t, r))
                    }
                    _ => Ok((RValue::Use(Operand::Const(Const::Undef)), ty, Repr::F64)),
                }
            }
            Expression::AwaitExpression(aw) => {
                // The body has a real stack, so awaiting is a call that parks
                // it and resumes where it left off. The promise carries its
                // value as raw bits.
                let node = aw.node_id();
                let ty = self.node_ty(node);
                let repr = self.node_repr(node);
                let (rv, pt, pr) = self.expr(&aw.argument)?;
                let p = self.materialise(rv, pt.clone(), pr);
                self.await_operand(p, pt, pr, ty, repr, aw.span)
            }

            Expression::ArrowFunctionExpression(f) => {
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => LamBody::Block(b),
                    other => LamBody::Expr(
                        other.as_expression().expect("an arrow body is a body or an expression"),
                    ),
                };
                self.lambda(f.node_id(), &f.params, body, f.span)
            }
            Expression::FunctionExpression(f) => match &f.body {
                Some(fb) => self.lambda(f.node_id(), &f.params, LamBody::Block(fb), f.span),
                None => err(self.file, f.span, "a function expression needs a body"),
            },
            Expression::ImportMeta(_) => self.import_meta(e.span(), e.node_id()),
            Expression::ImportExpression(i) => {
                let ty = self.node_ty(e.node_id());
                let Ty::Promise(held) = &ty else {
                    return err(self.file, i.span, "this `import()` was not typed as a module");
                };
                let Ty::Module(dep) = **held else {
                    return err(self.file, i.span, "this `import()` was not typed as a module");
                };
                let (rv, t, r) = self.module_word(dep);
                let o = self.materialise(rv, t.clone(), r);
                Ok((self.resolved_promise(o, t, r, ty.clone(), Repr::F64), ty, Repr::F64))
            }
            Expression::ThisExpression(t) if self.detached => self.detached_this(t),
            Expression::ThisExpression(t) => match self.this_local {
                Some(l) => {
                    let ty = self.body.ty_of(l).clone();
                    let repr = self.body.repr_of(l);
                    Ok((RValue::Use(Operand::Copy(Place::Local(l))), ty, repr))
                }
                None => err(self.file, t.span, "`this` outside a method"),
            },
            other => err(self.file, 
                other.span(),
                format!("{} is not supported yet in the MIR builder", expr_kind(other)),
            ),
        }
    }

    /// Lower an expression and convert it to the wanted type and machine
    /// representation.
    pub(in crate::build) fn expr_as(&mut self, e: &'a Expression<'a>, want: &Ty, wr: Repr) -> R<(RValue, Ty, Repr)> {
        if self.detached
            && let Expression::ThisExpression(t) = e.without_parentheses()
            && self.read_after(t.node_id()).is_none()
            && (matches!(want, Ty::Unknown | Ty::Any | Ty::Undef | Ty::Void)
                || want.nullish().is_some_and(|n| n.undef)
                || matches!(want, Ty::Sum(u) if self.a.sums[*u as usize].members.contains(&Ty::Undef)))
        {
            return Ok(self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, want, wr));
        }
        if self.a.array_views.contains(&e.node_id())
            && let Ty::Array(to) = want.inner()
        {
            let (rv, got, r) = self.expr(e)?;
            if let Ty::Array(from) = got.inner().clone() {
                let source = self.materialise(rv, got.clone(), r);
                let Some(base) = source.local() else {
                    return err(self.file, e.span(), "this array is not supported yet in the MIR builder");
                };
                let (fr, tr) = (self.elem_r(&from), self.elem_r(to));
                let out = self.into_temp(
                    RValue::Array { elem: (**to).clone(), elem_repr: tr, items: Vec::new(), on_stack: false },
                    want.inner().clone(),
                    Repr::F64,
                );
                self.each_index(&source, |b, index| {
                    let held = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), (*from).clone(), fr);
                    let (rv, t, r) = b.convert(RValue::Use(held), (*from).clone(), fr, to, tr);
                    let item = b.materialise(rv, t, r);
                    b.push_array(&out, item, to, tr);
                    Ok(())
                })?;
                return Ok(self.convert(RValue::Use(out), want.inner().clone(), Repr::F64, want, wr));
            }
            return Ok(self.convert(rv, got, r, want, wr));
        }
        if let Some(read) = self.json_parse_as(e, want, wr)? {
            return Ok(read);
        }
        if matches!(want, Ty::Unknown | Ty::Any)
            && let Some((rv, ty, repr)) = self.asserted_member_whole(e)?
        {
            return Ok(self.convert(rv, ty, repr, want, wr));
        }
        // A replacer's answer, which is what this expression is where the flag
        // is up. The flag reaches the arms of a `?:` and what a literal holds,
        // which are answers too, and nothing else inside it: a cast or a call
        // within the answer converts as it always has.
        let answering = std::mem::replace(&mut self.json_answering, false) && matches!(want, Ty::Unknown | Ty::Any);
        let arms = matches!(
            e.without_parentheses(),
            Expression::ConditionalExpression(_) | Expression::ObjectExpression(_) | Expression::ArrayExpression(_)
        );
        self.json_answering = answering && arms;
        let lowered = self.expr(e);
        self.json_answering = false;
        let (rv, ty, repr) = lowered?;
        if answering && plain_answer(&ty) {
            let value = self.materialise(rv, ty.clone(), repr);
            let writer = self.rt_call("ts_json_active", vec![], Ty::Undef, Repr::F64);
            let writer = self.into_temp(writer, Ty::Undef, Repr::F64);
            let plain = self.json_plain(&writer, value, &ty, repr, e.span())?;
            return Ok(self.convert(RValue::Use(plain), Ty::Unknown, Repr::F64, want, wr));
        }
        Ok(self.convert(rv, ty, repr, want, wr))
    }

    /// Evaluate an expression whose value is only tested for truthiness.
    ///
    /// Reading a member off an asserted view (`(u as Reference<S>)[k]`) as the
    /// operand of `!x` or `x ? a : b` probes whether the property is truthy
    /// without narrowing it to the asserted field type first, so an absent or
    /// mismatched property evaluates to falsy instead of trapping.
    pub(in crate::build) fn expr_for_truthy(
        &mut self,
        e: &'a Expression<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        if let Some(read) = self.asserted_member_whole(e)? {
            return Ok(read);
        }
        self.expr(e)
    }

    /// Lower standalone `import.meta` as its `{ url, dirname, filename }` shape,
    /// matching `import.meta.<prop>` in `build/member.rs`.
    fn import_meta(&mut self, span: Span, node: NodeId) -> R<(RValue, Ty, Repr)> {
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let (Ty::Shape(shape_idx) | Ty::Iface(shape_idx)) = *ty.inner() else {
            return err(self.file, span, "`import.meta` was not typed as an object shape");
        };
        let ordered = self.a.shapes[shape_idx as usize].ordered;
        let shape_fields = self.a.shapes[shape_idx as usize].fields.clone();
        let entry_path = (self.file == self.graph.entry).then(|| {
            let path = self.rt_call("ts_exec_path", vec![], Ty::Str, Repr::F64);
            self.into_temp(path, Ty::Str, Repr::F64)
        });
        let mut fields = Vec::with_capacity(shape_fields.len());
        let mut present = crate::mir::Presence::default();
        let mut steps = Vec::new();
        for (fi, field) in shape_fields.iter().enumerate() {
            let value = match field.name.as_str() {
                "filename" | "dirname" | "url" => {
                    let rv = if let Some(path) = &entry_path {
                        match field.name.as_str() {
                            "filename" => RValue::Use(path.clone()),
                            "dirname" => {
                                self.rt_call("ts_path_dirname", vec![path.clone()], Ty::Str, Repr::F64)
                            }
                            _ => {
                                let url = self.rt_call(
                                    "ts_path_to_file_url",
                                    vec![path.clone()],
                                    Ty::Url,
                                    Repr::F64,
                                );
                                let url = self.into_temp(url, Ty::Url, Repr::F64);
                                self.rt_call("ts_url_href", vec![url], Ty::Str, Repr::F64)
                            }
                        }
                    } else {
                        let text = self.graph.unit(self.file).meta(&field.name).unwrap_or_default();
                        let i = self.intern(&text);
                        RValue::Use(Operand::Const(Const::Str(i)))
                    };
                    let (cv, ct, cr) = self.convert(rv, Ty::Str, Repr::F64, &field.ty, field.repr);
                    present.set(fi);
                    if ordered {
                        steps.push(crate::mir::LogStep::Key(fi as u32));
                    }
                    self.materialise(cv, ct, cr)
                }
                _ => zero_of(&field.ty, field.repr),
            };
            fields.push(value);
        }
        if ordered {
            present.log = Some(steps);
        }
        let built = RValue::Object {
            shape: shape_idx,
            fields,
            present,
            spread: Vec::new(),
            on_stack: false,
        };
        Ok(self.convert(built, Ty::Shape(shape_idx), Repr::F64, &ty, repr))
    }

    /// A member of a view an assertion made, read where an `unknown` is
    /// wanted or where only its truthiness is tested: what the object holds
    /// under the name, whatever that is.
    ///
    /// `doc as Manifest` names what a program expects the object to hold and
    /// proves nothing, which is why the code that follows one reads a
    /// member into an `unknown` (or tests `!!(u as Reference<S>)[k]`) and asks
    /// what it got. Read at the member's declared type first, a value that is
    /// not that type would stop before the program could ask, where node hands
    /// it over. So this read is the object's own, and the check the assertion
    /// owes is made by whatever reads the member at its type.
    fn asserted_member_whole(&mut self, e: &'a Expression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let asserted = |b: &Self, object: &Expression<'a>| match b.node_ty_opt(object.node_id()) {
            Some(Ty::Iface(view)) if b.a.asserted_views.iter().any(|(_, made)| *made == view) => Some(view),
            _ => None,
        };
        match e.without_parentheses() {
            Expression::StaticMemberExpression(m) if !m.optional => {
                let object = self.property_receiver(&m.object, m.node_id());
                if let Some(raw) =
                    self.member_through_shape_assertion_raw(object, m.property.name.as_str(), None)?
                {
                    return Ok(Some((raw.rv, raw.ty, raw.repr)));
                }
                if let Expression::TSAsExpression(cast) = object.without_parentheses()
                    && !matches!(cast.expression.without_parentheses(), Expression::TSAsExpression(_))
                    && !self.a.implied_narrow.contains_key(&(self.scope, cast.node_id()))
                    && !self.a.implied_narrow.contains_key(&(self.scope, cast.expression.node_id()))
                    && !self.a.implied_narrow.contains_key(&(self.scope, object.node_id()))
                    && matches!(self.node_ty(cast.node_id()).inner(), Ty::Sum(_) | Ty::Union(_))
                {
                    let got = self.node_ty(cast.expression.node_id());
                    if !got.is_opt() && matches!(got.inner(), Ty::Iface(_) | Ty::Unknown | Ty::Any) {
                        let (rv, ty, repr) = self.expr(&cast.expression)?;
                        let receiver = self.materialise(rv, ty.clone(), repr);
                        let (rv, _, _) =
                            self.convert(RValue::Use(receiver), ty, repr, &Ty::Unknown, Repr::F64);
                        let unk = self.materialise(rv, Ty::Unknown, Repr::F64);
                        let key = Operand::Const(Const::Str(self.intern(m.property.name.as_str())));
                        let getter = self.property_getter(&Ty::Unknown)?;
                        let call = self.user_call(
                            getter,
                            vec![unk, key, Operand::Const(Const::Int(1))],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        return Ok(Some((call, Ty::Unknown, Repr::F64)));
                    }
                }
                let Some(view) = asserted(self, &m.object) else { return Ok(None) };
                let (rv, ty, repr) = self.expr(&m.object)?;
                let receiver = self.materialise(rv, ty, repr);
                Ok(Some(self.view_property_get(receiver, view, m.property.name.as_str())))
            }
            Expression::ComputedMemberExpression(m) if !m.optional => {
                let object = self.property_receiver(&m.object, m.node_id());
                let prop = match self.a.index_plan(self.scope, m.expression.node_id()) {
                    Some(crate::infer::IndexKey::Named(key)) => Some(key.clone()),
                    _ => None,
                };
                if let Some(prop) = prop
                    && let Some(raw) =
                        self.member_through_shape_assertion_raw(object, &prop, Some(&m.expression))?
                {
                    return Ok(Some((raw.rv, raw.ty, raw.repr)));
                }
                let Some(view) = asserted(self, &m.object) else { return Ok(None) };
                if self.node_ty_opt(m.expression.node_id()).is_some_and(|t| {
                    matches!(t.inner(), Ty::Symbol | Ty::UniqueSym(_))
                }) {
                    return Ok(None);
                }
                let (rv, ty, repr) = self.expr(&m.object)?;
                let receiver = self.materialise(rv, ty, repr);
                let impure = self.rest_impure(std::iter::once(Some(&m.expression)));
                let receiver = self.snapshot(receiver, &Ty::Iface(view), Repr::F64, impure);
                let (rv, kt, kr) = self.expr(&m.expression)?;
                let key = self.materialise(rv, kt.clone(), kr);
                let key = if kt.is_str() && !kt.is_opt() {
                    key
                } else {
                    self.to_string_op(key, &kt, kr, m.expression.span())?
                };
                Ok(Some((self.view_index_get(receiver, view, key), Ty::Unknown, Repr::F64)))
            }
            _ => Ok(None),
        }
    }

    /// Whether two layouts that may both be a union's member say the same
    /// thing in every field both hold as a literal: `{ done: true }` is not
    /// `{ done?: false }` however alike the two are laid out, and which member
    /// a value converts to is what its discriminant says.
    pub(in crate::build) fn discriminants_agree(&self, m: &Ty, y: &Ty) -> bool {
        crate::relation::discriminants_agree(self.a, m, y)
    }

    /// The one place a value changes type. Widening into an option boxes when
    /// the payload is not already a pointer, narrowing out of one reads the box
    /// back, and anything else is a representation change.
    pub(in crate::build) fn convert(
        &mut self,
        rv: RValue,
        ty: Ty,
        repr: Repr,
        want: &Ty,
        wr: Repr,
    ) -> (RValue, Ty, Repr) {
        if ty == Ty::Any || *want == Ty::Any {
            let source = if ty == Ty::Any { Ty::Unknown } else { ty };
            let target = if *want == Ty::Any { &Ty::Unknown } else { want };
            let (rv, got, repr) = self.convert(rv, source, repr, target, wr);
            return (rv, if *want == Ty::Any { Ty::Any } else { got }, repr);
        }
        if *want == Ty::Void
            || (*want == Ty::Never && ty.ll_repr(repr) == "ptr")
            || (ty == *want && repr == wr)
        {
            return (rv, ty, repr);
        }
        // A literal `undefined as any` / `null as any` flowing into a typed
        // slot (e.g. `arr[i] = undefined as any`, `let k: K = undefined as any`,
        // `{ field: undefined as any }`) carries a constant sentinel rather
        // than a dynamic `unknown` value. Normalize it before `tagged_converter`
        // intercepts `(Ty::Unknown, want)` so it lands directly in the
        // `Ty::Undef | Ty::Null` handling in `convert_body` instead of a doomed
        // runtime unbox trap (e.g. `ts.unbox.view(0)`). Dynamic `unknown`
        // values remain fully checked.
        let ty = match (&ty, &rv) {
            (Ty::Unknown, RValue::Use(Operand::Const(Const::Undef)))
                if !matches!(want, Ty::Unknown | Ty::Any) =>
            {
                Ty::Undef
            }
            (Ty::Unknown, RValue::Use(Operand::Const(Const::Null)))
                if !matches!(want, Ty::Unknown | Ty::Any) =>
            {
                Ty::Null
            }
            _ => ty,
        };
        // `any | Promise<any>` / `unknown | Promise<unknown>` is already held
        // under the tagged `unknown` word (which carries both plain values and
        // boxed `Promise<...>`), so converting between it and `any`/`unknown`
        // is a representation identity.
        if let Ty::Awaitable(inner) = want
            && matches!(inner.inner(), Ty::Unknown | Ty::Any)
            && matches!(ty.inner(), Ty::Unknown | Ty::Any)
        {
            return (rv, want.clone(), wr);
        }
        if let Ty::Awaitable(inner) = &ty
            && matches!(inner.inner(), Ty::Unknown | Ty::Any)
            && matches!(want.inner(), Ty::Unknown | Ty::Any)
        {
            return (rv, want.clone(), wr);
        }
        // Out of a `T | Promise<T>` cell into the pointer an awaitable is,
        // which says itself which of the two it is.
        if let (Ty::Sum(_), Ty::Awaitable(_)) = (&ty, want) {
            let o = self.materialise(rv, ty.clone(), repr);
            let out = self.dispatch_members(o, &ty, want.clone(), wr, self.span, |_, value, member| {
                Ok((RValue::Use(value), member, Repr::F64))
            });
            return match out {
                Ok(x) => x,
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        // A JS `Record<string, any>` flowing into a data layout or union of
        // layouts: box the record into `unknown` and extract the target
        // layout(s) via `unknown_shape_as` / `tagged_converter`. Witness views
        // (`Ty::Iface`) wrap the `Dict` directly so extra properties survive
        // subsequent widening casts (e.g. `ZlibOptions` -> `StreamOptions`).
        if self.graph.unit(self.file).program.source_type.is_javascript()
            && let Ty::Dict(v) = ty.inner()
            && matches!(v.inner(), Ty::Unknown | Ty::Any)
        {
            if let Ty::Shape(si) = want.inner()
                && !self.a.shapes[*si as usize].iface
            {
                let (boxed, bt, br) = self.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                return self.convert(boxed, bt, br, want, wr);
            }
            if matches!(want.inner(), Ty::Sum(_))
                && self.a.tagged_member_of(want.inner(), &ty).is_none()
            {
                let shapes: Vec<(Ty, u32)> = self
                    .a
                    .tagged_members(want.inner())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|m| match *m.inner() {
                        Ty::Shape(si) | Ty::Iface(si) if !self.a.shapes[si as usize].iface => {
                            Some((m, si))
                        }
                        _ => None,
                    })
                    .collect();
                if let Some((first_member, first_si)) = shapes.first().cloned() {
                    let dict_op = self.materialise(rv, ty.clone(), repr);
                    let (boxed, bt, br) =
                        self.convert(RValue::Use(dict_op.clone()), ty, repr, &Ty::Unknown, Repr::F64);
                    let boxed = self.materialise(boxed, bt.clone(), br);
                    if shapes.len() == 1 {
                        let shape_ty = Ty::Shape(first_si);
                        let (sh_rv, sh_t, sh_r) =
                            self.convert(RValue::Use(boxed), bt, br, &shape_ty, Repr::F64);
                        let (m_rv, m_t, m_r) = if matches!(first_member.inner(), Ty::Iface(_)) {
                            self.convert(sh_rv, sh_t, sh_r, &first_member, Repr::F64)
                        } else {
                            (sh_rv, sh_t, sh_r)
                        };
                        return self.convert(m_rv, m_t, m_r, want, wr);
                    }
                    // Multiple shape members: pick the first whose unique or
                    // required fields exist in the record, falling back to the first.
                    let out = self.temp(want.clone(), wr);
                    let join = self.fresh();
                    for (idx_m, (member, si)) in shapes.iter().enumerate() {
                        let is_last = idx_m + 1 == shapes.len();
                        let unique_keys: Vec<String> = if is_last {
                            Vec::new()
                        } else {
                            self.a.shapes[*si as usize]
                                .fields
                                .iter()
                                .filter(|f| {
                                    shapes.iter().enumerate().all(|(j, (_, other_si))| {
                                        j == idx_m || self.a.shapes[*other_si as usize].field(&f.name).is_none()
                                    })
                                })
                                .map(|f| f.name.clone())
                                .collect()
                        };
                        if !is_last && unique_keys.is_empty() {
                            continue;
                        }
                        let take = self.fresh();
                        let next = self.fresh();
                        if is_last {
                            self.terminate(Term::Goto(take));
                        } else {
                            let mut any = Operand::Const(Const::Bool(false));
                            for key_name in &unique_keys {
                                let k = Operand::Const(Const::Str(self.intern(key_name)));
                                let has = self.rt_call("ts_map_has_str", vec![dict_op.clone(), k], Ty::Num, Repr::Int);
                                let has = self.into_temp(has, Ty::Num, Repr::Int);
                                let has = self.into_temp(
                                    RValue::Binary(BinOp::Ne, has, Operand::Const(Const::Int(0))),
                                    Ty::Bool,
                                    Repr::Int,
                                );
                                any = self.into_temp(RValue::Binary(BinOp::BitOr, any, has), Ty::Bool, Repr::Int);
                            }
                            self.terminate(Term::If { cond: any, then: take, else_: next });
                        }
                        self.start(take);
                        let shape_ty = Ty::Shape(*si);
                        let (sh_rv, sh_t, sh_r) =
                            self.convert(RValue::Use(boxed.clone()), bt.clone(), br, &shape_ty, Repr::F64);
                        let (m_rv, m_t, m_r) = if matches!(member.inner(), Ty::Iface(_)) {
                            self.convert(sh_rv, sh_t, sh_r, member, Repr::F64)
                        } else {
                            (sh_rv, sh_t, sh_r)
                        };
                        let (w_rv, _, _) = self.convert(m_rv, m_t, m_r, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), w_rv));
                        self.terminate(Term::Goto(join));
                        if !is_last {
                            self.start(next);
                        }
                    }
                    self.start(join);
                    return (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr);
                }
            }
        }
        // Out of a tagged value into one made of others: one function a pair,
        // because what it writes is an arm for every member the source may
        // hold, which for an `unknown` is every type the program boxes.
        if matches!(ty.inner(), Ty::Unknown | Ty::Sum(_))
            && matches!(
                want.inner(),
                Ty::Unknown
                    | Ty::Sum(_)
                    | Ty::Union(_)
                    | Ty::Shape(_)
                    | Ty::Iface(_)
                    | Ty::Array(_)
                    | Ty::Dict(_)
                    | Ty::Tuple(_)
                    | Ty::Class(_)
                    | Ty::Fn(_)
                    | Ty::Map(..)
                    | Ty::Set(_)
                    | Ty::Gen(..)
                    | Ty::AsyncGen(_)
                    | Ty::OpenTuple(_)
                    | Ty::ArrayMin(..)
                    | Ty::Promise(_)
                    | Ty::Iter(_)
            )
            && !(ty.inner() == &Ty::Unknown && want.inner() == &Ty::Unknown)
            && !(ty == Ty::Unknown && self.a.cell_sum.is_some_and(|cell| *want == Ty::Sum(cell)))
        {
            let js = self.is_js_nullable_narrow();
            let pair = (ty.clone(), repr, want.clone(), wr, self.guarded, js);
            // Bind non-local operands (notably `Operand::Move(Place::Deref(_))`
            // from `ts_array_pop_slot`) into a local before passing to the
            // borrowing converter so the ownership pass drops the owned slot.
            let o = match rv {
                RValue::Use(Operand::Copy(Place::Local(l))) => Operand::Copy(Place::Local(l)),
                other => self.into_temp(other, ty, repr),
            };
            let f = self.tagged_converter(pair);
            return (self.user_call(f, vec![o], want.clone(), wr), want.clone(), wr);
        }
        if self.convert_depth >= 64 {
            let (g, w) = (self.a.show(&ty), self.a.show(want));
            self.refuse(format!("cyclic conversion from `{g}` ({ty:?}) to `{w}` ({want:?})"));
            return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
        }
        self.convert_depth += 1;
        let out = self.convert_body(rv, ty, repr, want, wr);
        self.convert_depth -= 1;
        out
    }

    fn convert_body(
        &mut self,
        rv: RValue,
        ty: Ty,
        repr: Repr,
        want: &Ty,
        wr: Repr,
    ) -> (RValue, Ty, Repr) {
        // An `unknown` read as a JSON document, which is the same cell under
        // the same tags with one member fewer: the word as it stands, stopped
        // where it holds the described box a document has no place for.
        if ty == Ty::Unknown && self.a.cell_sum.is_some_and(|cell| *want == Ty::Sum(cell)) {
            let v = self.materialise(rv, ty, repr);
            if !self.guarded
                && let Some(boxed) = self.narrow_test(&v, &Ty::Unknown, &Ty::Described)
            {
                let (stop, go) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: boxed, then: stop, else_: go });
                self.start(stop);
                let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                self.start(go);
            }
            return (RValue::Use(v), want.clone(), wr);
        }
        if ty.inner() == &Ty::Void
            && (*want == Ty::Unknown
                || want.nullish().is_some_and(|n| n.undef)
                || (matches!(want, Ty::Sum(_))
                    && self
                        .a
                        .tagged_members(want)
                        .is_some_and(|ms| ms.contains(&Ty::Undef) || ms.contains(&Ty::Void))))
        {
            self.emit(StmtKind::Eval(rv));
            return self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, want, wr);
        }
        // A value narrowed to its absence is that absence, whatever the
        // present half would have been held as: a `delete` leaves a
        // `boolean | undefined` field `undefined`. A `null | undefined` is
        // the pointer it is, which a cast may have named the other one.
        if ty.is_opt() && !matches!(ty.inner(), Ty::Null | Ty::Undef) && matches!(want, Ty::Null | Ty::Undef) {
            self.materialise(rv, ty, repr);
            let value = if *want == Ty::Null { Const::Null } else { Const::Undef };
            return (RValue::Use(Operand::Const(value)), want.clone(), wr);
        }
        // An array of typed arrays is the runtime's whoever made it, with the
        // one table the runtime has for an array's elements. Going into an
        // `unknown` it is told the element's own, which carries the id a
        // typed array is boxed under.
        let rv = match ty.inner() {
            Ty::Array(elem)
                if (*want == Ty::Unknown
                    || matches!(want.inner(), Ty::Array(to) if matches!(to.inner(), Ty::Unknown | Ty::Any)))
                    && crate::ty::told_where_widened(elem) =>
            {
                let value = self.materialise(rv, ty.clone(), repr);
                let told = self.rt_call(
                    "ts_array_holds",
                    vec![
                        value.clone(),
                        Operand::Const(Const::ElemOps((**elem).clone())),
                        Operand::Const(Const::ValueOps((**elem).clone())),
                    ],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(told));
                RValue::Use(value)
            }
            _ => rv,
        };
        // A record of `never` is one nothing has filled, `Object.create(null)`
        // where no place said what it holds, and the first place it goes
        // says: the table takes that type's operations, or what is stored in
        // it next would be released by the operations of nothing.
        let rv = match (ty.inner(), want.inner()) {
            (Ty::Dict(held), Ty::Dict(read)) if !ty.is_opt() && **held == Ty::Never && **read != Ty::Never => {
                let value = self.materialise(rv, ty.clone(), repr);
                let adopt = self.rt_call("ts_map_adopt_values", vec![value.clone(), super::elem_ops_operand(read)], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(adopt));
                RValue::Use(value)
            }
            (Ty::Dict(held), Ty::Dict(read))
                if !ty.is_opt()
                    && matches!(**read, Ty::Unknown | Ty::Any)
                    && matches!(held.inner(), Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_)) =>
            {
                let value = self.materialise(rv, ty.clone(), repr);
                let sz = self.rt_call("ts_map_size", vec![value.clone()], Ty::Num, Repr::F64);
                let sz = self.into_temp(sz, Ty::Num, Repr::F64);
                let empty = self.into_temp(
                    RValue::Binary(BinOp::Eq, sz, Operand::Const(Const::F64(0.0f64.to_bits()))),
                    Ty::Bool,
                    Repr::Int,
                );
                let do_adopt = self.fresh();
                let done = self.fresh();
                self.terminate(Term::If { cond: empty, then: do_adopt, else_: done });
                self.start(do_adopt);
                let adopt = self.rt_call(
                    "ts_map_adopt_values",
                    vec![value.clone(), super::elem_ops_operand(&Ty::Unknown)],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(adopt));
                self.terminate(Term::Goto(done));
                self.start(done);
                RValue::Use(value)
            }
            _ => rv,
        };
        let typed_dict = matches!(
            ty.inner(),
            Ty::Dict(held) if !matches!(**held, Ty::Unknown | Ty::Any)
        );
        let widened_record = matches!((ty.inner(), want.inner()),
            (Ty::Dict(held), Ty::Dict(read)) if matches!(**read, Ty::Unknown | Ty::Any) && !matches!(**held, Ty::Unknown | Ty::Any));
        let rv = if !ty.is_opt() && typed_dict && (*want == Ty::Unknown || widened_record) {
            let value = self.materialise(rv, ty.clone(), repr);
            match self.property_getter(ty.inner()) {
                Ok(getter) => {
                    let call = self.rt_call("ts_map_set_property_get",
                        vec![value.clone(), Operand::Const(Const::FnRef(getter))], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                Err(error) => self.record(error),
            }
            RValue::Use(value)
        } else { rv };
        let rv = if !ty.is_opt() && matches!(ty.inner(), Ty::Map(..) | Ty::Set(_)) && *want == Ty::Unknown {
            let value = self.materialise(rv, ty.clone(), repr);
            match self.collection_query(ty.inner()) {
                Ok(query) => {
                    let call = self.rt_call("ts_map_set_query", vec![value.clone(),
                        Operand::Const(Const::FnRef(query))], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                Err(error) => self.record(error),
            }
            RValue::Use(value)
        } else { rv };
        if matches!((&ty, want), (Ty::Promise(_), Ty::Promise(_))) {
            return (rv, want.clone(), wr);
        }
        // `object` is the cell an `unknown` is with its primitives left
        // out, so a view goes into it erased the same way.
        let cell = |a: &crate::infer::Analysis, t: &Ty| {
            matches!(t, Ty::Sum(_)) && a.tagged_members(t).is_some_and(|members| members.contains(&Ty::Described))
        };
        if let Ty::Iface(shape) = ty.inner()
            && !(matches!(want.inner(), Ty::Gen(..))
                && (self.a.iterator_of(&ty).is_some()
                    || self.a.shapes[*shape as usize].field("next").is_some()))
            && !(matches!(want.inner(), Ty::AsyncGen(_))
                && (self.a.async_iterator_of(&ty).is_some()
                    || self.a.shapes[*shape as usize].field("next").is_some()))
            && (*want.inner() == Ty::Unknown
                || (cell(self.a, want.inner())
                    && matches!(
                        self.tagged_member_for(want.inner(), &Ty::Iface(*shape)),
                        None | Some(Ty::Described)
                    ))
                || (matches!(want.inner(), Ty::Sum(_))
                    && self.tagged_member_for(want.inner(), &Ty::Iface(*shape)).is_none())
                || (crate::ty::boxable(want.inner()) && !matches!(want.inner(), Ty::Iface(_))))
        {
            // A layout that is itself viewed is held as its view, which is
            // what `view_layout` answers: reading it again through the table
            // read it back forever, and the compiler ran out of stack.
            if let Ty::Shape(target) = want.inner()
                && *ty.inner() == Ty::Iface(*target)
                && *self.a.shape_ty(*target).inner() == Ty::Iface(*target)
            {
                return (rv, want.clone(), wr);
            }
            // Into a layout of data members the view's table answers, which
            // knows the value it stands over where an `unknown` would have
            // to be asked: `Builder::witness_layout`.
            if let Ty::Shape(target) = want.inner()
                && !self.a.shapes[*target as usize].iface
                && (!ty.is_opt() || want.is_opt())
            {
                if ty.is_opt() {
                    return self.convert_optional(rv, ty, repr, want, wr);
                }
                let (shape, target) = (*shape, *target);
                let value = self.materialise(rv, ty, repr);
                let (rv, got, r) = self.view_layout(value, shape, target);
                return self.convert(rv, got, r, want, wr);
            }
            if ty.is_opt() {
                return self.convert_optional(rv, ty, repr, want, wr);
            }
            self.erase_view(*shape);
            let value = self.materialise(rv, ty, repr);
            let erased = self.rt_call("ts_iface_value", vec![value], Ty::Unknown, Repr::F64);
            return self.convert(erased, Ty::Unknown, Repr::F64, want, wr);
        }
        // A wrapped view (such as `vt.<shape>.unknown` carrying a sentinel
        // `symbol` like Effect's `Yield` across an `as any` boundary) widened
        // into a sum holding both the view and `symbol` unwraps the symbol into
        // its own tag so `current === Yield` matches in O(1), while leaving
        // direct class views (`vt[1] == NULL`) on the fast path.
        if let Ty::Iface(shape) = ty.inner()
            && !ty.is_opt()
            && !want.is_opt()
            && matches!(want, Ty::Sum(_))
            && let Some((iface_slot, iface_tag)) = self.a.slot_of(want, &Ty::Iface(*shape))
            && let Some(sym_member) = self
                .a
                .tagged_members(want)
                .and_then(|ms| ms.into_iter().find(|m| matches!(m, Ty::Symbol | Ty::UniqueSym(_))))
            && let Some((sym_slot, sym_tag)) = self.a.slot_of(want, &sym_member)
            && self.a.described.iter().any(|t| matches!(t, Ty::Symbol | Ty::UniqueSym(_)))
        {
            let value = self.materialise(rv, ty.clone(), repr);
            let wrapped = self.rt_call("ts_iface_is_wrapped", vec![value.clone()], Ty::Bool, Repr::Int);
            let wrapped = self.into_temp(wrapped, Ty::Bool, Repr::Int);
            let out = self.temp(want.clone(), wr);
            let check = self.fresh();
            let as_sym = self.fresh();
            let as_iface = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond: wrapped, then: check, else_: as_iface });
            self.start(check);
            self.erase_view(*shape);
            let erased = self.rt_call("ts_iface_value", vec![value.clone()], Ty::Unknown, Repr::F64);
            let erased = self.into_temp(erased, Ty::Unknown, Repr::F64);
            let is_sym = self.into_temp(
                RValue::DescIs {
                    value: erased.clone(),
                    ask: crate::mir::DescAsk::Word("symbol"),
                    tag: self.desc_tag(&Ty::Unknown),
                },
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: is_sym, then: as_sym, else_: as_iface });
            self.start(as_sym);
            let raw_sym = self.tagged_member_read(&Ty::Unknown, &Ty::Symbol, erased, Repr::F64);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::SumNew { value: raw_sym, slot: sym_slot, tag: sym_tag, desc: None, on_stack: false },
            ));
            self.terminate(Term::Goto(join));
            self.start(as_iface);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::SumNew { value, slot: iface_slot, tag: iface_tag, desc: None, on_stack: false },
            ));
            self.terminate(Term::Goto(join));
            self.start(join);
            return (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr);
        }
        // A value where a `boolean` is wanted is the truth of it. Nothing but
        // a callback whose declared return is `boolean` reaches here with a
        // type that is not one, the checker refusing the rest, and there it is
        // what JavaScript does at the branch the caller writes.
        if want.is_bool() && !ty.is_bool() && !ty.is_num() {
            let o = self.materialise(rv, ty.clone(), repr);
            let b = self.truthy(o, &ty);
            return (RValue::Use(b), Ty::Bool, Repr::Int);
        }
        // A literal null or undefined flowing into a slot that cannot hold one
        // only happens on a branch the condition already excluded, but the
        // value still has to be well typed.
        match ty {
            // A value of type `never` is one no branch that runs produces, so
            // this is reached only where the narrowing already ruled the path
            // out: the `default` of a switch that named every member, and the
            // `assertNever` such a branch calls. The value still has to be
            // well typed, which is the same reason an excluded `null` below
            // becomes the wanted type's zero rather than staying a null.
            Ty::Never => return (RValue::Use(zero_of(want, wr)), want.clone(), wr),
            Ty::Null if !want.is_opt() && !want.is_ptr() => {
                return (RValue::Use(zero_of(want, wr)), want.clone(), wr)
            }
            Ty::Undef if !want.is_opt() && !want.is_ptr() => {
                return (RValue::Use(zero_of(want, wr)), want.clone(), wr)
            }
            // An optional number's absence is one of its spare NaNs. Passing
            // the null pointer through would store a pointer in a double.
            Ty::Null | Ty::Undef if is_opt_num(want) => {
                let bits = if ty == Ty::Null { crate::ty::OPT_NUM_NULL } else { crate::ty::OPT_NUM_UNDEF };
                return (RValue::Use(Operand::Const(Const::F64(bits))), want.clone(), wr)
            }
            // A non-constant `Ty::Undef` (e.g. a parameter typed `initial?: undefined`
            // that received an `any` `TsVal` at runtime) converted back into `unknown`
            // must retain the `TsVal` (no-op for NULL/`undefined`, increments RC for
            // any live `TsVal` so storing it outlives the caller).
            Ty::Undef
                if *want == Ty::Unknown
                    && !matches!(rv, RValue::Use(Operand::Const(Const::Undef))) =>
            {
                let tmp = self.temp(Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(tmp), rv));
                self.emit(StmtKind::Dup(Operand::Copy(Place::Local(tmp))));
                return (RValue::Use(Operand::Copy(Place::Local(tmp))), want.clone(), wr);
            }
            Ty::Null | Ty::Undef => {
                if let Ty::Sum(_) = want
                    && let Some((slot, tag)) = self.a.slot_of(want, &ty)
                    && tag != 0
                {
                    let val = if matches!(ty, Ty::Null) { Const::Null } else { Const::Undef };
                    return (
                        RValue::SumNew { value: Operand::Const(val), slot, tag, desc: None, on_stack: false },
                        want.clone(),
                        wr,
                    );
                }
                return (rv, want.clone(), wr);
            }
            _ => {}
        }
        // A nullish-only option has no payload to unbox. Its two pointer
        // sentinels are already the representation used by pointer options
        // and tagged values, including a narrowed null singleton.
        if matches!(&ty, Ty::Opt(inner, _) if **inner == Ty::Null) && want.is_ptr() {
            return (rv, want.clone(), wr);
        }
        let tagged = |t: &Ty| matches!(t, Ty::Sum(_) | Ty::Unknown);
        // Optional payloads still cross the same ABI boundaries as present
        // values. Guard absence before allocating an adapter or a witness.
        if ty.is_opt() && want.is_opt() && ty.inner() != want.inner() {
            return self.convert_optional(rv, ty, repr, want, wr);
        }
        // Tagged sources carry absence in their tag space without Ty::Opt.
        // Their checked optional narrowing below must test before unboxing.
        if let Ty::Opt(inner, _) = want
            && !ty.is_opt() && !tagged(ty.inner()) && &ty != inner.as_ref()
        {
            let (rv, got, r) = self.convert(rv, ty, repr, inner, wr);
            let want_ll = inner.ll_repr(wr);
            if got != **inner && got.ll_repr(r) != want_ll {
                return (rv, got, r);
            }
            return self.convert(rv, (**inner).clone(), r, want, wr);
        }
        // A builtin constructor value (`Date`, `Uint8Array`, `globalThis.File`)
        // flowing into a construct-signature slot (`new (...args: any[]) => T`)
        // must become a real `TsClosure*` so RC (`ts_closure_dup`/`drop`) when
        // captured in closures like `(u) => u instanceof constructor` is safe.
        if let (Ty::Module(Dep::Builtin(name)), Ty::Fn(b)) = (&ty, want)
            && b.construct
        {
            let name = *name;
            let _ = self.materialise(rv, ty, repr);
            let ll_tag = |t: &Ty| match t.ll_repr(Repr::F64) {
                "ptr" => 'p',
                "double" => 'd',
                "i64" => 'i',
                "i1" => 'b',
                "void" => 'v',
                _ => 'x',
            };
            let mut abi = String::new();
            if let Some(this_ty) = &b.this_param {
                abi.push('t');
                abi.push(ll_tag(this_ty));
            }
            for p in &b.params {
                abi.push(ll_tag(p));
            }
            abi.push('_');
            abi.push(ll_tag(&b.ret));
            let symbol = format!("ts.builtin.{}.ctor.{abi}", sanitise(name));
            if self.lifted.insert(symbol.clone()) {
                let saved = self.swap_out();
                let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                let this = b.this_param.as_deref().cloned();
                self.start_adapter_body_with(&symbol, b, Ty::Undef, None, this);
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
                self.unwind_entry = saved_unwind_entry;
                self.swap_in(saved);
                self.extra.push(built);
            }
            let value = self.static_closure(symbol, crate::ty::FunctionKind::Ordinary);
            return (value, want.clone(), wr);
        }
        // A typed function into a `Function`, which is the one assignment
        // between two function types whose parameters need not agree. What
        // goes in the slot is an adapter over the value rather than the value,
        // because the two ABIs differ: see `any_fn_adapter`.
        // A function value into a slot whose entry is a different shape. The
        // two are one type to the checker and two ABIs here, so what goes in
        // the slot is an adapter over the value: see `fn_adapter`.
        //
        // Only where the ABI actually differs. A parameter list that differs
        // in name alone is the same word in the same place, and wrapping it
        // would cost the value its identity: `removeEventListener` compares
        // the function it is given with the one `add` was, and a second
        // adapter over one listener is not the first.
        if let (Ty::Fn(src), Ty::Fn(dst)) = (&ty, want) {
            let attach_statics = crate::infer::class_constructed(src)
                .filter(|_| dst.properties.is_some() && crate::infer::class_constructed(dst).is_none());
            let abi_differs = !crate::ty::fn_abi_same(src, dst, self.a.target);
            if abi_differs || attach_statics.is_some() {
                let (src_fn, dst_fn) = ((**src).clone(), (**dst).clone());
                let is_sum_rest = |f: &crate::ty::FnTy| {
                    f.rest && matches!(f.params.last().map(Ty::inner), Some(Ty::Sum(_)))
                };
                if let Some(class) = attach_statics {
                    let orig_ctor = self.materialise(rv, ty.clone(), repr);
                    let (out_rv, out_ty, out_repr) = if abi_differs {
                        if is_sum_rest(&src_fn) || is_sum_rest(&dst_fn) {
                            self.fn_sum_rest_adapter(
                                RValue::Use(orig_ctor.clone()),
                                src_fn,
                                dst_fn.clone(),
                                want,
                                wr,
                            )
                        } else {
                            self.fn_adapter(
                                RValue::Use(orig_ctor.clone()),
                                src_fn,
                                dst_fn.clone(),
                                want,
                                wr,
                            )
                        }
                    } else {
                        (RValue::Use(orig_ctor.clone()), want.clone(), wr)
                    };
                    let out_fn = self.materialise(out_rv, out_ty.clone(), out_repr);
                    let props = dst_fn
                        .properties
                        .expect("`attach_statics` checked `dst.properties.is_some()`");
                    let fields: Vec<(String, bool)> = self.a.shapes[props as usize]
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), f.optional))
                        .collect();
                    let of = super::statics::Statics::Value(orig_ctor.clone(), class.clone());
                    for (name, optional) in fields {
                        let arms = self.a.static_arms(&class, &name, false, false);
                        if arms.is_empty() {
                            continue;
                        }
                        let has_unreadable = arms.iter().any(|arm| match &arm.target {
                            crate::infer::StaticTarget::Method(key) => {
                                self.a.fns.get(key).is_none_or(|msig| msig.receiver.is_some())
                            }
                            crate::infer::StaticTarget::Setter(_) => true,
                            _ => false,
                        });
                        if has_unreadable {
                            // Generic, setter-only, or `this`-reading static methods cannot be
                            // read through `static_get`. For a single-arm required `this`-reading
                            // static method, bind `orig_ctor` as `this` in a small closure; skip
                            // optional or otherwise unbindable ones cleanly rather than aborting.
                            if !optional
                                && let [arm] = arms.as_slice()
                                && let crate::infer::StaticTarget::Method(key) = &arm.target
                                && let Some(msig) = self.a.fns.get(key).cloned()
                                && let Some(recv_ty) = msig.receiver.clone()
                                && !self.a.native_fns.contains_key(&msig.ll_name)
                                && !self.a.unbuilt_classes.contains(&class)
                                && key
                                    .split_once(".static.")
                                    .is_none_or(|(owner, _)| !self.a.unbuilt_classes.contains(owner))
                            {
                                let (recv_rv, recv_t, recv_r) = self.convert(
                                    RValue::Use(orig_ctor.clone()),
                                    ty.clone(),
                                    repr,
                                    &recv_ty,
                                    Repr::F64,
                                );
                                let bound_this = self.materialise(recv_rv, recv_t, recv_r);
                                let ll = recv_ty.ll_repr(Repr::F64);
                                let env_shape = if let Some(i) = self.envs.iter().position(|s| {
                                    s.len() == 1 && !s[0].cell && s[0].ll == ll && s[0].ty == recv_ty
                                }) {
                                    i as u32
                                } else {
                                    let i = self.envs.len() as u32;
                                    self.envs.push(vec![crate::mir::EnvSlot {
                                        ll,
                                        ty: recv_ty.clone(),
                                        cell: false,
                                    }]);
                                    i
                                };
                                let mut bound_sig = msig.as_value();
                                bound_sig.this_param = None;
                                let symbol = format!("ts.{key}.bound_static.{env_shape}");
                                if self.lifted.insert(symbol.clone()) {
                                    let saved = self.swap_out();
                                    let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                                    let (env, taken, count) = self.start_adapter_body(
                                        &symbol,
                                        &bound_sig,
                                        Ty::Undef,
                                        Some(env_shape),
                                    );
                                    let this_op = self.into_temp(
                                        RValue::Load(Place::Field {
                                            base: env,
                                            index: 0,
                                            owner: FieldOwner::Env(env_shape),
                                        }),
                                        recv_ty.clone(),
                                        Repr::F64,
                                    );
                                    let input = super::lambda::AdapterInput {
                                        sig: &bound_sig,
                                        taken: &taken,
                                        count,
                                    };
                                    let mut args = vec![this_op];
                                    args.extend(self.adapter_arguments(
                                        &input,
                                        &bound_sig,
                                        &msig.param_repr,
                                    ));
                                    if msig.takes_argc() {
                                        args.push(Operand::Copy(Place::Local(count)));
                                    }
                                    let (ret_ty, ret_repr) = if msig.is_async || msig.is_generator {
                                        (msig.call_result(), Repr::F64)
                                    } else {
                                        (msig.ret.clone(), msig.ret_repr)
                                    };
                                    let call_rv = self.call_with(
                                        Callee::Static(msig.ll_name.clone()),
                                        args,
                                        ret_ty.clone(),
                                        ret_repr,
                                    );
                                    let built = self.finish_adapter_body(
                                        call_rv,
                                        ret_ty,
                                        ret_repr,
                                        &bound_sig.ret,
                                    );
                                    self.unwind_entry = saved_unwind_entry;
                                    self.swap_in(saved);
                                    self.extra.push(built);
                                }
                                let closure_rv = RValue::Closure {
                                    func: symbol,
                                    env: vec![bound_this],
                                    env_shape,
                                    kind: ClosureKind::Fresh,
                                    function_kind: crate::ty::FunctionKind::NonConstructor,
                                };
                                self.function_property_set(
                                    out_fn.clone(),
                                    &name,
                                    closure_rv,
                                    Ty::Fn(Arc::new(bound_sig)),
                                    Repr::F64,
                                );
                            }
                            continue;
                        }
                        match self.static_get(&of, &name, Some((Ty::Unknown, Repr::F64)), self.span) {
                            Ok(Some((val_rv, val_ty, val_repr))) => {
                                self.function_property_set(
                                    out_fn.clone(),
                                    &name,
                                    val_rv,
                                    val_ty,
                                    val_repr,
                                );
                            }
                            Ok(None) => {}
                            Err(e) => self.record(e),
                        }
                    }
                    return (RValue::Use(out_fn), out_ty, out_repr);
                }
                if is_sum_rest(&src_fn) || is_sum_rest(&dst_fn) {
                    return self.fn_sum_rest_adapter(rv, src_fn, dst_fn, want, wr);
                }
                return self.fn_adapter(rv, src_fn, dst_fn, want, wr);
            }
        }
        if let (Ty::Tuple(from), Ty::Tuple(to)) = (&ty, want)
            && from.as_slice() != to.as_slice()
        {
            if let (Some(&source), Some(&shape)) = (
                self.a.tuple_shape.get(from.as_slice()),
                self.a.tuple_shape.get(to.as_slice()),
            ) && from.len() <= to.len()
                && from.required_count() >= to.required_count()
            {
                let from = from.clone();
                let to = to.clone();
                let src_op = self.materialise(rv, ty.clone(), repr);
                let (src_op, base) = match src_op.local() {
                    Some(base) => (src_op, base),
                    None => {
                        let spilled = self.into_temp(RValue::Use(src_op), ty.clone(), repr);
                        let base = spilled.local().expect("temp operand is a local");
                        (spilled, base)
                    }
                };
                let length = self.tuple_length(&src_op, &from);
                let mut fields = Vec::with_capacity(to.len());
                for (index, to_ty) in to.iter().enumerate() {
                    if let Some(held_ty) = from.get(index) {
                        let load = RValue::Load(Place::Field {
                            base,
                            index: index as u32,
                            owner: FieldOwner::Tuple(source),
                        });
                        let held = self.into_temp(load, held_ty.clone(), Repr::F64);
                        let (crv, ct, cr) = self.convert(RValue::Use(held), held_ty.clone(), Repr::F64, to_ty, Repr::F64);
                        fields.push(self.materialise(crv, ct, cr));
                    } else {
                        fields.push(zero_of(to_ty, Repr::F64));
                    }
                }
                let tuple = RValue::Tuple { shape, items: fields, length, on_stack: false };
                return (tuple, want.clone(), wr);
            }
            self.refuse("tuple views with different element storage need read and write adapters");
            return (rv, ty, repr);
        }
        // A tuple where an array is wanted is a copy of its positions into
        // one, converted to the element, and where an `unknown` is wanted it
        // is that array of unknowns: a tuple is an array to node and to
        // `Array.isArray`, so it is not boxed the way a class is.
        if let Ty::Tuple(items) = ty.inner()
            && !ty.is_opt()
            && !want.is_opt()
            && let Some(elem) = match want.inner() {
                Ty::Array(e) => Some((**e).clone()),
                Ty::ArrayMin(b, _) => match b.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                Ty::OpenTuple(o) => match o.array.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                Ty::Gen(y, ..) => Some((**y).clone()),
                Ty::Unknown => Some(Ty::Unknown),
                _ => None,
            }
        {
            let items = items.clone();
            let value = self.materialise(rv, ty.clone(), repr);
            let value = if value.local().is_some() {
                value
            } else {
                self.into_temp(RValue::Use(value), ty.clone(), repr)
            };
            return match self.tuple_array(&value, &items, &elem) {
                Ok(array) => {
                    let array_ty = Ty::Array(Arc::new(elem));
                    self.convert(RValue::Use(array), array_ty, Repr::F64, want, wr)
                }
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        // An empty `never[]` widened to `unknown` has no elements to copy;
        // hand over an empty `unknown[]` so element ops match `unknown`.
        if let Ty::Array(elem) = ty.inner()
            && !ty.is_opt()
            && matches!(want, Ty::Unknown | Ty::Any)
            && **elem == Ty::Never
        {
            let _ = self.materialise(rv, ty.clone(), repr);
            let empty = RValue::Array {
                elem: Ty::Unknown,
                elem_repr: Repr::F64,
                items: Vec::new(),
                on_stack: false,
            };
            return self.convert(empty, Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, want, wr);
        }
        // An array of a sum into an `unknown` is an array of unknowns too:
        // its slots hold the sum's own tags, which no word the container
        // carries can say, so each element is widened into a new array.
        if let Ty::Array(elem) = ty.inner()
            && !ty.is_opt()
            && *want == Ty::Unknown
            && (crate::ty::widens_by_copy(elem) || matches!(elem.inner(), Ty::Fn(_)))
        {
            let from = (**elem).clone();
            let value = self.materialise(rv, ty.clone(), repr);
            return match self.array_widened(&value, &from) {
                Ok(array) => self.convert(RValue::Use(array), Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, want, wr),
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        // An array whose element type differs in representation or layout from
        // the target array maps each element through `convert` unless both
        // sides share the exact same runtime slot representation. When widening
        // to `unknown[]`, preserve array identity whenever the element's
        // `TsElemOps` can already describe its slots (so mutations through
        // `unknown` update the original array in place).
        let seq_elem = |t: &Ty| -> Option<Ty> {
            match t {
                Ty::Array(e) => Some((**e).clone()),
                Ty::ArrayMin(arr, _) => match arr.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                Ty::OpenTuple(o) => match o.array.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                _ => None,
            }
        };
        if let (Some(from), Some(to)) = (seq_elem(ty.inner()), seq_elem(want.inner()))
            && !ty.is_opt()
            && !want.is_opt()
            && from != to
            && !self.same_array_repr(&from, &to)
            && (from == Ty::Never
                || if matches!(to.inner(), Ty::Unknown | Ty::Any) {
                    !crate::ty::describable(&from)
                        || (crate::rt::any_kind(&from, false) == 9 && !self.is_described_id(from.inner()))
                } else {
                    true
                })
        {
            let value = self.materialise(rv, ty.clone(), repr);
            let is_c_runtime_elem = |t: &Ty| -> bool {
                match t.inner() {
                    Ty::TypedArray(_) | Ty::DataView | Ty::ArrayBuffer | Ty::Tuple(_) => true,
                    Ty::Sum(u) => self.a.sums[*u as usize].members.iter().any(|m| {
                        matches!(m.inner(), Ty::TypedArray(_) | Ty::DataView | Ty::ArrayBuffer | Ty::Tuple(_))
                    }),
                    _ => false,
                }
            };
            let use_view = from != Ty::Never
                && self.is_ptr_array_elem(&to)
                && !is_c_runtime_elem(&from)
                && !is_c_runtime_elem(&to);
            let res = if use_view {
                self.array_view(&value, &from, &to)
            } else {
                self.array_convert(&value, &from, &to)
            };
            return match res {
                Ok(array) => (RValue::Use(array), want.clone(), wr),
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        // An empty `Map<never, _>` or `Set<never>` rebuilt with the target's
        // key kind and element ops, or a `Map<K, never>` adopting value ops.
        if !ty.is_opt() && !want.is_opt() {
            match (ty.inner(), want.inner()) {
                (Ty::Map(ak, _), Ty::Map(bk, bv)) if **ak == Ty::Never && **bk != Ty::Never => {
                    let _ = self.materialise(rv, ty.clone(), repr);
                    let kind = crate::build::lower::collection::key_kind(bk);
                    let kops = if kind == 2 || bk.is_bool() {
                        super::elem_ops_operand(bk)
                    } else {
                        Operand::Const(Const::Undef)
                    };
                    let made = self.rt_call(
                        "ts_map_new",
                        vec![Operand::Const(Const::Int(kind)), kops, super::elem_ops_operand(bv)],
                        want.clone(),
                        Repr::F64,
                    );
                    return (made, want.clone(), wr);
                }
                (Ty::Map(_, av), Ty::Map(_, bv)) if **av == Ty::Never && **bv != Ty::Never => {
                    let value = self.materialise(rv, ty.clone(), repr);
                    let adopt = self.rt_call(
                        "ts_map_adopt_values",
                        vec![value.clone(), super::elem_ops_operand(bv)],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(adopt));
                    return (RValue::Use(value), want.clone(), wr);
                }
                (Ty::Set(a), Ty::Set(b)) if **a == Ty::Never && **b != Ty::Never => {
                    let _ = self.materialise(rv, ty.clone(), repr);
                    let kind = crate::build::lower::collection::key_kind(b);
                    let kops = if kind == 2 || b.is_bool() {
                        super::elem_ops_operand(b)
                    } else {
                        Operand::Const(Const::Undef)
                    };
                    let made = self.rt_call(
                        "ts_map_new",
                        vec![Operand::Const(Const::Int(kind)), kops, super::elem_ops_operand(&Ty::Void)],
                        want.clone(),
                        Repr::F64,
                    );
                    return (made, want.clone(), wr);
                }
                // A generator/iterable asserted to a `Set`: drain the generator
                // into a fresh `Set` with the target element's key kind & ops.
                (Ty::Gen(elem, ..), Ty::Set(want_elem)) => {
                    let elem = (**elem).clone();
                    let want_elem = (**want_elem).clone();
                    let src = self.materialise(rv, ty.clone(), repr);
                    let kind = crate::build::lower::collection::key_kind(&want_elem);
                    let kops = if kind == 2 || want_elem.is_bool() {
                        super::elem_ops_operand(&want_elem)
                    } else {
                        Operand::Const(Const::Undef)
                    };
                    let made = self.rt_call(
                        "ts_map_new",
                        vec![Operand::Const(Const::Int(kind)), kops, super::elem_ops_operand(&Ty::Void)],
                        want.clone(),
                        Repr::F64,
                    );
                    let set = self.into_temp(made, want.clone(), Repr::F64);
                    let header = self.fresh();
                    let body_b = self.fresh();
                    let exit = self.fresh();
                    self.terminate(Term::Goto(header));
                    self.start(header);
                    match self.sync_iteration_step(src, &elem, SyncIterator::Generator, body_b, exit) {
                        Ok(v) => {
                            self.start(body_b);
                            let key = self.map_key_from(RValue::Use(v), elem, Repr::F64, &want_elem, false);
                            self.map_store(set.clone(), key, None);
                            self.terminate(Term::Goto(header));
                            self.start(exit);
                        }
                        Err(e) => {
                            self.record(e);
                            self.terminate(Term::Goto(exit));
                            self.start(exit);
                        }
                    }
                    return (RValue::Use(set), want.clone(), wr);
                }
                _ => {}
            }
        }
        // In JS units, a record whose value type differs in representation
        // from a typed target record converts each entry via `record_convert`.
        if self.graph.unit(self.file).program.source_type.is_javascript()
            && let (Ty::Dict(from), Ty::Dict(to)) = (ty.inner(), want.inner())
            && !ty.is_opt()
            && !want.is_opt()
            && from != to
            && !matches!(to.inner(), Ty::Unknown | Ty::Any)
            && !self.same_array_repr(from, to)
        {
            let from = (**from).clone();
            let to = (**to).clone();
            let value = self.materialise(rv, ty.clone(), repr);
            return match self.record_convert(&value, &from, &to) {
                Ok(rec) => (RValue::Use(rec), want.clone(), wr),
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        // A typed array flowing into `unknown[]` / `any[]` (e.g. `ArrayLike<unknown>`
        // receiving a `Uint8Array`): copy each element into a boxed `unknown[]`.
        if let (Ty::TypedArray(prim), Ty::Array(elem)) = (ty.inner(), want.inner())
            && !ty.is_opt()
            && !want.is_opt()
            && matches!(elem.inner(), Ty::Unknown | Ty::Any)
        {
            let prim = *prim;
            let elem_ty = prim.elem_ty();
            let elem_repr = prim.repr();
            let value = self.materialise(rv, ty.clone(), repr);
            let out_ty = Ty::Array(Arc::new(Ty::Unknown));
            let arr = self.into_temp(
                RValue::Array {
                    elem: Ty::Unknown,
                    elem_repr: Repr::F64,
                    items: Vec::new(),
                    on_stack: false,
                },
                out_ty,
                Repr::F64,
            );
            let Some(base) = value.local() else {
                return (RValue::Use(arr), want.clone(), wr);
            };
            let len = self.into_temp(RValue::Len(value), Ty::Num, Repr::Int);
            let idx = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
            let header = self.fresh();
            let body = self.fresh();
            let exit = self.fresh();
            self.terminate(Term::Goto(header));
            self.start(header);
            let cond = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond, then: body, else_: exit });
            self.start(body);
            let load = RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            });
            let (boxed_rv, boxed_ty, boxed_repr) =
                self.convert(load, elem_ty, elem_repr, &Ty::Unknown, Repr::F64);
            let boxed_val = self.materialise(boxed_rv, boxed_ty, boxed_repr);
            self.push_array(&arr, boxed_val, &Ty::Unknown, Repr::F64);
            let next_idx = self.into_temp(
                RValue::Binary(
                    BinOp::Add,
                    Operand::Copy(Place::Local(idx)),
                    Operand::Const(Const::Int(1)),
                ),
                Ty::Num,
                Repr::Int,
            );
            self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(next_idx)));
            self.terminate(Term::Goto(header));
            self.start(exit);
            return (RValue::Use(arr), want.clone(), wr);
        }
        // The way back, `u as [number, string]`: the array the `unknown`
        // holds, read position by position with each element narrowed to
        // what the tuple says is there, and the program stopped where the
        // array is too short for a required position, which is the same
        // refusal a narrowing to any other member makes.
        if self.graph.unit(self.file).program.source_type.is_javascript()
            && let (Ty::TypedArray(prim), Ty::Tuple(items)) = (ty.inner(), want.inner())
            && !want.is_opt()
            && !ty.is_opt()
            && items.iter().all(|t| t.is_num())
        {
            let prim = *prim;
            let items = items.clone();
            let value = self.materialise(rv, ty.clone(), repr);
            return match self.typed_array_tuple(&value, prim, &items) {
                Ok(tuple) => (RValue::Use(tuple), want.clone(), wr),
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        if let Ty::Tuple(items) = want.inner()
            && !want.is_opt()
            && !ty.is_opt()
            && let Some(elem) = seq_elem(ty.inner())
        {
            let items = items.clone();
            let value = self.materialise(rv, ty.clone(), repr);
            return match self.array_tuple(&value, &elem, &items) {
                Ok(tuple) => (RValue::Use(tuple), want.clone(), wr),
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        // A discriminated union into something that is not one: which
        // member is there is the layout number in the header, so this is a
        // switch over it and each arm converts the member it holds. A sum of
        // objects into one layout every member goes into is the same switch
        // over its tag.
        let union_into = match ty.inner() {
            Ty::Union(u) => {
                !matches!(want.inner(), Ty::Union(_) | Ty::Unknown)
                    // Not a narrowing to one of its own members, which a tag
                    // test has already decided and which is the pointer read
                    // back.
                    && !self.a.unions[*u as usize].members.iter().any(|(_, o)| match (o, want.inner()) {
                        (FieldOwner::Shape(i), Ty::Shape(j)) => i == j,
                        (FieldOwner::Class(c), Ty::Class(d)) => c == d,
                        _ => false,
                    })
            }
            g @ Ty::Sum(_) => {
                ((matches!(want.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Union(_))
                    && self.a.tagged_members(g).is_some_and(|ms| !ms.contains(&Ty::Described)))
                    || (self.graph.unit(self.file).program.source_type.is_javascript()
                        && matches!(want.inner(), Ty::Tuple(_))))
                    && self.a.tagged_members(g).is_some_and(|ms| !ms.contains(want.inner()))
            }
            _ => false,
        };
        if union_into && !ty.is_opt() && !want.is_opt() {
            let o = self.materialise(rv, ty.clone(), repr);
            let out = self.dispatch_members(o, &ty, want.clone(), wr, self.span, |b, value, member| {
                if matches!(want.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Union(_))
                    && matches!(
                        member.inner(),
                        Ty::Bool
                            | Ty::BoolLit(_)
                            | Ty::Num
                            | Ty::NumSet(_)
                            | Ty::Str
                            | Ty::StrLit(_)
                            | Ty::StrSet(_)
                            | Ty::Null
                            | Ty::Undef
                            | Ty::Void
                            | Ty::Never
                    )
                {
                    let fail = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    b.emit(StmtKind::Eval(fail));
                    return Ok((RValue::Use(zero_of(want, wr)), want.clone(), wr));
                }
                Ok(b.convert(RValue::Use(value), member, Repr::F64, want, wr))
            });
            return match out {
                Ok(x) => x,
                Err(e) => {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                }
            };
        }
        // A tagged type inside an option is still tagged. The `Opt` arms below
        // hand a pointer straight through when the payload is one, and a cell
        // is a pointer, so a narrowed `V | undefined` came out still a cell and
        // was then read as whatever the branch had proved it was.
        if tagged(want.inner()) || tagged(ty.inner()) {
            let (w, g) = (want.inner().clone(), ty.inner().clone());
            if tagged(&g) && w == Ty::Undef {
                return (rv, want.clone(), wr);
            }
            if tagged(&g) && matches!(want, Ty::Opt(..)) && !tagged(&w) {
                return self.narrow_tagged_option(rv, ty, repr, want, wr);
            }
            // Two tagged types whose members agree are the same value: the tag
            // in the cell is the member's own, so it reads the same in both.
            if tagged(&w) && tagged(&g) {
                // An optional tagged value (`{} | null`, etc.) widened into a
                // non-optional tagged sum that carries `null`/`undefined` as a
                // member tag must pack a runtime nullish pointer into that tag
                // rather than falling through to a no-op or `SumRetag` on `0x0`.
                // `w != g` ensures `optional_through`'s inner unwrap
                // (`Opt(Sum(g)) -> Sum(g)`) does not recurse.
                if ty.is_opt()
                    && !want.is_opt()
                    && w != g
                    && let Some(gn) = ty.nullish()
                    && self.a.tagged_members(&w).is_some_and(|to| {
                        (gn.null && to.contains(&Ty::Null)) || (gn.undef && to.contains(&Ty::Undef))
                    })
                {
                    return self.convert_optional(rv, ty, repr, want, wr);
                }
                // An `unknown` read at a union naming a layout is not that:
                // the layout is in a described box there and under a tag of
                // its own in the union, so which member the cell holds is
                // asked, as it is of any `unknown` read at a type.
                if g == Ty::Unknown
                    && !self.guarded
                    && matches!(w, Ty::Sum(_))
                    && self.a.tagged_members(&w).is_some_and(|ms| ms.iter().any(crate::ty::read_from_unknown_by_conversion))
                {
                    let v = self.materialise(rv, ty, repr);
                    return self.unknown_as_sum(&v, want, wr).unwrap_or_else(|e| {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                    });
                }
                // A member that goes under another by conversion, a layout
                // into a view of it, is read out of its cell, converted, and
                // put under the member it becomes; a retag would have kept a
                // pointer the target's reader cannot follow.
                if let (Some(from), Some(to)) = (self.a.tagged_members(&g), self.a.tagged_members(&w))
                {
                    let boxed = std::cell::RefCell::default();
                    let assuming = std::cell::RefCell::default();
                    let widened = std::cell::RefCell::default();
                    let viewed = std::cell::RefCell::default();
                    let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: false };
                    if matches!((g.inner(), w.inner()), (Ty::Sum(_), Ty::Sum(_)))
                        && g.nullish() == w.nullish()
                        && relation.same_slot(g.inner(), w.inner())
                    {
                        return (rv, want.clone(), wr);
                    }
                    let shape_tagged = crate::ty::shape_tagged(&w, &to);
                    let array_unk = Ty::Array(Arc::new(Ty::Unknown));
                    let plan: Vec<(Ty, Option<Ty>)> = from
                        .iter()
                        .map(|m| {
                            // Boxed or widened on the way into `unknown`, `object`, or `{}`,
                            // as the relation has it.
                            if shape_tagged {
                                if *m == Ty::Undef && w == Ty::Unknown {
                                    return (m.clone(), Some(Ty::Unknown));
                                }
                                if *m != Ty::Described
                                    && crate::ty::unknown_member_for(m) == Some(Ty::Described)
                                    && (w == Ty::Unknown || to.contains(&Ty::Described))
                                {
                                    return (m.clone(), Some(w.clone()));
                                }
                                if to.contains(&array_unk)
                                    && (matches!(
                                        m,
                                        Ty::Array(e)
                                            if !crate::ty::describable(e)
                                                || crate::ty::told_where_widened(e)
                                                || (crate::rt::any_kind(e, false) == 9
                                                    && !self.is_described_id(e.inner()))
                                    ) || matches!(
                                        m,
                                        Ty::Tuple(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_)
                                    ))
                                {
                                    return (m.clone(), Some(array_unk.clone()));
                                }
                            }
                            let target = self.a.target;
                            let direct = to.contains(m)
                                || crate::ty::shape_tagged(&w, &to).then(|| crate::ty::unknown_member_for(m)).flatten().is_some_and(|u| to.contains(&u))
                                || to.iter().any(|y| {
                                    (m.assignable_to(y)
                                        || relation.same_slot(m, y)
                                        || matches!((m, y), (Ty::Fn(_), Ty::Fn(_)) if relation.compatible(m, y)))
                                        && self.discriminants_agree(m, y)
                                        && crate::ty::member_word_same(m, y, target)
                                });
                            let via = (!direct)
                                .then(|| {
                                    to.iter()
                                        .find(|y| self.discriminants_agree(m, y) && relation.member_converts(m, y))
                                        .or_else(|| {
                                            let view_rel = crate::relation::TypeRelation {
                                                a: self.a,
                                                boxed: &boxed,
                                                assuming: &assuming,
                                                widened: &widened,
                                                viewed: &viewed,
                                                no_views: false,
                                                type_level: false,
                                                js_erased: false,
                                            };
                                            to.iter().find(|y| {
                                                m != *y
                                                    && ((matches!(y.inner(), Ty::Iface(_))
                                                        && matches!(m.inner(), Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_)))
                                                        || (matches!(y.inner(), Ty::Shape(to_s) if !self.a.shapes[*to_s as usize].iface)
                                                            && matches!(m.inner(), Ty::Shape(_))))
                                                    && self.discriminants_agree(m, y)
                                                    && view_rel.narrowing_view(m, y)
                                            })
                                        })
                                        .cloned()
                                })
                                .flatten();
                            (m.clone(), via)
                        })
                        .collect();
                    let repack = match (self.a.tagged_slots(&g), self.a.tagged_slots(&w)) {
                        (Some(from), Some(to)) => from.iter().any(|(member, slot, _)| {
                            let target = to.iter().find(|(ty, _, _)| ty == member).or_else(|| {
                                crate::ty::shape_tagged(&w, &to.iter().map(|(ty, _, _)| ty.clone()).collect::<Vec<_>>())
                                    .then(|| crate::ty::unknown_member_for(member)).flatten()
                                    .and_then(|mapped| to.iter().find(|(ty, _, _)| *ty == mapped))
                            });
                            target.is_some_and(|(_, target_slot, _)| target_slot != slot)
                        }),
                        _ => false,
                    };
                    let desc_unbox = self.a.slot_of(&g, &Ty::Described).is_some()
                        && self.a.slot_of(&w, &Ty::Described).is_none()
                        && to.iter().any(crate::ty::boxable);
                    if repack
                        || plan.iter().any(|(_, via)| via.is_some())
                        || (desc_unbox && matches!(g, Ty::Sum(_)) && !self.guarded)
                    {
                        if ty.is_opt() {
                            return self.convert_optional(rv, ty, repr, want, wr);
                        }
                        let o = self.materialise(rv, ty.clone(), repr);
                        // A described box goes over as the word it is, under
                        // the target's tag for one (or narrowed out of the box
                        // when the target has boxable members but no described
                        // slot): read open in the switch below, it would be the
                        // value inside with no count of its own, boxed again on
                        // the other side.
                        let split = match (self.a.slot_of(&g, &Ty::Described), self.a.slot_of(&w, &Ty::Described)) {
                            (Some((_, from)), Some((_, to_tag))) => Some((from, Some(to_tag))),
                            (Some((_, from)), None)
                                if to.iter().any(crate::ty::boxable)
                                    && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some() =>
                            {
                                Some((from, None))
                            }
                            _ => None,
                        }
                        .map(|(from, to_tag)| {
                            let out = self.temp(want.clone(), wr);
                            let join = self.fresh();
                            let boxed = self.fresh();
                            let rest = self.fresh();
                            let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
                            let is = self.into_temp(
                                RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(from)))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            self.terminate(Term::If { cond: is, then: boxed, else_: rest });
                            self.start(boxed);
                            let moved = match to_tag {
                                Some(to_tag) => {
                                    if from == to_tag {
                                        RValue::Use(o.clone())
                                    } else {
                                        RValue::SumRetag { value: o.clone(), arms: vec![(from, to_tag)] }
                                    }
                                }
                                None => {
                                    let (_, unk_tag) = self
                                        .a
                                        .slot_of(&Ty::Unknown, &Ty::Described)
                                        .expect("checked above");
                                    let retagged = if from == unk_tag {
                                        RValue::Use(o.clone())
                                    } else {
                                        RValue::SumRetag { value: o.clone(), arms: vec![(from, unk_tag)] }
                                    };
                                    let as_unk = self.into_temp(retagged, Ty::Unknown, Repr::F64);
                                    self.unknown_as_sum(&as_unk, want, wr)
                                        .unwrap_or_else(|e| {
                                            self.record(e);
                                            (RValue::Use(zero_of(want, wr)), want.clone(), wr)
                                        })
                                        .0
                                }
                            };
                            self.emit(StmtKind::Assign(Place::Local(out), moved));
                            self.terminate(Term::Goto(join));
                            self.start(rest);
                            (out, join)
                        });
                        let out = self.dispatch_members(o, &ty, want.clone(), wr, self.span, |b, value, member| {
                            let target = plan.iter().find(|(m, _)| *m == member).and_then(|(_, via)| via.clone());
                            match target {
                                Some(y) => {
                                    let member = match member {
                                        Ty::ArrayMin(arr, _) => (*arr).clone(),
                                        Ty::OpenTuple(o) => o.array.clone(),
                                        other => other,
                                    };
                                    Ok(b.convert(RValue::Use(value), member, Repr::F64, &y, Repr::F64))
                                }
                                None => {
                                    let fits_opt = (member == Ty::Null && want.nullish().is_some_and(|n| n.null))
                                        || (member == Ty::Undef && want.nullish().is_some_and(|n| n.undef));
                                    if fits_opt || b.tagged_member_for(&w, &member).is_some() {
                                        Ok((RValue::Use(value), member, Repr::F64))
                                    } else {
                                        let fail = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                                        b.emit(StmtKind::Eval(fail));
                                        b.terminate(Term::Unreachable);
                                        let after = b.fresh();
                                        b.start(after);
                                        Ok((RValue::Use(zero_of(want, wr)), want.clone(), wr))
                                    }
                                }
                            }
                        });
                        let out = match out {
                            Ok(x) => x,
                            Err(e) => {
                                self.record(e);
                                (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                            }
                        };
                        let Some((local, join)) = split else { return out };
                        self.emit(StmtKind::Assign(Place::Local(local), out.0));
                        self.terminate(Term::Goto(join));
                        self.start(join);
                        return (RValue::Use(Operand::Copy(Place::Local(local))), want.clone(), wr);
                    }
                }
                // The member is the same and only the number naming it differs,
                // so this is a re-tag rather than a move. Where the two agree,
                // which is the same type twice, it is nothing.
                let (from, to) = (self.a.tagged_slots(&g), self.a.tagged_slots(&w));
                // A member the target does not name exactly may still have a
                // tag there by its shape: an `unknown`'s array member stands
                // for any array, so a `string[]` inside a sum lands on it and
                // the value is still the pointer it was.
                let arms: Vec<(u8, u8)> = match (from, to) {
                    (Some(f), Some(t)) => f
                        .iter()
                        .filter_map(|(m, ms, tag)| {
                            let by_shape = || {
                                crate::ty::shape_tagged(&w, &t.iter().map(|(n, _, _)| n.clone()).collect::<Vec<_>>())
                                    .then(|| crate::ty::unknown_member_for(m))
                                    .flatten()
                            };
                            // And a member the target names only wider: a
                            // `Buffer` under its `Uint8Array`, a `"x"` under
                            // its `string`. `member_widens` in the checker is
                            // the same question, and the slot is what makes
                            // both sound, so it is compared here too rather
                            // than assumed from the assignability.
                            let by_width = || {
                                let boxed = std::cell::RefCell::default();
                                let assuming = std::cell::RefCell::default();
                                let widened = std::cell::RefCell::default();
                                let viewed = std::cell::RefCell::default();
                                let relation = crate::relation::TypeRelation {
                                    a: self.a,
                                    boxed: &boxed,
                                    assuming: &assuming,
                                    widened: &widened,
                                    viewed: &viewed,
                                    no_views: true,
                                    type_level: false,
                                    js_erased: false,
                                };
                                t.iter().find(|(n, s, _)| {
                                    (m.assignable_to(n)
                                        || relation.same_slot(m, n)
                                        || matches!((m, n), (Ty::Fn(_), Ty::Fn(_)) if relation.compatible(m, n)))
                                        && s == ms
                                        && self.discriminants_agree(m, n)
                                        && crate::ty::member_word_same(m, n, self.a.target)
                                })
                            };
                            t.iter()
                                .find(|(n, _, _)| n == m)
                                .or_else(|| {
                                    by_shape().and_then(|u| t.iter().find(|(n, _, _)| *n == u))
                                })
                                .or_else(by_width)
                                .map(|(_, _, g2)| (*tag, *g2))
                        })
                        .filter(|(a, b)| a != b)
                        .collect(),
                    _ => Vec::new(),
                };
                if arms.is_empty() {
                    return (rv, want.clone(), wr);
                }
                if ty.is_opt() {
                    return self.convert_optional(rv, ty, repr, want, wr);
                }
                let o = self.materialise(rv, ty, repr);
                return (RValue::SumRetag { value: o, arms }, want.clone(), wr);
            }
            if tagged(&w) {
                // A value that may be absent stays absent: `undefined` is the
                // null pointer either side, and wrapping it would make a cell
                // holding nothing that every later read would follow.
                if ty.is_opt() && want.is_opt() {
                    return self.convert_optional(rv, ty, repr, want, wr);
                }
                // An option into a union that is not one, which is a union
                // naming `null` or `undefined` among its members. The absence
                // becomes that member and the value becomes whichever other
                // one it is, so the branch is the same one above and only the
                // arm for the absent side differs.
                if ty.is_opt() && !want.is_opt() {
                    return self.convert_optional(rv, ty, repr, want, wr);
                }
                // A class held at its base widened into a union that names one
                // or more subclasses of that base (e.g. `this: AbstractRenderer`
                // widened into `AbstractRenderer | WebGLRenderer | WebGPURenderer`):
                // test the subclasses deepest-first so a subclass instance gets
                // its own member tag rather than the base's tag, falling back to
                // the base/described member when none match.
                if let Ty::Class(base) = ty.inner()
                    && !ty.is_opt()
                    && let Some(members) = self.a.tagged_members(&w)
                    && let subs = members
                        .iter()
                        .filter(|m| matches!(m, Ty::Class(c) if c != base && crate::infer::Infer::derives_from(self.a, c, base)))
                        .cloned()
                        .collect::<Vec<_>>()
                    && !subs.is_empty()
                {
                    let base = base.clone();
                    let mut subs = subs;
                    let depth = |c: &Ty| match c {
                        Ty::Class(c) => self.a.class_order.iter().filter(|k| crate::infer::Infer::derives_from(self.a, c, k)).count(),
                        _ => 0,
                    };
                    subs.sort_by_key(|m| std::cmp::Reverse(depth(m)));
                    let o = self.materialise(rv, ty.clone(), repr);
                    let out = self.temp(want.clone(), wr);
                    let join = self.fresh();
                    for m in subs {
                        let Ty::Class(class) = &m else { continue };
                        let Some((slot, tag)) = self.a.slot_of(&w, &m) else { continue };
                        let is = self.into_temp(
                            RValue::IsInstance { value: o.clone(), base: base.clone(), class: class.clone() },
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (here, next) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: is, then: here, else_: next });
                        self.start(here);
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::SumNew { tag, slot, value: o.clone(), desc: None, on_stack: false }));
                        self.terminate(Term::Goto(join));
                        self.start(next);
                    }
                    if let Some(m) = self.tagged_member_for(&w, &g)
                        && let Some((slot, tag)) = self.a.slot_of(&w, &m)
                    {
                        let desc = (m == Ty::Described).then(|| ty.inner().clone());
                        let (rv, _, _) = if m == Ty::Described {
                            (RValue::SumNew { tag, slot, value: o, desc, on_stack: false }, want.clone(), wr)
                        } else {
                            let (cv, ct, cr) = self.convert(RValue::Use(o), ty, repr, &m, repr);
                            let co = self.materialise(cv, ct, cr);
                            (RValue::SumNew { tag, slot, value: co, desc: None, on_stack: false }, want.clone(), wr)
                        };
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                    } else {
                        // The test that narrowed it said it is one of them.
                        self.terminate(Term::Unreachable);
                    }
                    self.start(join);
                    return (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr);
                }
                // Widening puts the value in a cell and writes which member it
                // is. It goes to the member's own type first, so a `number`
                // held as an `i64` becomes the `double` every cell agrees on
                // and a `"--help"` becomes the `string` the type declares.
                if let Some(m) = self.tagged_member_for(&w, &g) {
                    let Some((slot, tag)) = self.a.slot_of(&w, &m) else {
                        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
                    };
                    // The described member is not a type of its own, so there
                    // is nothing to convert to: the value goes into the box as
                    // what it is and the box records that.
                    if m == Ty::Described {
                        let o = self.materialise(rv, ty.clone(), repr);
                        // A value whose type is the box is the box already,
                        // read with its tag off: it takes this sum's tag and
                        // is not boxed a second time, which is a box of a box
                        // no reader has an arm for.
                        if *ty.inner() == Ty::Described {
                            let slot = crate::ty::SumSlot::Ptr;
                            return (RValue::SumNew { tag, slot, value: o, desc: None, on_stack: false }, want.clone(), wr);
                        }
                        // A discriminated union holds one of its concrete
                        // shape/class variants (never the union wrapper itself):
                        // widen the runtime member so its concrete descriptor
                        // identity is preserved and inline objects stay zero-alloc.
                        if let Ty::Union(u) = ty.inner().clone() {
                            if *want.inner() == Ty::Unknown {
                                match self.union_to_unknown(u) {
                                    Ok(helper) => {
                                        let call = self.user_call(helper, vec![o], want.clone(), wr);
                                        return (call, want.clone(), wr);
                                    }
                                    Err(e) => {
                                        self.record(e);
                                        return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
                                    }
                                }
                            }
                            let out = self.dispatch_members(o, &ty, want.clone(), wr, self.span, |b, value, member| {
                                Ok(b.convert(RValue::Use(value), member, Repr::F64, want, wr))
                            });
                            return match out {
                                Ok(x) => x,
                                Err(e) => {
                                    self.record(e);
                                    (RValue::Use(zero_of(want, wr)), want.clone(), wr)
                                }
                            };
                        }
                        // Defense-in-depth: if a `Ty::Fn` pointer is ever null
                        // at runtime (e.g. an uninitialized optional/dynamic
                        // closure field), produce `undefined` (`Const::Undef`)
                        // instead of allocating a `{ desc_id: Ty::Fn, payload: NULL }`
                        // box that would crash `ts_function_property_query(NULL)`.
                        if matches!(ty.inner(), Ty::Fn(_)) {
                            let out = self.temp(want.clone(), wr);
                            let is_null = self.into_temp(
                                RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let (absent_bb, box_bb, join_bb) =
                                (self.fresh(), self.fresh(), self.fresh());
                            self.terminate(Term::If {
                                cond: is_null,
                                then: absent_bb,
                                else_: box_bb,
                            });
                            self.start(absent_bb);
                            self.emit(StmtKind::Assign(
                                Place::Local(out),
                                RValue::Use(Operand::Const(Const::Undef)),
                            ));
                            self.terminate(Term::Goto(join_bb));
                            self.start(box_bb);
                            let desc = Some(ty.inner().clone());
                            self.emit(StmtKind::Assign(
                                Place::Local(out),
                                RValue::SumNew { tag, slot, value: o, desc, on_stack: false },
                            ));
                            self.terminate(Term::Goto(join_bb));
                            self.start(join_bb);
                            return (
                                RValue::Use(Operand::Copy(Place::Local(out))),
                                want.clone(),
                                wr,
                            );
                        }
                        let desc = Some(ty.inner().clone());
                        return (RValue::SumNew { tag, slot, value: o, desc, on_stack: false }, want.clone(), wr);
                    }
                    // The boolean slot holds the singleton the value picks,
                    // so what goes in is the bit rather than the box a
                    // `boolean | undefined` arrives as: at the incoming
                    // representation the unboxing was skipped and every value
                    // picked `true`.
                    let mr = if m.is_num() {
                        Repr::F64
                    } else if m.is_bool() {
                        Repr::Int
                    } else {
                        repr
                    };
                    let (rv, ty, repr) = self.convert(rv, ty, repr, &m, mr);
                    let o = self.materialise(rv, ty, repr);
                    return (
                        RValue::SumNew { tag, slot, value: o, desc: None, on_stack: false },
                        want.clone(),
                        wr,
                    );
                }
                // No member to put it under, and handing the value through
                // untagged is the one thing that cannot be done: a sum keeps
                // the tag in the low three bits, so an untagged pointer reads
                // back as tag zero, which is the tag reserved for the values
                // that are not there. That is how `const t: [string, number] |
                // "x" = lit` answered `object` for a string, and how a
                // `Buffer` widened into `string | Uint8Array` leaked
                // sixty-seven bytes a turn: nothing released it, because
                // nothing knew what it was.
                //
                // So it stops here. The checker took the assignment through
                // some rule `tagged_member_for` does not have, and which rule
                // that was is the bug; saying so names the two types rather
                // than leaving a leak for `--sanitize` to find later.
                //
                // An `unknown` is the one sum a walk writes into without the
                // checker having seen it: `Object.values` of whatever an
                // `unknown` holds reads every described layout's properties
                // out as `unknown`s, one arm a layout, and a property of a
                // type nothing describes is an arm that cannot be written.
                // The program stops there by name if it ever reaches that
                // arm, the rest of the switch being fine, as a walk does for
                // a type it has no form for.
                if *want.inner() == Ty::Unknown
                    || self.graph.unit(self.file).program.source_type.is_javascript()
                {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
                }
                let (g, w) = (self.a.show(&ty), self.a.show(want));
                self.refuse(format!(
                    "a `{g}` has no member to go under in `{w}`, so this compiler \
                     cannot store it there; the two are assignable through a rule the \
                     builder does not share with the checker"
                ));
                let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
            }
            // Narrowing out of one. A tag test has already decided which member
            // is in the cell, so this is the load that reads it; where none
            // has, which is an `unknown` written where a type is wanted the
            // way `any` lets a program write it, the test is made here and
            // the program stops on the value that fails it, on the same
            // terms `x as T` does.
            //
            // In JS units (`strictNullChecks: false` `.d.ts` files), a
            // non-optional pointer field/parameter (e.g.
            // `renderGroup._parentCacheAsTextureRenderGroup = null`) may
            // legitimately receive `null` or `undefined` through `unknown`/sum;
            // pass the nullish sentinel straight through without trapping.
            if self.is_js_nullable_narrow()
                && !self.guarded
                && !want.is_opt()
                && want.is_ptr()
                && !matches!(
                    want,
                    Ty::Sum(_) | Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef | Ty::Void | Ty::Never | Ty::Module(_)
                )
            {
                let value = self.materialise(rv, ty.clone(), repr);
                let out = self.temp(want.clone(), wr);
                let (absent, present, join) = (self.fresh(), self.fresh(), self.fresh());
                let missing = self.is_nullish(value.clone(), &Ty::Unknown);
                self.terminate(Term::If { cond: missing, then: absent, else_: present });
                self.start(absent);
                let is_undef = self.is_undefined(value.clone(), &Ty::Unknown);
                let (is_u, is_n) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_undef, then: is_u, else_: is_n });
                self.start(is_u);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                self.terminate(Term::Goto(join));
                self.start(is_n);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Null))));
                self.terminate(Term::Goto(join));
                self.start(present);
                let prev = self.js_nullable_narrow.replace(false);
                let (cv, ct, cr) = self.convert(RValue::Use(value), ty, repr, want, wr);
                self.js_nullable_narrow = prev;
                let cv = self.materialise(cv, ct, cr);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(cv)));
                self.terminate(Term::Goto(join));
                self.start(join);
                return (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr);
            }
            if let Ty::Iface(shape) = want {
                let value = self.materialise(rv, ty, repr);
                return self.unbox_interface(value, &g, *shape, wr);
            }
            // A sum of things that are walked, where an `AsyncIterable` is
            // wanted: whichever member the value is goes in on its own
            // terms, a generator as it is and a stream as the walk over it.
            if let (Ty::Sum(_), Ty::AsyncGen(_)) = (&g, want)
                && self.a.tagged_members(&g).is_some_and(|members| {
                    members.iter().any(|m| matches!(m, Ty::ReadableStream(_)))
                        && members
                            .iter()
                            .all(|m| matches!(m, Ty::AsyncGen(_) | Ty::ReadableStream(_)))
                })
            {
                let value = self.materialise(rv, ty.clone(), repr);
                let walked = want.clone();
                let span = self.span;
                let read = self.dispatch_members(value, &g, walked.clone(), wr, span, |b, held, member| {
                    Ok(b.convert(RValue::Use(held), member, Repr::F64, &walked, wr))
                });
                return read.unwrap_or_else(|e| {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                });
            }
            // A sum of sync iterables where an `Iterable<T>` (`Ty::Gen`) is
            // wanted: dispatch each member through `convert` (generators as
            // themselves, arrays/sets/maps/strings/iterators wrapped in
            // `ts_gen_over_iter`).
            if let (Ty::Sum(_), Ty::Gen(..)) = (&g, want)
                && !ty.is_opt()
                && !self.guarded
                && self.a.tagged_members(&g).is_some_and(|members| {
                    let boxed = std::cell::RefCell::default();
                    let assuming = std::cell::RefCell::default();
                    let widened = std::cell::RefCell::default();
                    let viewed = std::cell::RefCell::default();
                    let relation = crate::relation::TypeRelation {
                        a: self.a,
                        boxed: &boxed,
                        assuming: &assuming,
                        widened: &widened,
                        viewed: &viewed,
                        no_views: true,
                        type_level: false,
                        js_erased: false,
                    };
                    !members.is_empty()
                        && members.iter().all(|m| {
                            matches!(
                                m,
                                Ty::Gen(..)
                                    | Ty::Array(_)
                                    | Ty::ArrayMin(..)
                                    | Ty::OpenTuple(_)
                                    | Ty::Tuple(_)
                                    | Ty::Set(_)
                                    | Ty::Map(..)
                                    | Ty::Iter(_)
                                    | Ty::Str
                                    | Ty::Shape(_)
                                    | Ty::Iface(_)
                                    | Ty::Class(_)
                            ) && relation.compatible(m, want)
                        })
                })
            {
                let value = self.materialise(rv, ty.clone(), repr);
                let walked = want.clone();
                let span = self.span;
                let read = self.dispatch_members(value, &g, walked.clone(), wr, span, |b, held, member| {
                    Ok(b.convert(RValue::Use(held), member, Repr::F64, &walked, wr))
                });
                return read.unwrap_or_else(|e| {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                });
            }
            // A value that is what a promise settles with on one path and a
            // promise of it on another, where the promise is wanted: the
            // promise as it is, and the value settled into one. Only a
            // handler's answer is asked for this, the checker having made
            // such a handler answer the promise: `infer::adopting_handler`.
            if let (Ty::Sum(_), Ty::Promise(settled)) = (&g, want)
                && self.a.tagged_members(&g).is_some_and(|members| {
                    members.iter().any(|m| matches!(m, Ty::Promise(_)))
                        && members.iter().all(|m| {
                            matches!(m, Ty::Promise(_))
                                || self.asserted(m, settled) == Some(crate::relation::Asserted::Widened)
                        })
                })
            {
                let value = self.materialise(rv, ty.clone(), repr);
                let (promise, settled) = (want.clone(), (**settled).clone());
                let span = self.span;
                let read = self.dispatch_members(value, &g, promise.clone(), wr, span, |b, held, member| {
                    if matches!(member, Ty::Promise(_)) {
                        return Ok(b.convert(RValue::Use(held), member, Repr::F64, &promise, wr));
                    }
                    let repr = Repr::F64;
                    let (rv, t, r) = b.convert(RValue::Use(held), member, Repr::F64, &settled, repr);
                    let v = b.materialise(rv, t.clone(), r);
                    let made = b.resolved_promise(v, t, r, promise.clone(), wr);
                    Ok((made, promise.clone(), wr))
                });
                return read.unwrap_or_else(|e| {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                });
            }
            // A sum of array/tuple variants (such as `never[] | [T, ...T[]]`)
            // converted into an array: switch on the sum tag and convert each
            // member individually so empty `never[]` adopts the target element
            // ops and tuples/open tuples lower cleanly.
            if matches!(g, Ty::Sum(_))
                && !want.is_opt()
                && let Some(we) = seq_elem(want.inner())
                && self.a.tagged_members(&g).is_some_and(|members| {
                    let is_seq = |m: &Ty| {
                        matches!(
                            m,
                            Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::Tuple(_)
                        )
                    };
                    !members.is_empty()
                        && (members.iter().all(is_seq)
                            || members.iter().filter(|m| is_seq(m)).count() >= 2)
                })
            {
                let value = self.materialise(rv, ty.clone(), repr);
                let target = want.clone();
                let span = self.span;
                let read = self.dispatch_members(value, &g, target.clone(), wr, span, |b, held, member| {
                    let fits = match &member {
                        Ty::Array(e) if **e == Ty::Never => true,
                        Ty::Tuple(items) => items.iter().all(|it| {
                            *it == Ty::Never
                                || b.related(it, &we)
                                || b.comparable(it, &we)
                                || matches!(we.inner(), Ty::Unknown | Ty::Any)
                        }),
                        other => seq_elem(other).is_some_and(|me| {
                            me == we
                                || b.same_array_repr(&me, &we)
                                || b.related(&me, &we)
                                || b.comparable(&me, &we)
                                || matches!(we.inner(), Ty::Unknown | Ty::Any)
                                || matches!(me.inner(), Ty::Unknown | Ty::Any)
                        }),
                    };
                    if fits {
                        Ok(b.convert(RValue::Use(held), member, Repr::F64, &target, wr))
                    } else {
                        let fail = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(fail));
                        b.terminate(Term::Unreachable);
                        let after = b.fresh();
                        b.start(after);
                        Ok((RValue::Use(zero_of(&target, wr)), target.clone(), wr))
                    }
                });
                return read.unwrap_or_else(|e| {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                });
            }
            // An `object` (or any sum carrying a described box) where a layout
            // or record is wanted is a record or a box of some other layout or
            // class, read as an `unknown` holding one is: a property at a time,
            // each asked what it is.
            if let (Ty::Sum(_), Ty::Shape(_) | Ty::Dict(_)) = (&g, want.inner())
                && !self.guarded
                && !ty.is_opt()
                && self.a.tagged_members(&g).is_some_and(|members| {
                    crate::api::object::open_object(&members)
                        || (matches!(want.inner(), Ty::Shape(_))
                            && members.contains(&Ty::Described)
                            && !members.contains(want.inner()))
                })
            {
                let (urv, ut, ur) = self.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                let u = self.materialise(urv, ut, ur);
                if let Some(adapted) = self.unknown_as(&u, want, wr) {
                    return adapted.unwrap_or_else(|e| {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                    });
                }
                let got = self.tagged_member_read(&Ty::Unknown, want.inner(), u, wr);
                return (RValue::Use(got), want.clone(), wr);
            }
            let rv = if g == Ty::Unknown && !self.guarded {
                let v = self.materialise(rv, ty.clone(), repr);
                if let Some(adapted) = self.unknown_as(&v, want, wr) {
                    return adapted.unwrap_or_else(|e| {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                    });
                }
                if !self.narrowing_proved(&ty, want) {
                    self.narrow_guard(&v, &ty, want);
                    return self.convert_unguarded(RValue::Use(v), ty, repr, want, wr);
                }
                RValue::Use(v)
            } else {
                rv
            };
            //
            // A described box is read at the type the test named rather than
            // at a member's: `instanceof Error` proved the class, and the
            // seventh member stands for every type rather than for one. The
            // same holds for `object`, whose box is the only member a class or
            // a `Date` ever goes into.
            let boxes = self
                .a
                .tagged_members(&g)
                .is_some_and(|ms| crate::ty::shape_tagged(&g, &ms));
            if boxes && crate::ty::boxable(want.inner()) {
                let o = self.materialise(rv, ty, repr);
                if let Ty::Fn(signature) = want {
                    return self.unbox_function(o, &g, signature, wr);
                }
                let got = self.tagged_member_read(&g, want.inner(), o, wr);
                if !want.is_opt() && matches!(want.inner(), Ty::Map(..) | Ty::Set(_)) {
                    self.adopt_empty_collection(&got, want);
                }
                return (RValue::Use(got), want.clone(), wr);
            }
            // A sum carrying multiple distinct function variants (e.g. dual
            // APIs like `Effect.provideService` returning `Effect | FnA | FnB`)
            // narrowed to a single `Fn`: switch on the sum tag and convert
            // every `Fn` variant instead of picking only the first one.
            if matches!((&g, want.inner()), (Ty::Sum(_), Ty::Fn(_)))
                && !ty.is_opt()
                && !want.is_opt()
                && self
                    .a
                    .tagged_members(&g)
                    .is_some_and(|ms| ms.iter().filter(|m| matches!(m, Ty::Fn(_))).count() >= 2)
            {
                let o = self.materialise(rv, ty, repr);
                let target = want.clone();
                let span = self.span;
                let read = self.dispatch_members(o, &g, target.clone(), wr, span, |b, held, member| {
                    if matches!(member, Ty::Fn(_)) {
                        Ok(b.convert(RValue::Use(held), member, Repr::F64, &target, wr))
                    } else {
                        let fail = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(fail));
                        b.terminate(Term::Unreachable);
                        let after = b.fresh();
                        b.start(after);
                        Ok((RValue::Use(zero_of(&target, wr)), target.clone(), wr))
                    }
                });
                return read.unwrap_or_else(|e| {
                    self.record(e);
                    (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                });
            }
            if let Some(m) = self
                .tagged_member_for(&g, want.inner())
                .or_else(|| self.tagged_member_narrow(&g, want.inner()))
                && m != g
                && m != ty
            {
                let mr = if m.is_num() { Repr::F64 } else { wr };
                let o = self.materialise(rv, ty, repr);
                let got = self.tagged_member_read(&g, &m, o, mr);
                return self.convert(RValue::Use(got), m, mr, want, wr);
            }
            // In JS units, `sizeOrBuffer instanceof Uint8Array` narrows
            // `number | ArrayBuffer | SharedArrayBuffer` to `Uint8Array`, which
            // shares the pointer slot with `ArrayBuffer`.
            if matches!(want.inner(), Ty::TypedArray(_))
                && let Some(m) = self.a.tagged_members(&g).and_then(|ms| {
                    ms.into_iter().find(|m| matches!(m, Ty::ArrayBuffer | Ty::SharedArrayBuffer))
                })
            {
                let o = self.materialise(rv, ty, repr);
                let got = self.tagged_member_read(&g, &m, o, wr);
                return (RValue::Use(got), want.clone(), wr);
            }
            // In JS units, narrowing a sum to an interface/shape that fits one
            // of its object members (e.g. `EnsurePrecisionOptions` out of a
            // union containing a compatible shape) reads that member and converts.
            if matches!(want.inner(), Ty::Shape(_) | Ty::Iface(_))
                && let Some(ms) = self.a.tagged_members(&g)
                && let Some(m) = ms
                    .into_iter()
                    .find(|m| matches!(m, Ty::Shape(_) | Ty::Iface(_)) && *m != g && *m != ty)
            {
                let o = self.materialise(rv, ty, repr);
                let got = self.tagged_member_read(&g, &m, o, Repr::F64);
                return self.convert(RValue::Use(got), m, Repr::F64, want, wr);
            }
            // A sum of classes read as a class every one of them derives
            // from: whichever member the tag says is there, as that base.
            if let Ty::Class(base) = want.inner()
                && let Some(members) = self.a.tagged_members(&g)
                && !members.is_empty()
                && members.iter().all(|m| matches!(m, Ty::Class(c) if crate::infer::Infer::derives_from(self.a, c, base)))
                && !ty.is_opt()
            {
                let o = self.materialise(rv, ty, repr);
                let span = self.span;
                return self
                    .dispatch_members(o, &g, want.clone(), wr, span, |_, value, member| Ok((RValue::Use(value), member, Repr::F64)))
                    .unwrap_or_else(|e| {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                    });
            }
            // A sum whose members are all arms or sub-unions of a discriminated
            // union: dispatch each member and convert it into the target union.
            if let Ty::Union(_) = want.inner()
                && !ty.is_opt()
                && let Some(members) = self.a.tagged_members(&g)
                && !members.is_empty()
                && members.iter().all(|m| matches!(m, Ty::Shape(_) | Ty::Class(_) | Ty::Union(_)))
            {
                let o = self.materialise(rv, ty, repr);
                let target = want.clone();
                let span = self.span;
                return self
                    .dispatch_members(o, &g, target.clone(), wr, span, |b, value, member| {
                        Ok(b.convert(RValue::Use(value), member, Repr::F64, &target, wr))
                    })
                    .unwrap_or_else(|e| {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr)
                    });
            }
            // The mirror of the widening above, and wrong in the other
            // direction: what would go through here is the cell rather than
            // what is in it, so the caller reads a tagged pointer as the type
            // the narrowing named. A wrong value rather than a leak, and the
            // same missing rule underneath.
            let (g, w) = (self.a.show(&ty), self.a.show(want));
            self.refuse(format!(
                "a `{w}` cannot be read out of `{g}`: this compiler has no member \
                 of it to take the value from"
            ));
            return (RValue::Use(Operand::Const(Const::Undef)), want.clone(), wr);
        }
        // A value with the methods a structural type names becomes a witness:
        // the value itself and the table of those methods bound to it. The
        // layout is not the value's, so nothing here is a retyping; what the
        // witness keeps is the value, which is why comparing two of them is
        // comparing what crossed in.
        if let Ty::Iface(i) = want.inner()
            && !matches!(ty.inner(), Ty::Undef | Ty::Null | Ty::Never)
            && !matches!(ty.inner(), Ty::Iface(j) if j == i)
        {
            if !ty.is_ptr() && !matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_)) {
                let (urv, ut, ur) = self.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                return self.witness(urv, ut, ur, *i, want, wr);
            }
            // A base class pointer (e.g. `AbstractBatchableGraphics`) viewed
            // through an interface (`PipeBatchable`) whose members are only
            // implemented on concrete subclasses (`BatchableGraphics`): check
            // `IsInstance` deepest-first so the witness binds to the concrete
            // subclass's own layout and methods.
            if let Ty::Class(base) = ty.inner()
                && !ty.is_opt()
                && !self.class_directly_fits_js_view(&ty, *i)
            {
                let mut subs: Vec<String> = self
                    .a
                    .class_order
                    .iter()
                    .filter(|k| {
                        k.as_str() != base.as_str()
                            && !self.a.unbuilt_classes.contains(*k)
                            && crate::infer::Infer::derives_from(self.a, k, base)
                            && self.class_directly_fits_js_view(&Ty::Class((*k).clone()), *i)
                    })
                    .cloned()
                    .collect();
                if !subs.is_empty() {
                    let depth = |c: &String| {
                        self.a
                            .class_order
                            .iter()
                            .filter(|k| crate::infer::Infer::derives_from(self.a, c, k))
                            .count()
                    };
                    subs.sort_by_key(|c| std::cmp::Reverse(depth(c)));
                    let base = base.clone();
                    let o = self.materialise(rv, ty.clone(), repr);
                    let out = self.temp(want.clone(), wr);
                    let join = self.fresh();
                    for sub in subs {
                        let is = self.into_temp(
                            RValue::IsInstance {
                                value: o.clone(),
                                base: base.clone(),
                                class: sub.clone(),
                            },
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (here, next) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: is, then: here, else_: next });
                        self.start(here);
                        let (wv, _, _) =
                            self.witness(RValue::Use(o.clone()), Ty::Class(sub), repr, *i, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), wv));
                        self.terminate(Term::Goto(join));
                        self.start(next);
                    }
                    let (wv, _, _) = self.witness(RValue::Use(o), ty, repr, *i, want, wr);
                    self.emit(StmtKind::Assign(Place::Local(out), wv));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr);
                }
            }
            return self.witness(rv, ty, repr, *i, want, wr);
        }
        match (want, &ty) {
            // Fields are laid out base first, so a `Derived*` is a valid
            // `Base*` and, once a test has proved which it is, back again.
            // A laid-out object where a record is wanted. The checker allows
            // it and says why: the layout is thrown away by the conversion, so
            // what it checked was the field types and nothing about offsets.
            // Nothing built the conversion, so the shape pointer was handed to
            // `ts_map_slot` and read as a map, which is a segfault at the first
            // index: `const t = { a: "x" }; const r: Record<string, string> = t`
            // is the two-line shape. A literal written straight into the
            // annotation never came here, `object_lit` seeing the record hint
            // and building a map to begin with, which is why this went unseen.
            //
            // A copy rather than a view, which is what "the layout is thrown
            // away" means and what the fixed set of offsets leaves possible.
            // A property the layout does not declare is copied with the
            // rest where the value has one, and one it does is read at its
            // own offset either way.
            // An array, a `Set`, a `Map`, a string or a builtin's iterator
            // where an `Iterable<T>` is declared: a generator stepping the
            // value's own cursor, so the walk sees what the collection holds
            // as it goes.
            (
                Ty::Gen(..),
                Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::Set(_) | Ty::Map(..) | Ty::Iter(_) | Ty::Str,
            ) => {
                let source = self.materialise(rv, ty.clone(), repr);
                let (cursor, elem, from_array) = match ty.inner() {
                    Ty::Array(e) => (
                        self.rt_call("ts_iter_new", vec![source], Ty::Iter(Arc::clone(e)), Repr::F64),
                        (**e).clone(),
                        true,
                    ),
                    Ty::ArrayMin(arr, _) => match arr.inner() {
                        Ty::Array(e) => (
                            self.rt_call("ts_iter_new", vec![source], Ty::Iter(Arc::clone(e)), Repr::F64),
                            (**e).clone(),
                            true,
                        ),
                        _ => unreachable!("`ArrayMin` wraps an array"),
                    },
                    Ty::OpenTuple(o) => match o.array.inner() {
                        Ty::Array(e) => (
                            self.rt_call("ts_iter_new", vec![source], Ty::Iter(Arc::clone(e)), Repr::F64),
                            (**e).clone(),
                            true,
                        ),
                        _ => unreachable!("`OpenTuple` carries an array"),
                    },
                    Ty::Str => {
                        let points = self.rt_call("ts_str_chars", vec![source], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                        let points = self.materialise(points, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                        (self.rt_call("ts_iter_new", vec![points], Ty::Iter(Arc::new(Ty::Str)), Repr::F64), Ty::Str, false)
                    }
                    Ty::Iter(e) => (RValue::Use(source), (**e).clone(), false),
                    collection => {
                        use crate::build::lower::collection::Walk;
                        let walk = if matches!(collection, Ty::Map(..)) { Walk::Entries } else { Walk::Values };
                        match self.map_view_iterator(source, &ty, walk, self.span) {
                            Ok((rv, out)) => match out.inner().clone() {
                                Ty::Iter(e) => (rv, Arc::unwrap_or_clone(e), false),
                                _ => unreachable!("a table's cursor is an iterator"),
                            },
                            Err(e) => {
                                self.record(e);
                                return (RValue::Use(Operand::Const(Const::Undef)), want.clone(), Repr::F64);
                            }
                        }
                    }
                };
                let cursor = self.materialise(cursor, Ty::Iter(Arc::new(elem.clone())), Repr::F64);
                let widen = elem.is_num() && self.elem_r(&elem) == Repr::Int && from_array;
                let walked = self.rt_call(
                    "ts_gen_over_iter",
                    vec![cursor, Operand::Const(Const::ValueOps(elem)), Operand::Const(Const::Int(i64::from(widen)))],
                    want.clone(),
                    Repr::F64,
                );
                (walked, want.clone(), Repr::F64)
            }
            // A custom structural `Iterable<T>` or `Iterator<T>` where a
            // generator (`Ty::Gen`) is expected: emit a lazy wrapper generator
            // that calls `[Symbol.iterator]()` (if present) and steps `next()`.
            (Ty::Gen(..), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)) => {
                let source = self.materialise(rv, ty.clone(), repr);
                let has_iter = self.a.iterator_of(&ty).is_some();
                match self.sync_protocol_generator(&ty, want, has_iter, self.span) {
                    Ok(start) => {
                        let rv = self.call_with(Callee::Static(start), vec![source], want.clone(), Repr::F64);
                        (rv, want.clone(), Repr::F64)
                    }
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), Repr::F64)
                    }
                }
            }
            // A stateless compiled pattern literal (`Ty::Regex`, held as an
            // interned `"/source/flags"` string) where a `RegExp` object is
            // expected: use the compiled matcher when known, or construct via
            // `ts_regexp_new`.
            (Ty::RegExp, Ty::Regex) => {
                if let RValue::Use(Operand::Const(Const::Str(idx))) = &rv {
                    let text = self.strings[*idx as usize].clone();
                    if let Some(rest) = text.strip_prefix('/')
                        && let Some((src, flags)) = rest.rsplit_once('/')
                    {
                        if let Some(i) = self
                            .a
                            .regexes
                            .iter()
                            .position(|re| re.source == src && re.flags.text() == flags)
                        {
                            return self.compiled_regexp(i as u32);
                        }
                        let pat = self.intern(src);
                        let flg = self.intern(flags);
                        let made = self.rt_call(
                            "ts_regexp_new",
                            vec![Operand::Const(Const::Str(pat)), Operand::Const(Const::Str(flg))],
                            Ty::RegExp,
                            Repr::F64,
                        );
                        return (made, Ty::RegExp, Repr::F64);
                    }
                }
                let s = self.materialise(rv, Ty::Regex, repr);
                let slash_str = self.intern("/");
                let slash_i = self.rt_call(
                    "ts_str_last_index_of",
                    vec![
                        s.clone(),
                        Operand::Const(Const::Str(slash_str)),
                        Operand::Const(Const::F64(f64::NAN.to_bits())),
                    ],
                    Ty::Num,
                    Repr::Int,
                );
                let slash_i = self.into_temp(slash_i, Ty::Num, Repr::Int);
                let slash_f = self.into_temp(
                    RValue::Cast { op: CastOp::IntToF64, val: slash_i },
                    Ty::Num,
                    Repr::F64,
                );
                let after_slash = self.into_temp(
                    RValue::Binary(BinOp::Add, slash_f.clone(), Operand::Const(Const::F64(1.0f64.to_bits()))),
                    Ty::Num,
                    Repr::F64,
                );
                let pat = self.rt_call(
                    "ts_str_slice",
                    vec![
                        s.clone(),
                        Operand::Const(Const::F64(1.0f64.to_bits())),
                        slash_f,
                        Operand::Const(Const::Int(1)),
                    ],
                    Ty::Str,
                    Repr::F64,
                );
                let pat = self.into_temp(pat, Ty::Str, Repr::F64);
                let flags = self.rt_call(
                    "ts_str_slice",
                    vec![
                        s,
                        after_slash,
                        Operand::Const(Const::F64(0.0f64.to_bits())),
                        Operand::Const(Const::Int(0)),
                    ],
                    Ty::Str,
                    Repr::F64,
                );
                let flags = self.into_temp(flags, Ty::Str, Repr::F64);
                let made = self.rt_call("ts_regexp_new", vec![pat, flags], Ty::RegExp, Repr::F64);
                (made, Ty::RegExp, Repr::F64)
            }
            // A stream where an `AsyncIterable` is wanted: an async generator
            // whose step is the stream's own read, so the loop over it is the
            // loop over the stream.
            (Ty::AsyncGen(_), Ty::ReadableStream(_)) => {
                let helper = "ts_stream_values";
                let stream = self.materialise(rv, ty.clone(), repr);
                let walked = self.rt_call(helper, vec![stream], want.clone(), Repr::F64);
                (walked, want.clone(), Repr::F64)
            }
            // An object that iterates itself where an `AsyncIterable<T>` is
            // wanted: the generator its own method answers, or one over the
            // class iterator that method answers, `Builder::protocol_generator`.
            (Ty::AsyncGen(y), Ty::Class(class))
                if self.a.iterator_method(class, true).is_some_and(|(sig, _)| {
                    matches!(sig.call_result().inner(), Ty::AsyncGen(_) | Ty::Class(_))
                }) =>
            {
                let (y, class) = ((**y).clone(), class.clone());
                let object = self.materialise(rv, ty.clone(), repr);
                let answered = self.a.iterator_method(&class, true).map(|(sig, _)| sig.call_result());
                if let Some(Ty::AsyncGen(_)) = answered.as_ref().map(Ty::inner)
                    && let Ok(Some((walked, _, out))) = self.iteration_method(&object, &class, true)
                {
                    return self.convert(RValue::Use(walked), out, Repr::F64, want, wr);
                }
                match self.protocol_generator(&class, &y) {
                    Ok(start) => {
                        let rv = self.call_with(Callee::Static(start), vec![object], want.clone(), Repr::F64);
                        (rv, want.clone(), Repr::F64)
                    }
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), Repr::F64)
                    }
                }
            }
            // A custom structural `AsyncIterable<T>` or `AsyncIterator<T>`
            // (shape, interface, or class without a class-returning
            // `[Symbol.asyncIterator]()`): emit a lazy async wrapper generator
            // that calls `[Symbol.asyncIterator]()` (if present) and steps
            // `next()`, awaiting promises when returned.
            (Ty::AsyncGen(_), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)) => {
                let source = self.materialise(rv, ty.clone(), repr);
                let has_async_iter = self.a.async_iterator_of(&ty).is_some();
                match self.async_protocol_generator(&ty, want, has_async_iter, self.span) {
                    Ok(start) => {
                        let rv = self.call_with(Callee::Static(start), vec![source], want.clone(), Repr::F64);
                        (rv, want.clone(), Repr::F64)
                    }
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(Operand::Const(Const::Undef)), want.clone(), Repr::F64)
                    }
                }
            }
            // An instance as the record of its own enumerable fields, which
            // is what node's `Object.entries` and a spread of one see: a fresh
            // table, base class first, and an error's attached property only
            // where something set it. Without this arm the instance's pointer
            // went over as the table's and the first walk over it read rubbish.
            (Ty::Dict(v), Ty::Class(class)) if crate::infer::Infer::native_of(self.a, class).is_none() => {
                let (vty, class) = ((**v).clone(), class.clone());
                let src = self.materialise(rv, ty.clone(), repr);
                let made = self.dict_new(&vty, want.clone());
                let d = self.into_temp(made, want.clone(), Repr::F64);
                let base = Ty::Class(class.clone());
                for field in self.a.enumerable_fields(&base).unwrap_or_default() {
                    let read = match self.named_field_value(&src, &base, &field.name, self.span) {
                        Ok(Some(read)) => read,
                        Ok(None) => continue,
                        Err(e) => {
                            self.record(e);
                            continue;
                        }
                    };
                    let (frv, ft, fr) = read;
                    let (cv, ct, cr) = self.convert(frv, ft, fr, &vty, Repr::F64);
                    let value = self.materialise(cv, ct, cr);
                    let key = Operand::Const(Const::Str(self.intern(&field.name)));
                    if self.a.attached_error_property(&class, &field.name) {
                        let (bv, bt, br) = self.convert(RValue::Use(value.clone()), vty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                        let boxed = self.materialise(bv, bt, br);
                        let set = self.into_temp(RValue::Binary(BinOp::Ne, boxed, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                        let (store, skip) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: set, then: store, else_: skip });
                        self.start(store);
                        self.dict_set(d.clone(), key, value);
                        self.terminate(Term::Goto(skip));
                        self.start(skip);
                    } else {
                        self.dict_set(d.clone(), key, value);
                    }
                }
                if crate::infer::class_rest_slot(self.a, &class).is_some()
                    && let Ok(rest) = self.class_rest_of(&src, &class)
                {
                    let has = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (walk, done) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: has, then: walk, else_: done });
                    self.start(walk);
                    let record_ty = crate::infer::rest_ty().inner().clone();
                    let (rrv, _, _) = self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record_ty, Repr::F64);
                    let rdict = self.into_temp(rrv, record_ty, Repr::F64);
                    if matches!(vty, Ty::Unknown | Ty::Any) {
                        let ext = self.rt_call("ts_map_extend", vec![d.clone(), rdict], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(ext));
                    } else {
                        let names = Ty::Array(Arc::new(Ty::Str));
                        let extra = self.rt_call("ts_record_keys", vec![rdict.clone()], names.clone(), Repr::F64);
                        let extra = self.into_temp(extra, names, Repr::F64);
                        let ebase = extra.local().expect("extra keys local");
                        let _ = self.each_index(&extra, |b, index| {
                            let key = b.into_temp(
                                RValue::Load(Place::Index { base: ebase, index: Box::new(index) }),
                                Ty::Str,
                                Repr::F64,
                            );
                            let raw = b.record_value(rdict.clone(), key.clone());
                            let val = b.into_temp(raw, Ty::Unknown, Repr::F64);
                            let held = match b.narrowed_slot(RValue::Use(val), &vty, Repr::F64) {
                                Ok(h) => h,
                                Err(e) => {
                                    b.record(e);
                                    zero_of(&vty, Repr::F64)
                                }
                            };
                            b.dict_set(d.clone(), key, held);
                            Ok(())
                        });
                    }
                    self.terminate(Term::Goto(done));
                    self.start(done);
                }
                (RValue::Use(d), want.clone(), Repr::F64)
            }
            (Ty::Shape(to), Ty::Shape(from))
                if to != from
                    && !self.a.same_shape_layout(*from, *to)
                    && !self.a.widened.get(to).is_some_and(|w| w.contains(from))
                    && !self.a.shapes[*to as usize].iface =>
            {
                let (from, to) = (*from, *to);
                let src = self.materialise(rv, ty.clone(), repr);
                match self.object_shape(&src, &Ty::Shape(from), to) {
                    Ok(built) => (RValue::Use(built), want.clone(), wr),
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(zero_of(want, wr)), want.clone(), wr)
                    }
                }
            }
            (Ty::Dict(_), Ty::Indexed { object, .. }) => {
                self.convert(rv, (**object).clone(), repr, want, wr)
            }
            (Ty::Dict(v), Ty::Fn(sig)) if matches!(**v, Ty::Unknown | Ty::Any) => {
                let vty = (**v).clone();
                let sig_props = sig.properties;
                let ctor_class = crate::infer::class_constructed(sig);
                let src = self.materialise(rv, ty.clone(), repr);
                let made = self.dict_new(&vty, want.clone());
                let d = self.into_temp(made, want.clone(), Repr::F64);
                let names_ty = Ty::Array(Arc::new(Ty::Str));
                let dyn_keys = self.rt_call(
                    "ts_function_property_keys",
                    vec![src.clone()],
                    names_ty.clone(),
                    Repr::F64,
                );
                let dyn_keys = self.into_temp(dyn_keys, names_ty, Repr::F64);
                let base = dyn_keys.local().expect("a temporary is a local");
                let _ = self.each_index(&dyn_keys, |b, index| {
                    let key = b.into_temp(
                        RValue::Load(Place::Index { base, index: Box::new(index) }),
                        Ty::Str,
                        Repr::F64,
                    );
                    let val = b.rt_call(
                        "ts_function_property_get",
                        vec![src.clone(), key.clone(), Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let val = b.into_temp(val, Ty::Unknown, Repr::F64);
                    b.dict_set(d.clone(), key, val);
                    Ok(())
                });
                if let Some(class) = ctor_class {
                    let static_names: Vec<String> = self
                        .a
                        .classes
                        .get(&class)
                        .map(|info| {
                            info.statics
                                .iter()
                                .filter(|f| !f.name.starts_with('#') && !f.name.starts_with("@@"))
                                .map(|f| f.name.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    let of = super::statics::Statics::Value(src.clone(), class);
                    for name in static_names {
                        match self.static_get(&of, &name, Some((Ty::Unknown, Repr::F64)), self.span) {
                            Ok(Some((val_rv, val_ty, val_repr))) => {
                                let (cv, ct, cr) =
                                    self.convert(val_rv, val_ty, val_repr, &Ty::Unknown, Repr::F64);
                                let val = self.materialise(cv, ct, cr);
                                let key = Operand::Const(Const::Str(self.intern(&name)));
                                self.dict_set(d.clone(), key, val);
                            }
                            Ok(None) => {}
                            Err(e) => self.record(e),
                        }
                    }
                }
                if let Some(props) = sig_props {
                    let field_names: Vec<String> = self.a.shapes[props as usize]
                        .fields
                        .iter()
                        .filter(|f| !f.name.starts_with('#') && !f.name.starts_with("@@"))
                        .map(|f| f.name.clone())
                        .collect();
                    for name in field_names {
                        let key = Operand::Const(Const::Str(self.intern(&name)));
                        let in_dict = self.rt_call(
                            "ts_map_has_str",
                            vec![d.clone(), key.clone()],
                            Ty::Num,
                            Repr::Int,
                        );
                        let in_dict = self.into_temp(in_dict, Ty::Num, Repr::Int);
                        let missing = self.into_temp(
                            RValue::Binary(BinOp::Eq, in_dict, Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (check_fn, skip) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: missing, then: check_fn, else_: skip });
                        self.start(check_fn);
                        let has_prop = self.rt_call(
                            "ts_function_property_query",
                            vec![src.clone(), key.clone()],
                            Ty::Num,
                            Repr::Int,
                        );
                        let has_prop = self.into_temp(has_prop, Ty::Num, Repr::Int);
                        let present = self.into_temp(
                            RValue::Binary(BinOp::Ne, has_prop, Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let copy_prop = self.fresh();
                        self.terminate(Term::If { cond: present, then: copy_prop, else_: skip });
                        self.start(copy_prop);
                        let val = self.rt_call(
                            "ts_function_property_get",
                            vec![src.clone(), key.clone(), Operand::Const(Const::Int(1))],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let val = self.into_temp(val, Ty::Unknown, Repr::F64);
                        self.dict_set(d.clone(), key, val);
                        self.terminate(Term::Goto(skip));
                        self.start(skip);
                    }
                }
                (RValue::Use(d), want.clone(), Repr::F64)
            }
            (Ty::Dict(v), Ty::Iface(view)) => {
                let vty = (**v).clone();
                let view = *view;
                let src = self.materialise(rv, ty.clone(), repr);
                let d = {
                    let rv = self.dict_new(&vty, want.clone());
                    self.into_temp(rv, want.clone(), Repr::F64)
                };
                let names = self.view_keys(src.clone(), view);
                let names = self.into_temp(names, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                let base = names.local().expect("a temporary is a local");
                let _ = self.each_index(&names, |b, index| {
                    let key = b.into_temp(
                        RValue::Load(Place::Index { base, index: Box::new(index) }),
                        Ty::Str,
                        Repr::F64,
                    );
                    let value = b.view_index_get(src.clone(), view, key.clone());
                    let value = b.into_temp(value, Ty::Unknown, Repr::F64);
                    let held = if matches!(vty, Ty::Unknown | Ty::Any) {
                        value
                    } else {
                        match b.narrowed_slot(RValue::Use(value), &vty, Repr::F64) {
                            Ok(h) => h,
                            Err(e) => {
                                b.record(e);
                                zero_of(&vty, Repr::F64)
                            }
                        }
                    };
                    b.dict_set(d.clone(), key, held);
                    Ok(())
                });
                (RValue::Use(d), want.clone(), Repr::F64)
            }
            (Ty::Dict(v), Ty::Shape(i)) => {
                let vty = (**v).clone();
                let src = self.materialise(rv, ty.clone(), repr);
                let d = {
                    let rv = self.dict_new(&vty, want.clone());
                    self.into_temp(rv, want.clone(), Repr::F64)
                };
                // Every property the value has, at the layout it was made at,
                // in the order it defined them, which is the record's order
                // from then on.
                let slot = *i;
                if matches!(vty.inner(), Ty::Unknown | Ty::Any)
                    && self.a.widened.get(&slot).is_some_and(|ws| ws.iter().any(|w| *w != slot))
                {
                    if let Err(e) = self.layout_into_record(&d, &src, slot, &Ty::Unknown, self.span) {
                        self.refused.get_or_insert((e.span, e.msg));
                    }
                } else {
                    self.each_widened(&src, slot, |b, value, layout| {
                        let Some(base) = value.local() else { return Ok(()) };
                        if let Some((name, got)) = b.wider_misfit(slot, layout, &vty) {
                            let why = crate::build::lower::object::widened_misfit("converting", b.a, slot, layout, &name, &got, want);
                            b.refused.get_or_insert((b.span, why));
                            return Ok(());
                        }
                        let shape = b.a.shapes[layout as usize].clone();
                        let owner = FieldOwner::Shape(layout);
                        b.each_key_order(base, layout, |b, entry| {
                            let keys = match entry {
                                Entry::Declared(keys, _) => keys,
                                // What the value has past its type goes with
                                // it, read as the record's own value type the
                                // way an assertion would read it.
                                Entry::Other { key, value } => {
                                    let held = if matches!(vty, Ty::Unknown | Ty::Any) {
                                        Ok(value)
                                    } else {
                                        b.narrowed_slot(RValue::Use(value), &vty, Repr::F64)
                                    };
                                    match held {
                                        Ok(held) => b.dict_set(d.clone(), key, held),
                                        Err(refusal) => {
                                            b.refused.get_or_insert((b.span, refusal.msg));
                                        }
                                    }
                                    return Ok(());
                                }
                            };
                            for name in keys {
                                let Some(index) = shape.fields.iter().position(|f| &f.name == name) else { continue };
                                let f = &shape.fields[index];
                                // A layout has a slot for an optional property
                                // whether or not one was written, and JavaScript
                                // lists only the ones that were: writing every
                                // slot in made `Object.keys` of the record one
                                // longer than node's. The presence word is what
                                // knows, and it is a run-time question, so the
                                // insert is under it.
                                let done = b.is_present(base, &owner, index as u32).map(|cond| {
                                    let (yes, join) = (b.fresh(), b.fresh());
                                    b.terminate(Term::If { cond, then: yes, else_: join });
                                    b.start(yes);
                                    join
                                });
                                let read = RValue::Load(Place::Field { base, index: index as u32, owner: owner.clone() });
                                let val = b.into_temp(read, f.ty.clone(), f.repr);
                                let (crv, ct, cr) = b.convert(RValue::Use(val), f.ty.clone(), f.repr, &vty, Repr::F64);
                                let val = b.materialise(crv, ct, cr);
                                let key = Operand::Const(Const::Str(b.intern(&f.name)));
                                b.dict_set(d.clone(), key, val);
                                if let Some(join) = done {
                                    b.terminate(Term::Goto(join));
                                    b.start(join);
                                }
                            }
                            Ok(())
                        })
                    })
                    .unwrap_or_else(|_| unreachable!("a layout the analysis holds has an order to walk"));
                }
                (RValue::Use(d), want.clone(), Repr::F64)
            }
            (Ty::Class(_), Ty::Class(_))
            | (
                Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_),
                Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_),
            ) => (rv, want.clone(), wr),
            (Ty::Map(ak, av), Ty::Map(bk, bv)) => {
                if !ty.is_opt()
                    && !want.is_opt()
                    && matches!(ak.inner(), Ty::Unknown | Ty::Any)
                    && matches!(av.inner(), Ty::Unknown | Ty::Any)
                    && !(matches!(bk.inner(), Ty::Unknown | Ty::Any)
                        && matches!(bv.inner(), Ty::Unknown | Ty::Any))
                {
                    let value = self.materialise(rv, ty.clone(), repr);
                    self.adopt_empty_collection(&value, want);
                    (RValue::Use(value), want.clone(), wr)
                } else if !ty.is_opt()
                    && (ak != bk || av != bv)
                    && **ak != Ty::Never
                    && **av != Ty::Never
                    && !(matches!(ak.inner(), Ty::Unknown | Ty::Any)
                        && matches!(av.inner(), Ty::Unknown | Ty::Any))
                {
                    let value = self.materialise(rv, ty.clone(), repr);
                    match self.collection_query(ty.inner()) {
                        Ok(query) => {
                            let call = self.rt_call(
                                "ts_map_set_query",
                                vec![value.clone(), Operand::Const(Const::FnRef(query))],
                                Ty::Void,
                                Repr::Int,
                            );
                            self.emit(StmtKind::Eval(call));
                        }
                        Err(error) => self.record(error),
                    }
                    (RValue::Use(value), want.clone(), wr)
                } else {
                    (rv, want.clone(), wr)
                }
            }
            (Ty::Set(a), Ty::Set(b)) => {
                if !ty.is_opt()
                    && !want.is_opt()
                    && matches!(a.inner(), Ty::Unknown | Ty::Any)
                    && !matches!(b.inner(), Ty::Unknown | Ty::Any)
                {
                    let value = self.materialise(rv, ty.clone(), repr);
                    self.adopt_empty_collection(&value, want);
                    (RValue::Use(value), want.clone(), wr)
                } else if !ty.is_opt()
                    && a != b
                    && **a != Ty::Never
                    && !matches!(a.inner(), Ty::Unknown | Ty::Any)
                {
                    let value = self.materialise(rv, ty.clone(), repr);
                    match self.collection_query(ty.inner()) {
                        Ok(query) => {
                            let call = self.rt_call(
                                "ts_map_set_query",
                                vec![value.clone(), Operand::Const(Const::FnRef(query))],
                                Ty::Void,
                                Repr::Int,
                            );
                            self.emit(StmtKind::Eval(call));
                        }
                        Err(error) => self.record(error),
                    }
                    (RValue::Use(value), want.clone(), wr)
                } else {
                    (rv, want.clone(), wr)
                }
            }
            // An `Error` instance asserted to a concrete data shape extending
            // `Error` (e.g. `ServiceNotFoundError`): read native `Error` fields
            // directly and extra dynamic properties via `ts_error_get_prop`.
            (Ty::Shape(s), Ty::Class(c)) if c == "Error" => {
                let err_op = self.materialise(rv, ty.clone(), repr);
                let built = self.shape_from(*s, None, |b, wf| {
                    if let Some(held) = b.a.data_member(&ty, &wf.name) {
                        let (mrv, mt, mr) = b.member_value(err_op.clone(), &ty, &wf.name, &held)?;
                        let v = b.materialise(mrv, mt.clone(), mr);
                        Ok((v, mt, mr))
                    } else {
                        let key = Operand::Const(Const::Str(b.intern(&wf.name)));
                        let read = b.rt_call(
                            "ts_error_get_prop",
                            vec![err_op.clone(), key],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let v = b.into_temp(read, Ty::Unknown, Repr::F64);
                        Ok((v, Ty::Unknown, Repr::F64))
                    }
                });
                match built {
                    Ok(obj) => (RValue::Use(obj), want.clone(), wr),
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(zero_of(want, wr)), want.clone(), wr)
                    }
                }
            }
            // A union and one of its members are the same pointer. Narrowing
            // has decided which layout it is and widening back forgets it
            // again; neither moves anything. When a single shape whose
            // discriminant is a `StrSet` distributes across `u`'s arms, test
            // the discriminant at runtime and construct the matching arm shape.
            (Ty::Union(u), Ty::Shape(s)) => {
                let info = self.a.unions[*u as usize].clone();
                let direct = info.members.iter().any(|(_, o)| *o == FieldOwner::Shape(*s));
                if !direct
                    && !info.numeric
                    && let Some(src_shape) = self.a.shapes.get(*s as usize).cloned()
                    && let Some((disc_idx, disc_field)) = src_shape.field(&info.tag)
                    && !disc_field.ty.is_opt()
                    && let Ty::StrSet(tags) = disc_field.ty.inner()
                {
                    let arms: Vec<(String, u32)> = info
                        .members
                        .iter()
                        .filter_map(|(lit, o)| match o {
                            FieldOwner::Shape(arm_shape) if tags.contains(lit) => {
                                Some((lit.clone(), *arm_shape))
                            }
                            _ => None,
                        })
                        .collect();
                    if !arms.is_empty() {
                        let src = self.materialise(rv, ty.clone(), repr);
                        if let Some(base) = src.local() {
                            let disc = self.into_temp(
                                RValue::Load(Place::Field {
                                    base,
                                    index: disc_idx as u32,
                                    owner: FieldOwner::Shape(*s),
                                }),
                                Ty::Str,
                                Repr::F64,
                            );
                            let out = self.temp(want.clone(), wr);
                            let join = self.fresh();
                            for (idx_arm, (lit, arm_shape)) in arms.iter().enumerate() {
                                let is_last = idx_arm + 1 == arms.len();
                                let hit = self.fresh();
                                let next = self.fresh();
                                if is_last {
                                    self.terminate(Term::Goto(hit));
                                } else {
                                    let expected = Operand::Const(Const::Str(self.intern(lit)));
                                    let eq = self.rt_call(
                                        "ts_str_eq",
                                        vec![disc.clone(), expected],
                                        Ty::Bool,
                                        Repr::Int,
                                    );
                                    let eq = self.into_temp(eq, Ty::Bool, Repr::Int);
                                    self.terminate(Term::If { cond: eq, then: hit, else_: next });
                                }
                                self.start(hit);
                                let built = self.shape_from(*arm_shape, None, |b, wf| {
                                    if wf.name == info.tag {
                                        Ok((
                                            Operand::Const(Const::Str(b.intern(lit))),
                                            Ty::Str,
                                            Repr::F64,
                                        ))
                                    } else if let Some((src_idx, gf)) = src_shape.field(&wf.name) {
                                        let load = RValue::Load(Place::Field {
                                            base,
                                            index: src_idx as u32,
                                            owner: FieldOwner::Shape(*s),
                                        });
                                        let val = b.into_temp(load, gf.ty.clone(), gf.repr);
                                        let held_ty = if gf.ty == Ty::Any {
                                            Ty::Unknown
                                        } else {
                                            gf.ty.clone()
                                        };
                                        Ok((val, held_ty, gf.repr))
                                    } else {
                                        Ok((Operand::Const(Const::Undef), Ty::Undef, Repr::F64))
                                    }
                                });
                                match built {
                                    Ok(arm_op) => {
                                        self.emit(StmtKind::Assign(
                                            Place::Local(out),
                                            RValue::Use(arm_op),
                                        ));
                                    }
                                    Err(e) => {
                                        self.record(e);
                                        self.emit(StmtKind::Assign(
                                            Place::Local(out),
                                            RValue::Use(zero_of(want, wr)),
                                        ));
                                    }
                                }
                                self.terminate(Term::Goto(join));
                                if !is_last {
                                    self.start(next);
                                }
                            }
                            self.start(join);
                            return (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr);
                        }
                        return (RValue::Use(src), want.clone(), wr);
                    }
                }
                (rv, want.clone(), wr)
            }
            (Ty::Shape(_) | Ty::Class(_), Ty::Union(_))
            | (Ty::Union(_), Ty::Class(_)) => (rv, want.clone(), wr),
            // And a union narrowed to some of its members, which `"h" in s`
            // does: the same pointer under the same header, read as fewer of
            // the layouts it could be. Left as the wider one, `s.h` was asked
            // of members the test had already ruled out.
            (Ty::Union(_), Ty::Union(_)) => (rv, want.clone(), wr),
            // One `TsEvent` under five surfaces, so an `Event` narrowed to the
            // one `instanceof` proved it is, is the same pointer: what changes
            // is which members may be read off it. Widening back is the same
            // move, and both cross the same counting pair.
            (w, Ty::Event) if crate::ty::event_subtype_test(w).is_some() => {
                (rv, want.clone(), wr)
            }
            (Ty::Event, g) if crate::ty::event_subtype_test(g).is_some() => {
                (rv, want.clone(), wr)
            }
            // A program's class over a runtime value is that value, so an
            // `Event` narrowed to the class and the class widened back are the
            // same pointer counted by the same pair.
            (Ty::Class(c), g) if crate::infer::Infer::native_of(self.a, c).is_some_and(|n| n == *g) => {
                (rv, want.clone(), wr)
            }
            (w, Ty::Class(c)) if crate::infer::Infer::native_of(self.a, c).is_some_and(|n| n == *w) => {
                (rv, want.clone(), wr)
            }
            (Ty::Opt(inner, _), got) if !got.is_opt() => {
                if !crate::ty::opt_boxed(inner) {
                    // A number's absence is a NaN, so the value is the value:
                    // what has to happen is the representation change, because
                    // an optional number is always the double form.
                    if inner.is_num() {
                        if !got.is_num() {
                            let fail = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                            self.emit(StmtKind::Eval(fail));
                            return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
                        }
                        let o = self.materialise(rv, ty.clone(), repr);
                        let o = self.coerce(o, ty, repr, Repr::F64);
                        return (RValue::Use(o), want.clone(), wr);
                    }
                    if !got.is_ptr() && !matches!(got, Ty::Null | Ty::Undef | Ty::Void | Ty::Never) {
                        let fail = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(fail));
                        return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
                    }
                    if matches!(inner.as_ref(), Ty::Dict(_))
                        && !matches!(got, Ty::Dict(_) | Ty::Null | Ty::Undef | Ty::Void | Ty::Never)
                    {
                        let inner_ty = (**inner).clone();
                        let (cv, _, _) = self.convert(rv, ty, repr, &inner_ty, wr);
                        return (cv, want.clone(), wr);
                    }
                    if let (Ty::Shape(to), Ty::Shape(from)) = (inner.as_ref(), got)
                        && to != from
                        && !self.a.same_shape_layout(*from, *to)
                        && !self.a.widened.get(to).is_some_and(|w| w.contains(from))
                        && !self.a.shapes[*to as usize].iface
                    {
                        let inner_ty = (**inner).clone();
                        let (cv, _, _) = self.convert(rv, ty, repr, &inner_ty, wr);
                        return (cv, want.clone(), wr);
                    }
                    (rv, want.clone(), wr)
                } else {
                    if !got.is_bool() {
                        let fail = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(fail));
                        return (RValue::Use(zero_of(want, wr)), want.clone(), wr);
                    }
                    let o = self.materialise(rv, ty.clone(), repr);
                    let o = self.coerce(o, ty, repr, Repr::F64);
                    (RValue::Box(o, (**inner).clone()), want.clone(), wr)
                }
            }
            (w, Ty::Opt(inner, _)) if !w.is_opt() => {
                if inner.is_num() {
                    // The double is already there; only the representation the
                    // reader wants may differ.
                    let held = (**inner).clone();
                    let o = self.materialise(rv, ty, repr);
                    return self.convert(RValue::Use(o), held, Repr::F64, w, wr);
                }
                if !crate::ty::opt_boxed(inner) {
                    if inner.as_ref() == w {
                        return (rv, w.clone(), wr);
                    }
                    if !crate::ty::opt_boxed(w) && !w.is_num() {
                        let o = self.materialise(rv, ty.clone(), repr);
                        let absent = self.is_nullish(o.clone(), &ty);
                        let (yes, no, join) = (self.fresh(), self.fresh(), self.fresh());
                        let out = self.temp(w.clone(), wr);
                        self.terminate(Term::If { cond: absent, then: yes, else_: no });
                        self.start(yes);
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(w, wr))));
                        self.terminate(Term::Goto(join));
                        self.start(no);
                        let (crv, _, _) = self.convert(RValue::Use(o), (**inner).clone(), repr, w, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), crv));
                        self.terminate(Term::Goto(join));
                        self.start(join);
                        return (RValue::Use(Operand::Copy(Place::Local(out))), w.clone(), wr);
                    }
                    self.convert(rv, (**inner).clone(), repr, w, wr)
                } else {
                    let held = (**inner).clone();
                    let o = self.materialise(rv, ty.clone(), repr);
                    let hr = if held.is_bool() { Repr::Int } else { Repr::F64 };
                    let unboxed = self.into_temp(
                        RValue::Unbox(o, held.clone()),
                        held.clone(),
                        hr,
                    );
                    self.convert(RValue::Use(unboxed), held, hr, w, wr)
                }
            }
            // Two optionals whose absences are held differently, or whose
            // inner representations differ (e.g. `Iface | undefined` or
            // `Shape | undefined` flowing into `Record<string, V> | undefined`),
            // must rebuild the present value instead of reinterpreting the pointer.
            (Ty::Opt(to, _), Ty::Opt(from, _))
                if crate::ty::opt_boxed(to) != crate::ty::opt_boxed(from)
                    || (matches!(to.as_ref(), Ty::Dict(_)) && !matches!(from.as_ref(), Ty::Dict(_))) =>
            {
                self.convert_optional(rv, ty, repr, want, wr)
            }
            _ => {
                if ty.is_num() && want.is_num() && repr != wr {
                    let o = self.materialise(rv, ty, repr);
                    let op = if wr == Repr::F64 { CastOp::IntToF64 } else { CastOp::F64ToInt };
                    (RValue::Cast { op, val: o }, want.clone(), wr)
                } else if want.ll_repr(wr) == "ptr"
                    && ty.ll_repr(repr) != "ptr"
                    && !matches!(ty.inner(), Ty::BigInt)
                    && !matches!(want.inner(), Ty::BigInt)
                {
                    if !matches!(rv, RValue::Use(_)) {
                        let _ = self.materialise(rv, ty, repr);
                    }
                    if !matches!(want, Ty::Undef | Ty::Null | Ty::Never) {
                        let fail = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(fail));
                    }
                    (RValue::Use(zero_of(want, wr)), want.clone(), wr)
                } else {
                    (rv, ty, repr)
                }
            }
        }
    }

    /// Convert an optional payload through the ordinary conversion path,
    /// preserving each absent value without allocating a wrapper around it.
    fn convert_optional(
        &mut self, rv: RValue, ty: Ty, repr: Repr, want: &Ty, wr: Repr,
    ) -> (RValue, Ty, Repr) {
        self.optional_through(rv, ty, repr, want, wr, |this, held, inner, ir| Ok(this.convert(held, inner, ir, want, wr)))
            .unwrap_or_else(|_| unreachable!("a conversion does not refuse"))
    }

    /// An optional rebuilt around what `present` makes of its payload, each
    /// absent value kept as the absence it was.
    pub(in crate::build) fn optional_through(
        &mut self, rv: RValue, ty: Ty, repr: Repr, want: &Ty, wr: Repr,
        read: impl FnOnce(&mut Self, RValue, Ty, Repr) -> R<(RValue, Ty, Repr)>,
    ) -> R<(RValue, Ty, Repr)> {
        let value = self.materialise(rv, ty.clone(), repr);
        let out = self.temp(want.clone(), wr);
        let present = self.fresh();
        let absent = self.fresh();
        let join = self.fresh();
        let missing = self.is_nullish(value.clone(), &ty);
        self.terminate(Term::If { cond: missing, then: absent, else_: present });
        self.start(absent);
        let nullish = ty.nullish().expect("an optional source");
        let write_absent = |this: &mut Self, literal: Const, literal_ty: Ty| {
            let (rv, _, _) = this.convert(RValue::Use(Operand::Const(literal)), literal_ty, Repr::F64, want, wr);
            this.emit(StmtKind::Assign(Place::Local(out), rv));
            this.terminate(Term::Goto(join));
        };
        if nullish.null && nullish.undef {
            let is_null = self.into_temp(RValue::Binary(BinOp::Eq,
                value.clone(), Operand::Const(Const::Null)), Ty::Bool, Repr::Int);
            let null = self.fresh();
            let undefined = self.fresh();
            self.terminate(Term::If { cond: is_null, then: null, else_: undefined });
            self.start(null);
            write_absent(self, Const::Null, Ty::Null);
            self.start(undefined);
            write_absent(self, Const::Undef, Ty::Undef);
        } else if nullish.null {
            write_absent(self, Const::Null, Ty::Null);
        } else {
            write_absent(self, Const::Undef, Ty::Undef);
        }
        self.start(present);
        let inner = ty.inner().clone();
        let ir = if inner.is_num() { Repr::F64 } else { repr };
        let (held, _, _) = self.convert(RValue::Use(value), ty, repr, &inner, ir);
        let (converted, _, _) = read(self, held, inner, ir)?;
        self.emit(StmtKind::Assign(Place::Local(out), converted));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr))
    }

    /// Which member of a tagged type a value goes in or comes out of.
    ///
    /// An exact match first, because `string` and `"--help"` are both members
    /// a sum could declare and the exact one is the tag that was written. The
    /// looser test is what carries a literal into the `string` member when the
    /// sum has no literal of its own.
    /// The tag the described box carries inside this tagged type.
    ///
    /// Not a constant: `sum_slots` numbers members by what a reference to each
    /// costs and in the order they are given, so `unknown` and the `object`
    /// beside it hand their box different numbers. A test written with one
    /// answers false for every value of the other.
    pub(in crate::build) fn unbox_interface(&mut self, value: Operand, of: &Ty, shape: u32, repr: Repr) -> (RValue, Ty, Repr) {
        let want = Ty::Iface(shape);
        let unboxer = self.view_unboxer(of, shape);
        let call = self.user_call(unboxer, vec![value], want.clone(), Repr::F64);
        let (rv, _, _) = self.convert(call, want.clone(), Repr::F64, &want, repr);
        (rv, want, repr)
    }

    /// The function that opens a value of a tagged type as one view, once for
    /// the pair. It tests every type that may be behind the tag, which in a
    /// program that boxes a few hundred is a few hundred tests, and those were
    /// written out at every read of a view out of an `unknown`.
    fn view_unboxer(&mut self, of: &Ty, shape: u32) -> String {
        let key = (of.clone(), shape);
        if let Some(name) = self.view_unboxers.get(&key) { return name.clone(); }
        let name = format!("ts.unbox.view.{}", self.view_unboxers.len());
        self.view_unboxers.insert(key, name.clone());
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::ViewUnbox {
                name: name.clone(),
                of: of.clone(),
                shape,
                wr: Repr::F64,
            });
            return name;
        }
        let body = self.build_view_unbox_body(&name, of, shape, Repr::F64);
        self.extra.push(body);
        name
    }

    pub(in crate::build) fn build_view_unbox_body(
        &mut self,
        name: &str,
        of: &Ty,
        shape: u32,
        wr: Repr,
    ) -> Body {
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Iface(shape), wr));
        self.body.small = true;
        let input = self.body.new_local(of.clone(), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let (rv, ty, r) = self.unbox_interface_tests(Operand::Copy(Place::Local(input)), of, shape, wr);
        let out = self.materialise(rv, ty, r);
        self.terminate(Term::Return(Some(out)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        body
    }

    /// Whether a described class or shape declares every required member of
    /// interface `view` with compatible or dynamically-adaptable types (used by
    /// both `unbox_interface_tests` and `unknown_as_sum_inline` when unboxing
    /// `unknown` into a witness view).
    pub(in crate::build) fn obj_has_required_for_view(
        &self,
        source: &Ty,
        view: u32,
        relation: &crate::relation::TypeRelation<'_>,
        js_rel: &crate::relation::TypeRelation<'_>,
        has_js: bool,
    ) -> bool {
        let Some(sh) = self.a.shapes.get(view as usize) else {
            return false;
        };
        if !matches!(source, Ty::Class(_) | Ty::Shape(_)) {
            return false;
        }
        let field_ty_ok = |t: &Ty, fty: &Ty| -> bool {
            relation.compatible(t, fty)
                || (t.is_opt() && relation.compatible(t.inner(), fty))
                || (has_js && js_rel.compatible(t, fty))
                || matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Never)
                || matches!(fty.inner(), Ty::Unknown | Ty::Any | Ty::Never)
                || (matches!(t.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_))
                    && matches!(fty.inner(), Ty::Shape(_) | Ty::Iface(_)))
                || relation.asserted(t, fty).is_some()
                || {
                    let elem_ok = |a: &Ty, b: &Ty| -> bool {
                        relation.compatible(a, b)
                            || relation.compatible(b, a)
                            || relation.asserted(a, b).is_some()
                            || matches!(a.inner(), Ty::Unknown | Ty::Any | Ty::Never)
                            || matches!(b.inner(), Ty::Unknown | Ty::Any | Ty::Never)
                    };
                    match (t.inner(), fty.inner()) {
                        (Ty::Array(fe), Ty::Array(te)) | (Ty::Set(fe), Ty::Set(te)) => {
                            elem_ok(fe, te)
                        }
                        (Ty::Map(fk, fv), Ty::Map(tk, tv)) => {
                            let val_ok = elem_ok(fv, tv)
                                || matches!(
                                    (fv.inner(), tv.inner()),
                                    (Ty::Array(a), Ty::Array(b)) if elem_ok(a, b)
                                );
                            elem_ok(fk, tk) && val_ok
                        }
                        _ => false,
                    }
                }
                || ((matches!(t.inner(), Ty::Sum(_) | Ty::Union(_))
                    || matches!(fty.inner(), Ty::Sum(_) | Ty::Union(_)))
                    && relation.compatible(fty, t))
        };
        let has_required = sh.fields.iter().any(|f| !f.optional && !f.ty.is_opt());
        if !has_required {
            if sh.fields.is_empty() {
                return relation.satisfies_view(source, view);
            }
            let mut shared = false;
            for f in &sh.fields {
                if crate::api::record::omits(&self.a.shapes, source, &f.name) {
                    return false;
                }
                if matches!(f.ty.inner(), Ty::Fn(_)) {
                    if self.a.bound_method(source, &f.name).is_some() {
                        shared = true;
                    } else if let Some(t) = self.a.data_member(source, &f.name) {
                        if matches!(t.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Any | Ty::Undef) {
                            shared = true;
                        } else {
                            return false;
                        }
                    }
                } else if let Some(t) = self.a.data_member(source, &f.name) {
                    if field_ty_ok(&t, &f.ty) {
                        shared = true;
                    } else {
                        return false;
                    }
                } else if f.ty != Ty::Unknown && self.a.bound_method(source, &f.name).is_some() {
                    return false;
                }
            }
            return shared;
        }
        // An open shape or class (carrying a `rest` property bag or per-instance
        // prototype `@@instance_proto`, e.g. `Object.create(SuccessProto)` or
        // `new ExitPrimitive(...)`) can hold dynamic/inherited members missing
        // from its static field list for a by-name view.
        let open_shape = sh.index_value.is_none()
            && match source {
                Ty::Shape(s) => crate::infer::shape_rest_slot(self.a, *s).is_some(),
                Ty::Class(c) => {
                    crate::infer::class_rest_slot(self.a, c).is_some()
                        || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                }
                _ => false,
            };
        sh.fields.iter().all(|f| {
            if f.optional || f.ty.is_opt() {
                return true;
            }
            if matches!(f.ty.inner(), Ty::Fn(_)) {
                self.a.bound_method(source, &f.name).is_some()
                    || match self.a.data_member(source, &f.name) {
                        Some(t) => matches!(t.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Any),
                        None => open_shape,
                    }
            } else {
                match self.a.data_member(source, &f.name) {
                    Some(t) => field_ty_ok(&t, &f.ty),
                    None => open_shape,
                }
            }
        })
    }

    fn unbox_interface_tests(&mut self, value: Operand, of: &Ty, shape: u32, repr: Repr) -> (RValue, Ty, Repr) {
        const MAX_DIRECT_DESC_SHAPES: usize = 8;
        const MAX_DIRECT_DESC_CLASSES: usize = 8;
        let want = Ty::Iface(shape);
        // A class whose own members are not the view's may hold an object of
        // a class under it whose are: `Error | HTTPResponseError` narrowed to
        // the second holds an error that is one. Each such class is asked of
        // the object's header and viewed as itself.
        let below: Vec<(Ty, Vec<String>)> = {
            let boxed = std::cell::RefCell::default();
            let assuming = std::cell::RefCell::default();
            let widened = std::cell::RefCell::default();
            let viewed = std::cell::RefCell::default();
            let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: false };
            self.a.tagged_members(of).unwrap_or_default().into_iter().filter_map(|member| {
                let Ty::Class(c) = &member else { return None };
                if relation.satisfies_view(&member, shape) {
                    return None;
                }
                let subs: Vec<String> = self.a.class_order.iter()
                    .filter(|k| k.as_str() != c.as_str() && self.a.instantiated.contains(*k)
                        && crate::infer::Infer::derives_from(self.a, k, c)
                        && relation.satisfies_view(&Ty::Class((*k).clone()), shape))
                    .cloned()
                    .collect();
                (!subs.is_empty()).then_some((member, subs))
            }).collect()
        };
        let (sources, direct_ok_shapes, direct_ok_classes, existing_witness_receivers): (
            Vec<Ty>,
            HashSet<u32>,
            HashSet<String>,
            HashSet<Ty>,
        ) = {
            let boxed = std::cell::RefCell::default();
            let assuming = std::cell::RefCell::default();
            let widened = std::cell::RefCell::default();
            let viewed = std::cell::RefCell::default();
            let has_js = self.graph.units.iter().any(|u| u.program.source_type.is_javascript());
            let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: false };
            let js_rel = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: has_js };
            let existing_witness_receivers: HashSet<Ty> = self
                .witnesses
                .values()
                .filter(|t| t.view == Some(shape))
                .map(|t| t.receiver.clone())
                .collect();
            let mut sources = self.a.tagged_members(of).unwrap_or_default();
            if sources.contains(&Ty::Described) {
                let cached_len = self.cached_described_ids.len() as i64;
                for (id, s) in self.live_described_ids() {
                    let include = if id >= cached_len {
                        matches!(s, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_))
                    } else {
                        !matches!(s, Ty::Class(_)) || self.described_set.contains(s)
                    };
                    if include {
                        sources.push(s.clone());
                    }
                }
                if self.live_desc_entries.is_some() {
                    for s in &self.fresh_descs {
                        let live_ok = match s {
                            Ty::Class(c) => self
                                .live_classes_filter
                                .as_ref()
                                .is_none_or(|live| live.contains(c)),
                            Ty::Shape(sh) => self
                                .live_shapes_filter
                                .as_ref()
                                .is_none_or(|live| live.contains(sh)),
                            Ty::Iface(_) => true,
                            _ => false,
                        };
                        if live_ok {
                            sources.push(s.clone());
                        }
                    }
                    for recv in &existing_witness_receivers {
                        if self.known_desc_id(recv).is_some() {
                            let live_ok = match recv {
                                Ty::Class(c) => self
                                    .live_classes_filter
                                    .as_ref()
                                    .is_none_or(|live| live.contains(c)),
                                Ty::Shape(sh) => self
                                    .live_shapes_filter
                                    .as_ref()
                                    .is_none_or(|live| live.contains(sh)),
                                Ty::Iface(_) => true,
                                _ => false,
                            };
                            if live_ok {
                                sources.push(recv.clone());
                            }
                        }
                    }
                    for base in &self.live_desc_class_ancestors {
                        let cty = Ty::Class(base.clone());
                        if self.described_set.contains(&cty) || self.fresh_desc_index.contains_key(&cty) {
                            sources.push(cty);
                        }
                    }
                }
            }
            // A view's data is a pointer, so a number or a boolean the cell
            // holds bare has nothing to put under one: a view whose members
            // are all optional admits them, and a witness built over the
            // double was a module that did not assemble. They stop below with
            // everything else that is not one of these.
            // A record stands behind any view, its members read by name
            // through the table and each checked as the view's type there.
            let sh = &self.a.shapes[shape as usize];
            let obj_has_required = |source: &Ty| -> bool {
                self.obj_has_required_for_view(source, shape, &relation, &js_rel, has_js)
            };
            let by_name = sh.index_value.is_none();
            let has_required_fn = sh.fields.iter().any(|f| {
                !f.optional && !f.ty.is_opt() && matches!(f.ty.inner(), Ty::Fn(_))
            });
            let js_shape_for_view = |source: &Ty| -> bool {
                if !has_js || !by_name || has_required_fn {
                    return false;
                }
                let direct_sum_member = self.a.slot_of(of, source).is_some();
                if !direct_sum_member {
                    let Ty::Shape(s) = source else {
                        return false;
                    };
                    let open = crate::infer::shape_rest_slot(self.a, *s).is_some();
                    return sh.fields.iter().all(|f| {
                        if f.optional || f.ty.is_opt() {
                            return true;
                        }
                        open || self.a.data_member(source, &f.name).is_some()
                    });
                }
                // Direct `Ty::Shape` or `Ty::Iface` member of a sum narrowed
                // in place in JS (e.g. `AttributeOption` -> `Attribute` after
                // `attribute.buffer = ensureIsBuffer(attribute.buffer)`): admit
                // when it declares every required field of `shape` and every
                // overlapping field can be adapted by `witness_getter`.
                if !matches!(source, Ty::Shape(_) | Ty::Iface(_)) {
                    return false;
                }
                sh.fields.iter().all(|f| {
                    match self.a.data_member(source, &f.name) {
                        Some(t) => {
                            relation.compatible(&t, &f.ty)
                                || js_rel.compatible(&t, &f.ty)
                                || matches!(t.inner(), Ty::Unknown | Ty::Any)
                                || (matches!(t.inner(), Ty::Sum(_))
                                    && (self.tagged_member_for(t.inner(), f.ty.inner()).is_some()
                                        || self.a.tagged_members(t.inner()).is_some_and(|ms| {
                                            ms.iter().any(|m| relation.compatible(m, &f.ty))
                                        })))
                        }
                        None => f.optional || f.ty.is_opt(),
                    }
                })
            };
            let view = Ty::Iface(shape);
            let mut direct_ok_shapes: HashSet<u32> = HashSet::default();
            let mut direct_ok_classes: HashSet<String> = HashSet::default();
            sources.retain(|source| {
                if *source == Ty::Described
                    || !source.is_ptr()
                    // A class whose own discriminant names another arm is never
                    // this view, however its fields line up: `FailureImpl`
                    // (`_tag: "Failure"`) is not a `Success<undefined>` merely
                    // because the `success` it lacks reads `undefined`.
                    || !self.discriminants_agree(source, &view)
                {
                    return false;
                }
                let existing = existing_witness_receivers.contains(source);
                let satisfies = (!existing || matches!(source, Ty::Shape(_)))
                    && relation.satisfies_view(source, shape);
                if satisfies {
                    match source {
                        Ty::Shape(s) => {
                            direct_ok_shapes.insert(*s);
                        }
                        Ty::Class(c) => {
                            direct_ok_classes.insert(c.clone());
                        }
                        _ => {}
                    }
                }
                existing
                    || satisfies
                    || (has_js
                        && matches!(
                            source,
                            Ty::Class(c)
                                if crate::infer::class_rest_slot(self.a, c).is_some()
                                    || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                        )
                        && js_rel.satisfies_view(source, shape))
                    || js_shape_for_view(source)
                    || obj_has_required(source)
                    || matches!(source, Ty::Dict(v) if **v == Ty::Unknown)
            });
            sources.sort();
            sources.dedup();
            // Test deeper subclasses before their base classes so `DescAsk::Class(base)`
            // never shadows a more specific subclass witness.
            let depth = |t: &Ty| -> usize {
                let Ty::Class(c) = t else { return 0 };
                let mut n = 0;
                let mut at = self.a.classes.get(c).and_then(|ci| ci.base.clone());
                while let Some(b) = at {
                    n += 1;
                    at = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
                }
                n
            };
            sources.sort_by_key(|t| std::cmp::Reverse(depth(t)));
            (sources, direct_ok_shapes, direct_ok_classes, existing_witness_receivers)
        };
        let out = self.temp(want.clone(), repr);
        let join = self.fresh();
        // Every boxed type the view admits goes under one table, whose entries
        // read each member by name off whatever the box holds. A table for
        // each was a view's whole witness once per type the program boxes: a
        // manifest's view, all of whose members are optional, had 163 of them.
        // Only a layout is read by name off its box; a builtin's members are
        // its surface, and an index signature has no name to read under.
        let boxed = self.fresh();
        let mut any_boxed = false;
        let fn_ok = self.fresh();
        let mut any_fn_ok = false;
        let by_name = self.a.shapes[shape as usize].index_value.is_none();
        let mut non_desc_sources = Vec::new();
        let mut desc_sources = Vec::new();
        if self.a.slot_of(of, &want).is_some() || self.a.slot_of(of, &Ty::Described).is_some() {
            non_desc_sources.push(want.clone());
        }
        for source in sources {
            if source == want {
                continue;
            }
            let described = self.a.slot_of(of, &source).is_none();
            if described {
                desc_sources.push(source);
            } else {
                non_desc_sources.push(source);
            }
        }
        let handled_non_desc: HashSet<Ty> = non_desc_sources.iter().cloned().collect();
        // Emit direct per-receiver witnesses for described `Ty::Shape` and
        // non-native `Ty::Class` candidates when the view has at least one
        // required field, at most 8 directly satisfying described shapes /
        // classes, the candidate satisfied `relation.satisfies_view`, and an
        // open shape does not omit a required/optional function member that
        // could only live in its rest dictionary. Already-existing witnesses
        // are always reused directly (zero new vtables). Everything else
        // (all-optional manifest views, > 8 directly satisfying shapes or
        // classes, `obj_has_required`-only shapes or classes, or plain
        // functions) routes through the shared `Ty::Unknown` witness.
        let is_plain_fn = |source: &Ty| {
            matches!(
                source,
                Ty::Fn(sig)
                    if !sig.construct
                        && !sig.callable_constructor
                        && !sig.abstract_construct
                        && sig.properties.is_none()
                        && crate::infer::class_constructed(sig).is_none()
            )
        };
        let fn_has_non_value_statics = |sig: &crate::ty::FnTy| -> bool {
            crate::infer::class_constructed(sig).is_some_and(|c| {
                self.a
                    .classes
                    .get(&c)
                    .is_some_and(|ci| !ci.statics.is_empty() && !self.a.statics_on_value(&c))
            })
        };
        let has_required = self.a.shapes[shape as usize]
            .fields
            .iter()
            .any(|f| !f.optional && !f.ty.is_opt());
        let direct_desc_shape_count = desc_sources
            .iter()
            .filter(|s| matches!(s, Ty::Shape(id) if direct_ok_shapes.contains(id)))
            .count();
        let direct_desc_class_count = desc_sources
            .iter()
            .filter(|s| matches!(s, Ty::Class(c) if direct_ok_classes.contains(c)))
            .count();
        let allow_boxed_classes = self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some();
        let is_non_native_class = |c: &str| {
            self.a.classes.get(c).is_some_and(|ci| ci.native.is_none())
                && crate::infer::Infer::native_of(self.a, c).is_none()
        };
        let open_lacks_fn_shapes: HashSet<u32> = if by_name && has_required && direct_desc_shape_count <= MAX_DIRECT_DESC_SHAPES {
            let sh = &self.a.shapes[shape as usize];
            desc_sources
                .iter()
                .filter_map(|source| match source {
                    Ty::Shape(s) if direct_ok_shapes.contains(s) => Some(*s),
                    _ => None,
                })
                .filter(|&s| {
                    self.may_hold_rest(s)
                        && sh.fields.iter().any(|f| {
                            matches!(f.ty.inner(), Ty::Fn(_))
                                && self.a.data_member(&Ty::Shape(s), &f.name).is_none()
                                && self.a.bound_method(&Ty::Shape(s), &f.name).is_none()
                        })
                })
                .collect()
        } else {
            HashSet::default()
        };
        let route_to_boxed = |source: &Ty| -> bool {
            if !by_name {
                return false;
            }
            if existing_witness_receivers.contains(source) {
                return false;
            }
            match source {
                Ty::Shape(s) => {
                    !has_required
                        || direct_desc_shape_count > MAX_DIRECT_DESC_SHAPES
                        || !direct_ok_shapes.contains(s)
                        || open_lacks_fn_shapes.contains(s)
                }
                Ty::Class(c) => {
                    !direct_ok_classes.contains(c)
                        || (allow_boxed_classes
                            && is_non_native_class(c)
                            && (!has_required || direct_desc_class_count > MAX_DIRECT_DESC_CLASSES))
                }
                _ => is_plain_fn(source),
            }
        };
        for source in non_desc_sources {
            let is = if source == want && self.a.slot_of(of, &want).is_none() {
                self.into_temp(
                    RValue::DescIs {
                        value: value.clone(),
                        ask: crate::mir::DescAsk::Exact(want.clone()),
                        tag: self.desc_tag(of),
                    },
                    Ty::Bool,
                    Repr::Int,
                )
            } else {
                self.narrow_test(&value, of, &source).unwrap_or(Operand::Const(Const::Bool(false)))
            };
            let next = self.fresh();
            let adapt = self.fresh();
            self.terminate(Term::If { cond: is, then: adapt, else_: next });
            self.start(adapt);
            let got = self.tagged_member_read(of, &source, value.clone(), Repr::F64);
            let (rv, _, _) = if source == want {
                (RValue::Use(got), want.clone(), repr)
            } else {
                self.witness(RValue::Use(got), source, Repr::F64, shape, &want, repr)
            };
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        let has_fn_props_rt = self.used_rt.contains("ts_function_property_set")
            || self.used_rt.contains("ts_function_property_set_prototype")
            || self.used_rt.contains("ts_fn_define_prop");
        let allow_fn_props = by_name
            && self.a.slot_of(of, &Ty::Described).is_some()
            && self
                .live_described_ids()
                .map(|(_, t)| t)
                .chain(self.fresh_descs.iter())
                .any(|t| {
                    matches!(
                        t,
                        Ty::Fn(sig)
                            if has_fn_props_rt
                                || sig.properties.is_some()
                                || crate::infer::class_constructed(sig).is_some()
                    )
                });
        let allow_desc_sym = by_name
            && self.a.slot_of(of, &Ty::Described).is_some()
            && self
                .live_described_ids()
                .map(|(_, t)| t)
                .chain(self.fresh_descs.iter())
                .any(|t| matches!(t, Ty::Symbol | Ty::UniqueSym(_)));
        let fail_bb = self.fresh();
        let used_desc_switch = self.a.slot_of(of, &Ty::Described).is_some()
            && (desc_sources.len() >= 2 || allow_fn_props || allow_desc_sym);
        if used_desc_switch {
            let total_desc_len = (self.cached_described_ids.len() + self.fresh_descs.len()) as i64;
            let desc_tag = self.desc_tag(of);
            let after_desc = self.fresh();
            let held_tag = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
            let is_desc = self.into_temp(
                RValue::Binary(BinOp::Eq, held_tag, Operand::Const(Const::Int(i64::from(desc_tag)))),
                Ty::Bool,
                Repr::Int,
            );
            let non_null = self.into_temp(
                RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let non_undef = self.into_temp(
                RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let read_id = self.fresh();
            self.terminate(Term::If { cond: both, then: read_id, else_: after_desc });
            self.start(read_id);
            let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::new();
            let mut seen_ids: HashSet<i64> = HashSet::default();
            let mut source_blocks: Vec<Option<BlockId>> = vec![None; desc_sources.len()];
            let mut plan: Vec<(BlockId, Ty)> = Vec::new();
            let cached_len = self.cached_described_ids.len() as i64;
            let match_desc_source = |dty: &Ty| -> Option<usize> {
                desc_sources.iter().position(|source| match source {
                    Ty::Class(c) => matches!(
                        dty,
                        Ty::Class(k) if k == c || crate::infer::Infer::derives_from(self.a, k, c)
                    ),
                    other => other == dty,
                })
            };
            let mut switch_matches: Vec<(i64, usize)> = self
                .live_described_ids()
                .filter_map(|(id_val, dty)| Some((id_val, match_desc_source(dty)?)))
                .collect();
            if self.live_desc_entries.is_some() {
                let mut matched_ids: HashSet<i64> =
                    switch_matches.iter().map(|(id_val, _)| *id_val).collect();
                for (k, dty) in self.fresh_descs.iter().enumerate() {
                    let id_val = cached_len + k as i64;
                    if matched_ids.contains(&id_val) {
                        continue;
                    }
                    let live_ok = match dty {
                        Ty::Class(c) => self
                            .live_classes_filter
                            .as_ref()
                            .is_none_or(|live| live.contains(c)),
                        Ty::Shape(sh) => self
                            .live_shapes_filter
                            .as_ref()
                            .is_none_or(|live| live.contains(sh)),
                        _ => true,
                    };
                    if live_ok
                        && let Some(sidx) = match_desc_source(dty)
                    {
                        matched_ids.insert(id_val);
                        switch_matches.push((id_val, sidx));
                    }
                }
                for recv in &existing_witness_receivers {
                    let Some(id_val) = self.known_desc_id(recv) else {
                        continue;
                    };
                    if matched_ids.contains(&id_val) {
                        continue;
                    }
                    let live_ok = match recv {
                        Ty::Class(c) => self
                            .live_classes_filter
                            .as_ref()
                            .is_none_or(|live| live.contains(c)),
                        Ty::Shape(sh) => self
                            .live_shapes_filter
                            .as_ref()
                            .is_none_or(|live| live.contains(sh)),
                        _ => true,
                    };
                    if live_ok
                        && let Some(sidx) = match_desc_source(recv)
                    {
                        matched_ids.insert(id_val);
                        switch_matches.push((id_val, sidx));
                    }
                }
                if let Some(live_classes) = &self.live_classes_filter {
                    for c in live_classes {
                        let cty = Ty::Class(c.clone());
                        let Some(id_val) = self.known_desc_id(&cty) else {
                            continue;
                        };
                        if matched_ids.contains(&id_val) {
                            continue;
                        }
                        if let Some(sidx) = match_desc_source(&cty) {
                            matched_ids.insert(id_val);
                            switch_matches.push((id_val, sidx));
                        }
                    }
                }
                switch_matches.sort_unstable_by_key(|(id_val, _)| *id_val);
            }
            for (id_val, sidx) in switch_matches {
                seen_ids.insert(id_val);
                let source = &desc_sources[sidx];
                if route_to_boxed(source) {
                    if is_plain_fn(source) {
                        any_fn_ok = true;
                        source_blocks[sidx] = Some(fn_ok);
                        arms.push((Const::Int(id_val), fn_ok));
                    } else {
                        any_boxed = true;
                        source_blocks[sidx] = Some(boxed);
                        arms.push((Const::Int(id_val), boxed));
                    }
                } else {
                    let arm_bb = *source_blocks[sidx].get_or_insert_with(|| {
                        let b = self.fresh();
                        plan.push((b, source.clone()));
                        b
                    });
                    arms.push((Const::Int(id_val), arm_bb));
                }
            }
            // A function carrying dynamic properties or a custom prototype (e.g.
            // `Scale`, `Object.setPrototypeOf(KeyClass, ServiceProto)` in Effect's
            // `Context.Service` / `Context.Reference`) stands behind any by-name
            // view as an unwrapped `TsClosureRef *` (`fn_ok`, 0 heap allocs),
            // while class constructors with non-value static globals still route
            // through `boxed` (`vt.<shape>.unknown`) so `.slot.*` reads static
            // globals accurately. Plain functions with no property bag continue
            // to trap below. Dispatch all known `Ty::Fn` descriptors directly in
            // the O(1) `DescId` switch.
            let mut fn_ctor_props_bb: Option<BlockId> = None;
            let fn_props_bb = if allow_fn_props {
                let mut fn_ids: Vec<i64> = Vec::new();
                let mut ctor_ids: Vec<i64> = Vec::new();
                for (i, dty) in self
                    .described_ids_slice()
                    .iter()
                    .chain(self.fresh_descs.iter())
                    .enumerate()
                {
                    let id_val = i as i64;
                    if let Ty::Fn(sig) = dty
                        && seen_ids.insert(id_val)
                    {
                        if fn_has_non_value_statics(sig) {
                            let live_ctor = crate::infer::class_constructed(sig).is_some_and(|c| {
                                self.live_classes_filter
                                    .as_ref()
                                    .is_none_or(|live| live.contains(&c))
                            });
                            if live_ctor {
                                ctor_ids.push(id_val);
                            }
                        } else if has_fn_props_rt
                            || sig.properties.is_some()
                            || crate::infer::class_constructed(sig).is_some()
                        {
                            fn_ids.push(id_val);
                        }
                    }
                }
                if !ctor_ids.is_empty() {
                    any_boxed = true;
                    let ctor_bb = self.fresh();
                    fn_ctor_props_bb = Some(ctor_bb);
                    for id_val in ctor_ids {
                        arms.push((Const::Int(id_val), ctor_bb));
                    }
                }
                if !fn_ids.is_empty() || (has_fn_props_rt && self.live_desc_entries.is_none()) {
                    let bb = self.fresh();
                    any_fn_ok = true;
                    for id_val in fn_ids {
                        arms.push((Const::Int(id_val), bb));
                    }
                    Some(bb)
                } else {
                    None
                }
            } else {
                None
            };
            // A sentinel `symbol` (such as Effect's `Yield`) crossing an `as any`
            // return typed as a by-name view rides through `vt.<shape>.unknown` so
            // it can be unwrapped back to `Ty::Sym` when widened to `View | symbol`,
            // while any actual member access on it still fails dynamically like Node.
            if allow_desc_sym {
                any_boxed = true;
                for (i, dty) in self
                    .described_ids_slice()
                    .iter()
                    .chain(self.fresh_descs.iter())
                    .enumerate()
                {
                    let id_val = i as i64;
                    if matches!(dty, Ty::Symbol | Ty::UniqueSym(_)) && seen_ids.insert(id_val) {
                        arms.push((Const::Int(id_val), boxed));
                    }
                }
            }
            let mut fallback_sources: Vec<Ty> = desc_sources
                .into_iter()
                .enumerate()
                .filter_map(|(sidx, source)| {
                    if matches!(source, Ty::Class(_)) {
                        // Once `source` itself has a `known_desc_id`, `with_descendants`
                        // guarantees `source` and every subclass of `source` already
                        // occupy ids `< total_desc_len`, so `id >= total_desc_len` in
                        // `fresh_bb` can never match `DescAsk::Class(source)`.
                        if self.known_desc_id(&source).is_some() {
                            None
                        } else {
                            Some(source)
                        }
                    } else if source_blocks[sidx].is_some() || self.known_desc_id(&source).is_some() {
                        None
                    } else {
                        Some(source)
                    }
                })
                .collect();
            // Test leaf/final classes (and exact non-class descriptors, which
            // emit a 1-instruction `cmp` instead of an out-of-line
            // `ts.desc.is.*` call) before polymorphic base classes while
            // preserving the stable `Reverse(depth)` order within each bucket.
            fallback_sources.sort_by_key(|source| match source {
                Ty::Class(c) if crate::infer::Infer::has_descendant(self.a, c) => 1u8,
                _ => 0u8,
            });
            let needs_fresh = !fallback_sources.is_empty() || fn_props_bb.is_some() || allow_desc_sym;
            let default_bb = if needs_fresh { self.fresh() } else { fail_bb };
            if arms.is_empty() {
                self.terminate(Term::Goto(default_bb));
            } else {
                self.terminate(Term::Switch { scrutinee: id.clone(), arms, default: default_bb });
            }
            for (arm_bb, source) in plan {
                self.start(arm_bb);
                let got = self.tagged_member_read(of, &source, value.clone(), Repr::F64);
                let (rv, _, _) = self.witness(RValue::Use(got), source, Repr::F64, shape, &want, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
            }
            if let Some(fp_bb) = fn_props_bb {
                self.start(fp_bb);
                let fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                let raw_rv = RValue::SumGet {
                    value: value.clone(),
                    ty: fn_ty.clone(),
                    slot: crate::ty::SumSlot::Desc,
                };
                let raw_fn = match value.local() {
                    Some(vl) => self.borrow_temp(raw_rv, fn_ty, Repr::F64, vl),
                    None => self.into_temp(raw_rv, fn_ty, Repr::F64),
                };
                let has_props = self.rt_call("ts_fn_has_properties", vec![raw_fn], Ty::Bool, Repr::Int);
                let has_props = self.into_temp(has_props, Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: has_props, then: fn_ok, else_: fail_bb });
            }
            if let Some(ctor_bb) = fn_ctor_props_bb {
                self.start(ctor_bb);
                let fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                let raw_rv = RValue::SumGet {
                    value: value.clone(),
                    ty: fn_ty.clone(),
                    slot: crate::ty::SumSlot::Desc,
                };
                let raw_fn = match value.local() {
                    Some(vl) => self.borrow_temp(raw_rv, fn_ty, Repr::F64, vl),
                    None => self.into_temp(raw_rv, fn_ty, Repr::F64),
                };
                let has_props = self.rt_call("ts_fn_has_properties", vec![raw_fn], Ty::Bool, Repr::Int);
                let has_props = self.into_temp(has_props, Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: has_props, then: boxed, else_: fail_bb });
            }
            if needs_fresh {
                self.start(default_bb);
                let is_fresh = self.into_temp(
                    RValue::Binary(BinOp::Ge, id, Operand::Const(Const::Int(total_desc_len))),
                    Ty::Bool,
                    Repr::Int,
                );
                let fresh_bb = self.fresh();
                self.terminate(Term::If { cond: is_fresh, then: fresh_bb, else_: fail_bb });
                self.start(fresh_bb);
                for source in fallback_sources {
                    let ask = match &source {
                        Ty::Class(c) => crate::mir::DescAsk::Class(c.clone()),
                        other => crate::mir::DescAsk::Exact(other.clone()),
                    };
                    let is = self.into_temp(RValue::DescIs { value: value.clone(), ask, tag: desc_tag }, Ty::Bool, Repr::Int);
                    let next = self.fresh();
                    if route_to_boxed(&source) {
                        if is_plain_fn(&source) {
                            any_fn_ok = true;
                            self.terminate(Term::If { cond: is, then: fn_ok, else_: next });
                        } else {
                            any_boxed = true;
                            self.terminate(Term::If { cond: is, then: boxed, else_: next });
                        }
                        self.start(next);
                        continue;
                    }
                    let adapt = self.fresh();
                    self.terminate(Term::If { cond: is, then: adapt, else_: next });
                    self.start(adapt);
                    let got = self.tagged_member_read(of, &source, value.clone(), Repr::F64);
                    let (rv, _, _) = self.witness(RValue::Use(got), source, Repr::F64, shape, &want, repr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                    self.start(next);
                }
                if let Some(fp_bb) = fn_props_bb {
                    let is_fn = self.into_temp(
                        RValue::DescIs {
                            value: value.clone(),
                            ask: crate::mir::DescAsk::Word("function"),
                            tag: desc_tag,
                        },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let next = self.fresh();
                    self.terminate(Term::If { cond: is_fn, then: fp_bb, else_: next });
                    self.start(next);
                }
                if allow_desc_sym {
                    let is_sym = self.into_temp(
                        RValue::DescIs {
                            value: value.clone(),
                            ask: crate::mir::DescAsk::Word("symbol"),
                            tag: desc_tag,
                        },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let next = self.fresh();
                    self.terminate(Term::If { cond: is_sym, then: boxed, else_: next });
                    self.start(next);
                }
                self.terminate(Term::Goto(fail_bb));
            }
            self.start(after_desc);
        } else {
            for source in desc_sources {
                let ask = match &source {
                    Ty::Class(c) => crate::mir::DescAsk::Class(c.clone()),
                    other => crate::mir::DescAsk::Exact(other.clone()),
                };
                let is = self.into_temp(RValue::DescIs { value: value.clone(), ask, tag: self.desc_tag(of) }, Ty::Bool, Repr::Int);
                let next = self.fresh();
                if route_to_boxed(&source) {
                    if is_plain_fn(&source) {
                        any_fn_ok = true;
                        self.terminate(Term::If { cond: is, then: fn_ok, else_: next });
                    } else {
                        any_boxed = true;
                        self.terminate(Term::If { cond: is, then: boxed, else_: next });
                    }
                    self.start(next);
                    continue;
                }
                let adapt = self.fresh();
                self.terminate(Term::If { cond: is, then: adapt, else_: next });
                self.start(adapt);
                let got = self.tagged_member_read(of, &source, value.clone(), Repr::F64);
                let (rv, _, _) = self.witness(RValue::Use(got), source, Repr::F64, shape, &want, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(next);
            }
        }
        for (member, subs) in below {
            let Ty::Class(base) = &member else { continue };
            let is = self.narrow_test(&value, of, &member).unwrap_or(Operand::Const(Const::Bool(false)));
            let (held, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: held, else_: next });
            self.start(held);
            let got = self.tagged_member_read(of, &member, value.clone(), Repr::F64);
            for sub in subs {
                let test = RValue::IsInstance { value: got.clone(), base: base.clone(), class: sub.clone() };
                let test = self.into_temp(test, Ty::Bool, Repr::Int);
                let (this, other) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: test, then: this, else_: other });
                self.start(this);
                let (rv, _, _) = self.witness(RValue::Use(got.clone()), Ty::Class(sub), Repr::F64, shape, &want, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(other);
            }
            self.terminate(Term::Goto(next));
            self.start(next);
        }
        if by_name
            && matches!(of, Ty::Sum(_))
            && let Some(members) = self.a.tagged_members(of).map(|ms| ms.to_vec())
        {
            for member in members {
                if !matches!(member, Ty::Symbol | Ty::UniqueSym(_)) || handled_non_desc.contains(&member) {
                    continue;
                }
                let is = self.narrow_test(&value, of, &member).unwrap_or(Operand::Const(Const::Bool(false)));
                let not_sym = self.fresh();
                any_boxed = true;
                self.terminate(Term::If { cond: is, then: boxed, else_: not_sym });
                self.start(not_sym);
            }
        }
        // A direct `Ty::Iface(other)` member of a `Ty::Sum` may wrap an
        // underlying runtime value (such as a `Record<string, unknown>` or
        // class) that satisfies `want` even when `other` does not statically
        // satisfy `shape` (e.g. Effect's `Primitive | Effect | Yield` narrowed
        // to `Primitive`). Unwrap it to `Ty::Unknown` and delegate to
        // `unbox_interface(Ty::Unknown -> want)` so valid receivers succeed and
        // invalid ones still trap with `ts_unknown_cast`.
        if matches!(of, Ty::Sum(_))
            && let Some(members) = self.a.tagged_members(of).map(|ms| ms.to_vec())
        {
            for member in members {
                if !matches!(member, Ty::Iface(other) if other != shape)
                    || handled_non_desc.contains(&member)
                    || !self.can_widen_to_unknown(&member)
                {
                    continue;
                }
                let is = self.narrow_test(&value, of, &member).unwrap_or(Operand::Const(Const::Bool(false)));
                let (adapt, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is, then: adapt, else_: next });
                self.start(adapt);
                let got = self.tagged_member_read(of, &member, value.clone(), Repr::F64);
                let (unk_rv, unk_ty, unk_r) = self.convert(RValue::Use(got), member, Repr::F64, &Ty::Unknown, Repr::F64);
                let unk = self.materialise(unk_rv, unk_ty, unk_r);
                let (rv, _, _) = self.unbox_interface(unk, &Ty::Unknown, shape, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(next);
            }
        }
        self.terminate(Term::Goto(fail_bb));
        self.start(fail_bb);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(boxed);
        if any_boxed {
            let (rv, t, r) = self.convert(RValue::Use(value.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let cell = self.materialise(rv, t, r);
            let (rv, _, _) = self.witness(RValue::Use(cell), Ty::Unknown, Repr::F64, shape, &want, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        } else {
            self.terminate(Term::Unreachable);
        }
        self.start(fn_ok);
        if any_fn_ok {
            // Keep `vt.<shape>.unknown` registered (and live via `mir.rs`) so
            // `Callee::Bound`'s `closure_inline_lid` default arm can forward any
            // runtime `sig_desc` (such as `Scale`) to `vt.<shape>.unknown` while
            // returning the unwrapped `TsClosureRef *` with zero heap allocation.
            let unk_vt = format!("vt.{shape}.unknown");
            self.ensure_witness_table(&unk_vt, &Ty::Unknown, shape);
            let fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
            let owned_fn = self.into_temp(
                RValue::SumGet {
                    value: value.clone(),
                    ty: fn_ty.clone(),
                    slot: crate::ty::SumSlot::Desc,
                },
                fn_ty.clone(),
                Repr::F64,
            );
            let (rv, _, _) = self.witness(RValue::Use(owned_fn), fn_ty, Repr::F64, shape, &want, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        } else {
            self.terminate(Term::Unreachable);
        }
        self.start(join);
        (RValue::Use(Operand::Copy(Place::Local(out))), want, repr)
    }

    /// A function out of a described box, at the signature the position
    /// names. Outlined once per `(of, target)` pair so call sites never repeat
    /// the switch over every boxed function signature.
    pub(in crate::build) fn unbox_function(&mut self, value: Operand, of: &Ty, target: &crate::ty::FnTy, repr: Repr) -> (RValue, Ty, Repr) {
        let want = Ty::Fn(Arc::new(target.clone()));
        // Normalize any `Ty::Sum(_)` holding `Ty::Described` (without its own
        // direct `Ty::Fn` slot) into `Ty::Unknown` by retagging the described
        // box from the sum's tag to `Ty::Unknown`'s tag, so all sums share the
        // single `Ty::Unknown` `ts.unbox.fn` helper for `target`.
        let (value, of_norm) = if !target.construct
            && matches!(of, Ty::Sum(_))
            && !self.a.tagged_members(of).is_some_and(|ms| ms.iter().any(|m| matches!(m, Ty::Fn(_))))
            && let Some((_, sum_tag)) = self.a.slot_of(of, &Ty::Described)
            && let Some((_, unk_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Described)
        {
            let unk = self.temp(Ty::Unknown, Repr::F64);
            let held_tag = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
            let is_desc = self.into_temp(
                RValue::Binary(BinOp::Eq, held_tag, Operand::Const(Const::Int(i64::from(sum_tag)))),
                Ty::Bool,
                Repr::Int,
            );
            let non_null = self.into_temp(
                RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let non_undef = self.into_temp(
                RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let (retag_bb, other_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: both, then: retag_bb, else_: other_bb });
            self.start(retag_bb);
            let bare = self.into_temp(
                RValue::SumGet { value, ty: Ty::Described, slot: crate::ty::SumSlot::Ptr },
                Ty::Described,
                Repr::F64,
            );
            self.emit(StmtKind::Assign(
                Place::Local(unk),
                RValue::SumNew {
                    tag: unk_tag,
                    slot: crate::ty::SumSlot::Ptr,
                    value: bare,
                    desc: None,
                    on_stack: false,
                },
            ));
            self.terminate(Term::Goto(join_bb));
            self.start(other_bb);
            self.emit(StmtKind::Assign(Place::Local(unk), RValue::Use(Operand::Const(Const::Undef))));
            self.terminate(Term::Goto(join_bb));
            self.start(join_bb);
            (Operand::Copy(Place::Local(unk)), Ty::Unknown)
        } else {
            (value, of.clone())
        };
        let unboxer = self.fn_unboxer(&of_norm, target);
        let call = self.user_call(unboxer, vec![value], want.clone(), Repr::F64);
        let (rv, _, _) = self.convert(call, want.clone(), Repr::F64, &want, repr);
        (rv, want, repr)
    }

    /// Outlined helper that widens a `Ty::Union(u)` into `Ty::Unknown` by
    /// dispatching on its runtime variant and widening the concrete member so
    /// inline objects stay zero-alloc and preserve their exact descriptor id.
    fn union_to_unknown(&mut self, u: u32) -> R<String> {
        let name = format!("ts.union.box.{u}");
        if !self.lifted.insert(name.clone()) {
            return Ok(name);
        }
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        let union_ty = Ty::Union(u);
        let arg = self.body.new_local(union_ty.clone(), Repr::F64, None);
        self.body.params.push(arg);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let val = Operand::Copy(Place::Local(arg));
            let (rv, ty, repr) = self.dispatch_members(
                val,
                &union_ty,
                Ty::Unknown,
                Repr::F64,
                Span::default(),
                |b, member_val, member| {
                    Ok(b.convert(RValue::Use(member_val), member, Repr::F64, &Ty::Unknown, Repr::F64))
                },
            )?;
            let out = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(out)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        if let Err(e) = built {
            self.lifted.remove(&name);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    fn fn_unboxer(&mut self, of: &Ty, target: &crate::ty::FnTy) -> String {
        let target = if target.construct {
            target.clone()
        } else {
            Self::canonical_fn_key(target, false)
        };
        let key = (of.clone(), target.clone(), target.this_param.as_deref().cloned());
        if let Some(name) = self.fn_unboxers.get(&key) {
            return name.clone();
        }
        let name = format!("ts.unbox.fn.{}", self.fn_unboxers.len());
        self.fn_unboxers.insert(key, name.clone());
        if target.construct && *of == Ty::Unknown {
            self.deferred_ctor_unboxers.push((name.clone(), of.clone(), target));
            return name;
        }
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::FnUnbox {
                name: name.clone(),
                of: of.clone(),
                target,
                wr: Repr::F64,
            });
            return name;
        }
        let body = self.build_fn_unbox_body(&name, of, &target, Repr::F64);
        self.extra.push(body);
        name
    }

    fn erased_fixed_sig(k: usize, has_this: bool) -> crate::ty::FnTy {
        crate::ty::FnTy {
            params: vec![Ty::Unknown; k],
            ret: Ty::Unknown,
            properties: None,
            construct: false,
            callable_constructor: false,
            abstract_construct: false,
            min_args: 0,
            rest: false,
            overloads: None,
            any: false,
            this_param: has_this.then(|| Arc::new(Ty::Any)),
        }
    }

    fn parse_erased_fixed_name(name: &str) -> Option<(usize, bool)> {
        if let Some(rest) = name.strip_prefix("ts.fn.to_erased.this.") {
            return rest.parse::<usize>().ok().filter(|&k| k <= 5).map(|k| (k, true));
        }
        if let Some(rest) = name.strip_prefix("ts.fn.to_erased.") {
            return rest.parse::<usize>().ok().filter(|&k| k <= 5).map(|k| (k, false));
        }
        None
    }

    fn fn_to_erased_fixed_helper(&mut self, k: usize, has_this: bool) -> R<String> {
        let name = if has_this {
            format!("ts.fn.to_erased.this.{k}")
        } else {
            format!("ts.fn.to_erased.{k}")
        };
        if !self.shared_vt_stubs.insert(name.clone()) {
            return Ok(name);
        }
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::FnToErased { name: name.clone() });
            return Ok(name);
        }
        match self.build_fn_to_erased_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.shared_vt_stubs.remove(&name);
                Err(e)
            }
        }
    }

    fn fn_to_erased_helper(&mut self) -> R<String> {
        if let Some(name) = &self.fn_to_erased_helper {
            return Ok(name.clone());
        }
        let name = "ts.fn.to_erased".to_string();
        self.fn_to_erased_helper = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::FnToErased { name: name.clone() });
            return Ok(name);
        }
        match self.build_fn_to_erased_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.fn_to_erased_helper = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_fn_to_erased_body(&mut self, name: &str) -> R<Body> {
        let fixed_spec = Self::parse_erased_fixed_name(name);
        let erased_sig = match fixed_spec {
            Some((k, has_this)) => Self::erased_fixed_sig(k, has_this),
            None => crate::ty::FnTy::any_fn_with_this(),
        };
        let erased_ty = Ty::Fn(Arc::new(erased_sig.clone()));
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (erased_ty.clone(), Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let value = Operand::Copy(Place::Local(input));
        let out = self.temp(erased_ty.clone(), Repr::F64);
        let join = self.fresh();
        let default = self.fresh();
        let use_all = !self.defer_witnesses
            || self.live_descs_filter.is_none()
            || self.erased_fn_all.contains(name);

        let tag = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
        let boxed = Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown))));
        let is = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed), Ty::Bool, Repr::Int);
        let present = self.into_temp(
            RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is, present), Ty::Bool, Repr::Int);
        let read = self.fresh();
        self.terminate(Term::If { cond: both, then: read, else_: default });
        self.start(read);

        let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
        let matched: Vec<(i64, Ty)> = self
            .live_described_ids()
            .filter(|(_, ty)| {
                let Ty::Fn(sig) = ty else { return false };
                if !use_all && !self.erased_fn_sources.get(name).is_some_and(|s| s.contains(ty)) {
                    return false;
                }
                if !self.can_erase_fn(sig) {
                    return false;
                }
                fixed_spec.is_none() || !sig.rest
            })
            .map(|(i, ty)| (i, ty.clone()))
            .collect();

        // Share one identity block across all ABI-compatible / elided function
        // descriptors, and one block per distinct canonical adapter key, so
        // `ts.fn.to_erased.*` does not duplicate `SumGet` + `RValue::Closure`
        // for every source signature that resolves to the same adapter.
        type AdapterKey = (
            crate::ty::FnTy,
            crate::ty::FnTy,
            usize,
            usize,
            Option<Ty>,
            Option<Ty>,
        );
        let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(matched.len());
        let mut identity_bb: Option<BlockId> = None;
        let mut adapter_blocks: HashMap<AdapterKey, BlockId> = HashMap::default();
        let mut adapter_plan: Vec<(BlockId, Ty)> = Vec::new();
        for (id_val, ty) in matched {
            let is_identity = match &ty {
                Ty::Fn(sig) => {
                    crate::ty::fn_abi_same(sig, &erased_sig, self.a.target)
                        || self.try_elide_fn_adapter(sig, &erased_sig)
                }
                _ => continue,
            };
            if is_identity {
                let bb = *identity_bb.get_or_insert_with(|| self.fresh());
                arms.push((Const::Int(id_val), bb));
            } else {
                let key: AdapterKey = {
                    let Ty::Fn(sig) = &ty else { unreachable!("matched fn desc") };
                    let (src_key, dst_key) = if sig.construct || erased_sig.construct {
                        ((**sig).clone(), erased_sig.clone())
                    } else {
                        (Self::canonical_fn_key(sig, true), Self::canonical_fn_key(&erased_sig, true))
                    };
                    let min_src = src_key.min_args;
                    let min_dst = dst_key.min_args;
                    let this_src = src_key.this_param.as_deref().cloned();
                    let this_dst = dst_key.this_param.as_deref().cloned();
                    (src_key, dst_key, min_src, min_dst, this_src, this_dst)
                };
                let bb = match adapter_blocks.get(&key) {
                    Some(&bb) => bb,
                    None => {
                        let bb = self.fresh();
                        adapter_blocks.insert(key, bb);
                        adapter_plan.push((bb, ty));
                        bb
                    }
                };
                arms.push((Const::Int(id_val), bb));
            }
        }
        self.terminate(Term::Switch { scrutinee: id, arms, default });

        if let Some(bb) = identity_bb {
            self.start(bb);
            let raw = RValue::SumGet {
                value: value.clone(),
                ty: erased_ty.clone(),
                slot: crate::ty::SumSlot::Desc,
            };
            let raw = self.into_temp(raw, erased_ty.clone(), Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(raw)));
            self.terminate(Term::Goto(join));
        }
        for (bb, ty) in adapter_plan {
            self.start(bb);
            let raw = RValue::SumGet {
                value: value.clone(),
                ty: ty.clone(),
                slot: crate::ty::SumSlot::Desc,
            };
            let raw = self.into_temp(raw, ty.clone(), Repr::F64);
            let Ty::Fn(sig) = &ty else { unreachable!("matched fn desc") };
            let rv = self
                .fn_adapter(
                    RValue::Use(raw),
                    (**sig).clone(),
                    erased_sig.clone(),
                    &erased_ty,
                    Repr::F64,
                )
                .0;
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        }

        self.start(default);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(join);
        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        Ok(body)
    }

    fn adopt_empty_collection(&mut self, value: &Operand, ty: &Ty) {
        let (kind, kops, vops) = match ty.inner() {
            Ty::Map(bk, bv)
                if **bk != Ty::Never
                    && **bv != Ty::Never
                    && !(matches!(bk.inner(), Ty::Unknown | Ty::Any)
                        && matches!(bv.inner(), Ty::Unknown | Ty::Any)) =>
            {
                let kind = crate::build::lower::collection::key_kind(bk);
                let kops = if kind == 2 || bk.is_bool() {
                    super::elem_ops_operand(bk)
                } else {
                    Operand::Const(Const::Undef)
                };
                (kind, kops, super::elem_ops_operand(bv))
            }
            Ty::Set(be)
                if **be != Ty::Never && !matches!(be.inner(), Ty::Unknown | Ty::Any) =>
            {
                let kind = crate::build::lower::collection::key_kind(be);
                let kops = if kind == 2 || be.is_bool() {
                    super::elem_ops_operand(be)
                } else {
                    Operand::Const(Const::Undef)
                };
                (kind, kops, super::elem_ops_operand(&Ty::Void))
            }
            _ => return,
        };
        let adopt = self.rt_call(
            "ts_map_adopt_kind",
            vec![value.clone(), Operand::Const(Const::Int(kind)), kops, vops],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(adopt));
    }

    pub(in crate::build) fn can_widen_to_unknown(&self, ty: &Ty) -> bool {
        self.can_widen_to_unknown_depth(ty, 0)
    }

    fn can_widen_to_unknown_depth(&self, ty: &Ty, depth: u8) -> bool {
        if depth > 8 {
            return false;
        }
        let inner = ty.inner();
        match inner {
            Ty::Void | Ty::Undef | Ty::Null | Ty::Unknown | Ty::Any | Ty::Never => true,
            Ty::Iface(_) => true,
            Ty::Bool
            | Ty::BoolLit(_)
            | Ty::Num
            | Ty::NumSet(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_) => self.tagged_member_for(&Ty::Unknown, inner).is_some(),
            Ty::Array(elem) => {
                self.tagged_member_for(&Ty::Unknown, &Ty::Array(Arc::new(Ty::Unknown))).is_some()
                    && self.can_widen_to_unknown_depth(elem, depth + 1)
            }
            Ty::Tuple(parts) => {
                self.a.tuple_shape.contains_key(parts.as_slice())
                    && self.tagged_member_for(&Ty::Unknown, &Ty::Array(Arc::new(Ty::Unknown))).is_some()
                    && parts.iter().all(|p| self.can_widen_to_unknown_depth(p, depth + 1))
            }
            Ty::Dict(val) => {
                self.tagged_member_for(&Ty::Unknown, &Ty::Dict(Arc::new(Ty::Unknown))).is_some()
                    && self.can_widen_to_unknown_depth(val, depth + 1)
            }
            Ty::Sum(s) => self.a.sums[*s as usize]
                .members
                .iter()
                .all(|m| *m == Ty::Described || self.can_widen_to_unknown_depth(m, depth + 1)),
            Ty::Union(u) => {
                self.tagged_member_for(&Ty::Unknown, &Ty::Described).is_some()
                    && self.a.unions[*u as usize].members.iter().all(|(_, owner)| {
                        matches!(owner, FieldOwner::Shape(_) | FieldOwner::Class(_))
                    })
            }
            Ty::Map(k, v) => {
                self.tagged_member_for(&Ty::Unknown, inner).is_some()
                    && self.can_widen_to_unknown_depth(k, depth + 1)
                    && self.can_widen_to_unknown_depth(v, depth + 1)
            }
            Ty::Set(e) => {
                self.tagged_member_for(&Ty::Unknown, inner).is_some()
                    && self.can_widen_to_unknown_depth(e, depth + 1)
            }
            Ty::Error | Ty::Module(_) | Ty::Awaitable(_) => false,
            other => crate::ty::boxable(other) && self.tagged_member_for(&Ty::Unknown, other).is_some(),
        }
    }

    pub(in crate::build) fn can_narrow_from_unknown(&self, ty: &Ty) -> bool {
        self.can_narrow_from_unknown_depth(ty, 0)
    }

    fn can_narrow_from_unknown_depth(&self, ty: &Ty, depth: u8) -> bool {
        if depth > 8 {
            return false;
        }
        let inner = ty.inner();
        match inner {
            Ty::Void | Ty::Undef | Ty::Null | Ty::Unknown | Ty::Any | Ty::Never => true,
            Ty::Iface(_) => true,
            Ty::Bool
            | Ty::BoolLit(_)
            | Ty::Num
            | Ty::NumSet(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_) => self.tagged_member_for(&Ty::Unknown, inner).is_some(),
            Ty::Shape(s) => {
                self.tagged_member_for(&Ty::Unknown, inner).is_some()
                    && (self.a.shapes[*s as usize].iface
                        || self.tagged_member_for(&Ty::Unknown, &Ty::Dict(Arc::new(Ty::Unknown))).is_some())
            }
            Ty::Array(elem) => {
                self.tagged_member_for(&Ty::Unknown, &Ty::Array(Arc::new(Ty::Unknown))).is_some()
                    && self.can_narrow_from_unknown_depth(elem, depth + 1)
            }
            Ty::Tuple(parts) => {
                self.a.tuple_shape.contains_key(parts.as_slice())
                    && self.tagged_member_for(&Ty::Unknown, &Ty::Array(Arc::new(Ty::Unknown))).is_some()
                    && parts.iter().all(|p| self.can_narrow_from_unknown_depth(p, depth + 1))
            }
            Ty::Dict(val) => {
                self.tagged_member_for(&Ty::Unknown, &Ty::Dict(Arc::new(Ty::Unknown))).is_some()
                    && self.can_narrow_from_unknown_depth(val, depth + 1)
            }
            Ty::Sum(s) => self.a.sums[*s as usize]
                .members
                .iter()
                .all(|m| *m == Ty::Described || self.can_narrow_from_unknown_depth(m, depth + 1)),
            Ty::Union(_) => {
                self.tagged_member_for(&Ty::Unknown, &Ty::Described).is_some()
                    && self.tagged_member_for(&Ty::Unknown, &Ty::Dict(Arc::new(Ty::Unknown))).is_some()
            }
            Ty::Error | Ty::Module(_) | Ty::Awaitable(_) => false,
            other => crate::ty::boxable(other) && self.tagged_member_for(&Ty::Unknown, other).is_some(),
        }
    }

    fn preserves_identity_through_unknown(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Array(elem) => {
                matches!(elem.inner(), Ty::Unknown | Ty::Any)
                    || (!ty.is_opt()
                        && self.is_ptr_array_elem(elem)
                        && crate::ty::describable(elem)
                        && (crate::rt::any_kind(elem, false) != 9
                            || self.is_described_id(elem.inner())))
            }
            Ty::Dict(elem) => matches!(elem.inner(), Ty::Unknown | Ty::Any),
            _ => true,
        }
    }

    /// True if `source` and `target` share the same copied container type at a
    /// matching parameter, `this`, or return position — so routing through
    /// `ts.fn.to_erased` would introduce an unnecessary copy where a direct
    /// adapter preserves reference identity.
    fn shares_copied_container(&self, source: &crate::ty::FnTy, target: &crate::ty::FnTy) -> bool {
        let same_copied = |a: &Ty, b: &Ty| {
            !self.preserves_identity_through_unknown(a) && a.inner() == b.inner()
        };
        if same_copied(&source.ret, &target.ret) {
            return true;
        }
        if let (Some(a), Some(b)) = (source.this_param.as_deref(), target.this_param.as_deref())
            && same_copied(a, b)
        {
            return true;
        }
        let s_fixed = source.params.len() - usize::from(source.rest);
        let t_fixed = target.params.len() - usize::from(target.rest);
        for (a, b) in source.params[..s_fixed].iter().zip(&target.params[..t_fixed]) {
            if same_copied(a, b) {
                return true;
            }
        }
        false
    }

    fn can_erase_fn(&self, sig: &crate::ty::FnTy) -> bool {
        if sig.construct || sig.abstract_construct {
            return false;
        }
        if let Some(tp) = sig.this_param.as_deref()
            && (matches!(tp.inner(), Ty::Sum(_)) || !self.can_narrow_from_unknown(tp))
        {
            return false;
        }
        if !matches!(sig.ret, Ty::Void | Ty::Never) && !self.can_widen_to_unknown(&sig.ret) {
            return false;
        }
        let fixed = sig.params.len() - usize::from(sig.rest);
        if !sig.params[..fixed].iter().all(|p| self.can_narrow_from_unknown(p)) {
            return false;
        }
        if sig.rest {
            let rest_ty = &sig.params[fixed];
            let rest_ok = match rest_ty.peel_opt() {
                Ty::Unknown | Ty::Any => true,
                Ty::Array(elem) => self.can_narrow_from_unknown(elem),
                Ty::ArrayMin(arr, _) => self.can_narrow_from_unknown(arr),
                Ty::Tuple(parts) => parts.iter().all(|p| self.can_narrow_from_unknown(p)),
                Ty::OpenTuple(ot) => {
                    ot.head.iter().all(|p| self.can_narrow_from_unknown(p))
                        && self.can_narrow_from_unknown(&ot.rest)
                }
                _ => false,
            };
            if !rest_ok {
                return false;
            }
        }
        true
    }

    fn can_target_from_erased(&self, target: &crate::ty::FnTy) -> bool {
        if target.construct || target.abstract_construct {
            return false;
        }
        if let Some(tp) = target.this_param.as_deref()
            && !self.can_widen_to_unknown(tp)
        {
            return false;
        }
        if !matches!(target.ret, Ty::Void | Ty::Never) && !self.can_narrow_from_unknown(&target.ret) {
            return false;
        }
        let fixed = target.params.len() - usize::from(target.rest);
        if !target.params[..fixed].iter().all(|p| self.can_widen_to_unknown(p)) {
            return false;
        }
        if target.rest {
            let rest_ty = &target.params[fixed];
            let rest_ok = match rest_ty.peel_opt() {
                Ty::Unknown | Ty::Any => true,
                Ty::Array(elem) => self.can_widen_to_unknown(elem),
                Ty::ArrayMin(arr, _) => self.can_widen_to_unknown(arr),
                Ty::Tuple(parts) => parts.iter().all(|p| self.can_widen_to_unknown(p)),
                Ty::OpenTuple(ot) => {
                    ot.head.iter().all(|p| self.can_widen_to_unknown(p))
                        && self.can_widen_to_unknown(&ot.rest)
                }
                _ => false,
            };
            if !rest_ok {
                return false;
            }
        }
        true
    }

    pub(in crate::build) fn settle_ctor_unboxers(&mut self) {
        while !self.deferred_ctor_unboxers.is_empty() {
            let pending = std::mem::take(&mut self.deferred_ctor_unboxers);
            for (name, of, target) in pending {
                let body = self.build_fn_unbox_body(&name, &of, &target, Repr::F64);
                self.extra.push(body);
            }
        }
    }

    pub(in crate::build) fn build_fn_unbox_body(
        &mut self,
        name: &str,
        of: &Ty,
        target: &crate::ty::FnTy,
        wr: Repr,
    ) -> Body {
        let want = Ty::Fn(Arc::new(target.clone()));
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (want, wr));
        self.body.small = true;
        let input = self.body.new_local(of.clone(), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let (rv, ty, r, has_foreign) =
            self.unbox_function_tests(Operand::Copy(Place::Local(input)), of, target, wr);
        self.fn_unbox_has_foreign.insert(name.to_string(), has_foreign);
        let out = self.materialise(rv, ty, r);
        self.terminate(Term::Return(Some(out)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        body
    }

    /// Whether a class `cls` satisfies an existing `Ty::Iface(view)` in a
    /// program with JavaScript units: either via strict view satisfaction,
    /// via `class_rest_slot` dynamic overflow properties, or via method
    /// parameters whose interface slot defaulted to `null` (e.g.
    /// `System<INIT_OPTIONS = null>`).
    pub(in crate::build) fn class_fits_js_view(&self, cls: &Ty, view: u32) -> bool {
        let mut seen = HashSet::default();
        self.class_fits_js_view_seen(cls, view, &mut seen)
    }

    pub(in crate::build) fn class_directly_fits_js_view(&self, cls: &Ty, view: u32) -> bool {
        let mut seen = HashSet::default();
        self.class_directly_fits_js_view_seen(cls, view, &mut seen)
    }

    fn class_fits_js_view_seen(&self, cls: &Ty, view: u32, seen: &mut HashSet<(Ty, u32)>) -> bool {
        if self.class_directly_fits_js_view_seen(cls, view, seen) {
            return true;
        }
        let Ty::Class(base) = cls.inner() else {
            return false;
        };
        self.a.class_order.iter().any(|k| {
            k.as_str() != base.as_str()
                && !self.a.unbuilt_classes.contains(k)
                && crate::infer::Infer::derives_from(self.a, k, base)
                && self.class_directly_fits_js_view_seen(&Ty::Class(k.clone()), view, seen)
        })
    }

    fn class_directly_fits_js_view_seen(&self, cls: &Ty, view: u32, seen: &mut HashSet<(Ty, u32)>) -> bool {
        if !matches!(cls.inner(), Ty::Class(_)) {
            return false;
        }
        if !seen.insert((cls.inner().clone(), view)) {
            return true;
        }
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let ret_rel = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: false, type_level: false, js_erased: true };
        if ret_rel.compatible(cls, &Ty::Iface(view)) {
            return true;
        }
        if matches!(
            cls.inner(),
            Ty::Class(c)
                if crate::infer::class_rest_slot(self.a, c).is_some()
                    || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
        ) {
            let js_rel = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: true };
            if js_rel.satisfies_view(cls.inner(), view) {
                return true;
            }
        }
        let fields = &self.a.shapes[view as usize].fields;
        !fields.is_empty()
            && fields.iter().all(|f| {
                if let Ty::Fn(want_fn) = f.ty.inner() {
                    match self.a.bound_method(cls, &f.name) {
                        Some(got_fn) => {
                            (want_fn.unbounded_rest() || got_fn.required_count() <= want_fn.positional_count())
                                && (0..got_fn.positional_count().max(want_fn.positional_count())).all(|i| {
                                    match (got_fn.argument_type(i), want_fn.argument_type(i)) {
                                        (Some(x), Some(y)) => {
                                            let compat = ret_rel.compatible(&y, &x) || ret_rel.compatible(&x, &y);
                                            compat
                                                || (y == Ty::Null && (x.inner().is_ptr() || x.inner().is_num()))
                                                || matches!((x.inner(), y.inner()), (Ty::Class(_), Ty::Iface(v) | Ty::Shape(v)) if self.class_fits_js_view_seen(&x, *v, seen))
                                        }
                                        _ => true,
                                    }
                                })
                                && (want_fn.ret == Ty::Void || ret_rel.compatible(&got_fn.ret, &want_fn.ret))
                        }
                        None => f.ty.is_opt() && self.a.data_member(cls, &f.name).is_none(),
                    }
                } else {
                    match self.a.data_member(cls, &f.name) {
                        Some(t) => {
                            ret_rel.compatible(&t, &f.ty)
                                || matches!(
                                    (t.inner(), f.ty.inner()),
                                    (Ty::Array(fe), Ty::Array(te))
                                        if ret_rel.compatible(fe, te)
                                            || matches!(te.inner(), Ty::Iface(v) | Ty::Shape(v) if self.class_fits_js_view_seen(fe, *v, seen))
                                )
                        }
                        None => f.ty.is_opt() && self.a.bound_method(cls, &f.name).is_none(),
                    }
                }
            })
    }

    fn fn_unbox_source_taken(
        &self,
        source: &Ty,
        target: &crate::ty::FnTy,
        want: &Ty,
        has_js: bool,
        relation: &crate::relation::TypeRelation<'_>,
        ret_rel: &crate::relation::TypeRelation<'_>,
    ) -> bool {
        if target.any || relation.compatible(source, want) {
            return true;
        }
        // A constructible class constructor whose instance satisfies
        // the target's return type (including through an existing
        // interface view) can be adapted when every parameter can be
        // read out of the target's parameter without creating a view.
        if target.construct
            && let Ty::Fn(sig) = source
            && sig.construct
        {
            let ret_ok = matches!(target.ret.inner(), Ty::Any | Ty::Unknown)
                || ret_rel.compatible(&sig.ret, &target.ret)
                || self.comparable(&sig.ret, &target.ret)
                || matches!(
                    (sig.ret.inner(), target.ret.inner()),
                    (Ty::Class(s), Ty::Class(t)) if crate::infer::Infer::derives_from(self.a, t, s)
                )
                || matches!(
                    (sig.ret.inner(), target.ret.inner()),
                    (Ty::Class(c), Ty::Dict(_)) if crate::infer::Infer::native_of(self.a, c).is_none()
                )
                || (matches!(
                    sig.ret.inner(),
                    Ty::Class(c) if crate::infer::class_rest_slot(self.a, c).is_some()
                ) && matches!(target.ret.inner(), Ty::Iface(_) | Ty::Shape(_)))
                || (has_js
                    && matches!(sig.ret.inner(), Ty::Class(_))
                    && match target.ret.inner() {
                        Ty::Iface(view) => self.class_fits_js_view(&sig.ret, *view),
                        Ty::Sum(_) => self.a.tagged_members(target.ret.inner()).is_some_and(|members| {
                            members.iter().any(|m| {
                                matches!(m.inner(), Ty::Iface(view) if self.class_fits_js_view(&sig.ret, *view))
                            })
                        }),
                        _ => false,
                    });
            let s_fixed = sig.params.len() - usize::from(sig.rest);
            let t_fixed = target.params.len() - usize::from(target.rest);
            let t_rest_elem = if target.rest {
                target.params.last().map(|r| match r.inner() {
                    Ty::Array(e) => (**e).clone(),
                    _ => Ty::Unknown,
                })
            } else {
                None
            };
            let param_fits = |tp: &Ty, sp: &Ty| -> bool {
                matches!(tp.inner(), Ty::Any | Ty::Unknown)
                    || matches!(sp.inner(), Ty::Any | Ty::Unknown)
                    || relation.compatible(tp, sp)
                    || self.comparable(tp, sp)
                    || (matches!(tp.inner(), Ty::Sum(_))
                        && self.tagged_member_for(tp.inner(), sp.inner()).is_some())
                    || (matches!(tp.inner(), Ty::Sum(_))
                        && matches!(sp.inner(), Ty::Sum(_))
                        && self.a.tagged_members(sp.inner()).is_some_and(|sm| {
                            sm.iter().any(|m| self.tagged_member_for(tp.inner(), m.inner()).is_some())
                        }))
                    || (matches!(sp.inner(), Ty::Iface(_))
                        && (ret_rel.compatible(tp, sp)
                            || (matches!(tp.inner(), Ty::Sum(_))
                                && self.a.tagged_members(tp.inner()).is_some_and(|ms| {
                                    ms.iter().any(|m| {
                                        ret_rel.compatible(m, sp)
                                            || (has_js
                                                && matches!(sp.inner(), Ty::Iface(v) if self.class_fits_js_view(m, *v)))
                                    })
                                }))))
                    || matches!(tp.inner(), Ty::Iface(view) if
                        ret_rel.satisfies_view(sp.inner(), *view)
                        || self.class_fits_js_view(sp, *view)
                        || (matches!(sp.inner(), Ty::Sum(_))
                            && self.a.tagged_members(sp.inner()).is_some_and(|sm| {
                                sm.iter().any(|m| ret_rel.satisfies_view(m, *view) || self.class_fits_js_view(m, *view))
                            })))
                    || matches!((tp.inner(), sp.inner()), (Ty::Class(a), Ty::Class(b)) if crate::infer::Infer::derives_from(self.a, b, a))
            };
            let fixed_ok = sig.params[..s_fixed].iter().enumerate().all(|(i, sp)| {
                let tp = target.params.get(i).filter(|_| i < t_fixed).or(t_rest_elem.as_ref());
                match tp {
                    Some(tp) => param_fits(tp, sp),
                    None => sp.is_opt() || matches!(sp.inner(), Ty::Any | Ty::Unknown),
                }
            });
            let rest_ok = if sig.rest {
                let s_rest_elem = sig
                    .params
                    .last()
                    .map(|r| match r.inner() {
                        Ty::Array(e) => (**e).clone(),
                        _ => Ty::Unknown,
                    })
                    .unwrap_or(Ty::Unknown);
                matches!(s_rest_elem.inner(), Ty::Any | Ty::Unknown)
                    || target.params[s_fixed.min(t_fixed)..t_fixed]
                        .iter()
                        .all(|tp| param_fits(tp, &s_rest_elem))
            } else {
                true
            };
            return ret_ok && fixed_ok && rest_ok;
        }
        // Ordinary JS functions used as constructors (e.g. Effect's
        // `(fn as unknown) as new (...) => T`) can be adapted through
        // `fn_adapter_body`'s `[[Construct]]` wrapper, which allocates
        // `this`, installs `fn.prototype`, and converts the result.
        if target.construct
            && !target.any
            && let Ty::Fn(sig) = source
            && !sig.construct
        {
            let ret_ok = matches!(sig.ret.inner(), Ty::Void | Ty::Undef | Ty::Any | Ty::Unknown)
                || matches!(target.ret.inner(), Ty::Any | Ty::Unknown | Ty::Void)
                || ret_rel.compatible(&sig.ret, &target.ret)
                || self.comparable(&sig.ret, &target.ret);
            if ret_ok {
                let s_fixed = sig.params.len() - usize::from(sig.rest);
                let t_fixed = target.params.len() - usize::from(target.rest);
                let t_rest_elem = if target.rest {
                    target.params.last().map(|r| match r.inner() {
                        Ty::Array(e) => (**e).clone(),
                        _ => Ty::Unknown,
                    })
                } else {
                    None
                };
                let this_ok = match &sig.this_param {
                    None => true,
                    Some(sp) => {
                        sp.is_opt()
                            || matches!(
                                sp.inner(),
                                Ty::Any | Ty::Unknown | Ty::Dict(_) | Ty::Iface(_) | Ty::Shape(_)
                            )
                    }
                };
                let params_ok = this_ok
                    && sig.params[..s_fixed].iter().enumerate().all(|(i, sp)| {
                        let tp = target
                            .params
                            .get(i)
                            .filter(|_| i < t_fixed)
                            .or(t_rest_elem.as_ref());
                        match tp {
                            Some(tp) => {
                                relation.compatible(tp, sp)
                                    || self.comparable(tp, sp)
                                    || (has_js
                                        && ((matches!(tp.inner(), Ty::Sum(_))
                                            && (self.tagged_member_for(tp.inner(), sp.inner()).is_some()
                                                || (matches!(sp.inner(), Ty::Sum(_))
                                                    && self.a.tagged_members(sp.inner()).is_some_and(|sm| {
                                                        sm.iter().any(|m| {
                                                            self.tagged_member_for(tp.inner(), m.inner()).is_some()
                                                        })
                                                    }))))
                                            || matches!(tp.inner(), Ty::Iface(view) if
                                                ret_rel.satisfies_view(sp.inner(), *view)
                                                || self.class_fits_js_view(sp, *view)
                                                || (matches!(sp.inner(), Ty::Sum(_))
                                                    && self.a.tagged_members(sp.inner()).is_some_and(|sm| {
                                                        sm.iter().any(|m| {
                                                            ret_rel.satisfies_view(m, *view)
                                                                || self.class_fits_js_view(m, *view)
                                                        })
                                                    })))
                                            || matches!((tp.inner(), sp.inner()), (Ty::Class(a), Ty::Class(b)) if crate::infer::Infer::derives_from(self.a, b, a))))
                            }
                            None => sp.is_opt() || matches!(sp.inner(), Ty::Any | Ty::Unknown),
                        }
                    });
                if params_ok {
                    return true;
                }
            }
        }
        // Callbacks stored through `as any` / dispatch tables often
        // widen or narrow a union/sum/interface parameter or return
        // type (e.g. Effect's `makePrimitiveProto` returning `as any`
        // as `Primitive`), which the function adapter narrows cleanly
        // at call time with runtime checks.
        if !target.construct
            && let Ty::Fn(sig) = source
            && !sig.construct
        {
            let ret_ok = matches!(target.ret.inner(), Ty::Any | Ty::Unknown | Ty::Void)
                || matches!(sig.ret.inner(), Ty::Any | Ty::Unknown)
                || ret_rel.compatible(&sig.ret, &target.ret)
                || self.comparable(&sig.ret, &target.ret);
            if ret_ok {
                let s_fixed = sig.params.len() - usize::from(sig.rest);
                let t_fixed = target.params.len() - usize::from(target.rest);
                let t_rest_elem = if target.rest {
                    target.params.last().map(|r| match r.inner() {
                        Ty::Array(e) => (**e).clone(),
                        _ => Ty::Unknown,
                    })
                } else {
                    None
                };
                let this_ok = match (&sig.this_param, &target.this_param) {
                    (None, _) => true,
                    (Some(sp), Some(tp)) => {
                        matches!(tp.inner(), Ty::Any | Ty::Unknown)
                            || matches!(sp.inner(), Ty::Any | Ty::Unknown)
                            || relation.compatible(tp, sp)
                            || self.comparable(tp, sp)
                    }
                    (Some(sp), None) => {
                        sp.is_opt()
                            || matches!(sp.inner(), Ty::Any | Ty::Unknown)
                            || self.can_narrow_from_unknown(sp)
                    }
                };
                let params_ok = this_ok
                    && sig.params[..s_fixed].iter().enumerate().all(|(i, sp)| {
                        let tp = target
                            .params
                            .get(i)
                            .filter(|_| i < t_fixed)
                            .or(t_rest_elem.as_ref());
                        match tp {
                            Some(tp) => {
                                relation.compatible(tp, sp)
                                    || self.comparable(tp, sp)
                                    || (has_js
                                        && ((matches!(tp.inner(), Ty::Sum(_))
                                            && (self.tagged_member_for(tp.inner(), sp.inner()).is_some()
                                                || (matches!(sp.inner(), Ty::Sum(_))
                                                    && self.a.tagged_members(sp.inner()).is_some_and(|sm| {
                                                        sm.iter().any(|m| {
                                                            self.tagged_member_for(tp.inner(), m.inner()).is_some()
                                                        })
                                                    }))))
                                            || matches!(tp.inner(), Ty::Iface(view) if
                                                ret_rel.satisfies_view(sp.inner(), *view)
                                                || self.class_fits_js_view(sp, *view)
                                                || (matches!(sp.inner(), Ty::Sum(_))
                                                    && self.a.tagged_members(sp.inner()).is_some_and(|sm| {
                                                        sm.iter().any(|m| {
                                                            ret_rel.satisfies_view(m, *view)
                                                                || self.class_fits_js_view(m, *view)
                                                        })
                                                    })))
                                            || matches!((tp.inner(), sp.inner()), (Ty::Class(a), Ty::Class(b)) if crate::infer::Infer::derives_from(self.a, b, a))))
                            }
                            None => sp.is_opt() || matches!(sp.inner(), Ty::Any | Ty::Unknown),
                        }
                    });
                if params_ok {
                    return true;
                }
            }
        }
        false
    }

    /// Whether any newly live function descriptor in `delta_ids` is admitted by
    /// `unbox_function_candidates` for `target`.
    pub(in crate::build) fn fn_unbox_delta_matches(
        &self,
        target: &crate::ty::FnTy,
        delta_ids: &[i64],
        desc_list: &[Ty],
    ) -> bool {
        if delta_ids.is_empty() {
            return false;
        }
        if target.any {
            return true;
        }
        let want = Ty::Fn(Arc::new(target.clone()));
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let has_js = self.graph.units.iter().any(|u| u.program.source_type.is_javascript());
        let relation = crate::relation::TypeRelation {
            a: self.a,
            boxed: &boxed,
            assuming: &assuming,
            widened: &widened,
            viewed: &viewed,
            no_views: true,
            type_level: false,
            js_erased: false,
        };
        let ret_rel = crate::relation::TypeRelation {
            a: self.a,
            boxed: &boxed,
            assuming: &assuming,
            widened: &widened,
            viewed: &viewed,
            no_views: false,
            type_level: false,
            js_erased: false,
        };
        delta_ids.iter().any(|&id| {
            let Some(source) = desc_list.get(id as usize) else { return false };
            matches!(source, Ty::Fn(_))
                && *source != want
                && self.fn_unbox_source_taken(source, target, &want, has_js, &relation, &ret_rel)
        })
    }

    fn unbox_function_candidates(&self, of: &Ty, target: &crate::ty::FnTy) -> (Vec<Ty>, Vec<Ty>, bool) {
        let want = Ty::Fn(Arc::new(target.clone()));
        let boxed = std::cell::RefCell::default();
            let assuming = std::cell::RefCell::default();
            let widened = std::cell::RefCell::default();
            let viewed = std::cell::RefCell::default();
            let has_js = self.graph.units.iter().any(|u| u.program.source_type.is_javascript());
            let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: false };
            let ret_rel = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: false, type_level: false, js_erased: false };
            let mut candidates: Vec<Ty> = self
                .live_described_ids()
                .filter(|(_, source)| matches!(source, Ty::Fn(_)) && **source != want)
                .map(|(_, source)| source.clone())
                .collect();
            if target.construct && *of == Ty::Unknown {
                for (src, dst, ..) in self.fn_adapters.keys() {
                    if src.construct && dst == target {
                        let ctor = Ty::Fn(Arc::new(src.clone()));
                        if ctor != want && !candidates.contains(&ctor) {
                            candidates.push(ctor);
                        }
                    }
                }
                if let Ty::Iface(view) = target.ret.inner() {
                    for w in self.witnesses.values() {
                        if w.view == Some(*view)
                            && let Ty::Class(k) = w.receiver.inner()
                            && self.a.class_values.contains(k)
                            && let Some(ci) = self.a.classes.get(k)
                            && !self.a.unbuilt_classes.contains(k)
                            && !self.a.synth_errors.iter().any(|e| e == k)
                            && crate::infer::Infer::native_of(self.a, k).is_none()
                            && (target.rest || ci.ctor.as_ref().map_or(0, Vec::len) <= target.params.len())
                        {
                            let ctor = Ty::Fn(Arc::new(ci.constructor_type()));
                            if ctor != want && !candidates.contains(&ctor) {
                                candidates.push(ctor);
                            }
                        }
                    }
                }
            }
            let functions = || candidates.iter();
            let taken = |source: &Ty| {
                self.fn_unbox_source_taken(source, target, &want, has_js, &relation, &ret_rel)
            };
            let abi_layout_same = |a: &Ty, b: &Ty| -> bool {
                relation.same_word(a, b)
                    || matches!((a.inner(), b.inner()), (Ty::Class(c1), Ty::Class(c2))
                        if crate::infer::Infer::derives_from(self.a, c1, c2)
                            || crate::infer::Infer::derives_from(self.a, c2, c1))
            };
            let fn_layout_same = |sig: &crate::ty::FnTy, dst: &crate::ty::FnTy| -> bool {
                let this_ok = match (&sig.this_param, &dst.this_param) {
                    (None, None) => true,
                    (Some(x), Some(y)) => abi_layout_same(x, y),
                    _ => false,
                };
                let ret_ok = (matches!(dst.ret, Ty::Void | Ty::Never)
                    && !self.a.target.wasm
                    && !crate::mir::rc_managed(&sig.ret))
                    || abi_layout_same(&sig.ret, &dst.ret);
                this_ok
                    && ret_ok
                    && sig.params.iter().zip(&dst.params).all(|(x, y)| abi_layout_same(x, y))
            };
            let mut adapt = Vec::new();
            let mut same = Vec::new();
            let mut foreign = false;
            for source in functions() {
                if !taken(source) {
                    foreign = true;
                } else if let Ty::Fn(signature) = source
                    && ((target.construct && !signature.construct)
                        || !crate::ty::fn_abi_same(signature, target, self.a.target)
                        || !fn_layout_same(signature, target))
                {
                    adapt.push(source.clone());
                } else {
                    same.push(source.clone());
                }
            }
            (adapt, same, foreign)
    }

    fn unbox_function_tests(&mut self, value: Operand, of: &Ty, target: &crate::ty::FnTy, repr: Repr) -> (RValue, Ty, Repr, bool) {
        let want = Ty::Fn(Arc::new(target.clone()));
        let (raw_sources, mut abi_same, has_foreign) = self.unbox_function_candidates(of, target);
        // Sources whose adapter can be elided completely share `direct_hit`
        // (zero closure allocation) whenever `want` lives in `SumSlot::Desc`.
        let direct_desc_only = self.a.slot_of(of, &want).is_none();
        let mut sources = Vec::with_capacity(raw_sources.len());
        for source in raw_sources {
            if direct_desc_only
                && let Ty::Fn(sig) = &source
                && self.try_elide_fn_adapter(sig, target)
            {
                abi_same.push(source);
            } else {
                sources.push(source);
            }
        }
        if sources.is_empty() && !has_foreign {
            let got = self.tagged_member_read(of, &want, value, repr);
            return (RValue::Use(got), want, repr, has_foreign);
        }
        let out = self.temp(want.clone(), repr);
        let join = self.fresh();
        let tag = self.desc_tag(of);
        let desc_len = (self.cached_described_ids.len() + self.fresh_descs.len()) as i64;
        let direct_hit = self.fresh();
        let mut switch_arms: Vec<(Const, BlockId)> = Vec::new();
        let mut adapt_plan: Vec<(BlockId, Ty, crate::ty::FnTy)> = Vec::new();
        let mut fresh_adapt: Vec<(Ty, BlockId)> = Vec::new();
        let mut fresh_erased: Vec<Ty> = Vec::new();
        let mut fresh_erased_fixed: Vec<Ty> = Vec::new();
        let mut fresh_direct: Vec<Ty> = Vec::new();
        let mut seen_ids: HashSet<i64> = HashSet::default();
        // Deduplicate adapted arms by canonical `AdapterKey` (mirroring
        // `fn_adapter` and `build_fn_to_erased_body`) so all descriptors that
        // map to the same canonical adapter share one direct block, and only
        // fall back to `ts.fn.to_erased*` when >16 distinct adapter keys exist.
        type AdapterKey = (
            crate::ty::FnTy,
            crate::ty::FnTy,
            usize,
            usize,
            Option<Ty>,
            Option<Ty>,
        );
        let adapter_key_for = |sig: &crate::ty::FnTy| -> AdapterKey {
            let (src_key, dst_key) = if sig.construct || target.construct {
                (sig.clone(), target.clone())
            } else {
                (Self::canonical_fn_key(sig, true), Self::canonical_fn_key(target, true))
            };
            let min_src = src_key.min_args;
            let min_dst = dst_key.min_args;
            let this_src = src_key.this_param.as_deref().cloned();
            let this_dst = dst_key.this_param.as_deref().cloned();
            (src_key, dst_key, min_src, min_dst, this_src, this_dst)
        };
        let distinct_adapter_keys: usize = {
            let mut keys: HashSet<AdapterKey> = HashSet::default();
            for source in &sources {
                if let Ty::Fn(sig) = source {
                    keys.insert(adapter_key_for(sig));
                }
            }
            keys.len()
        };
        const MAX_DIRECT_ADAPTER_KEYS: usize = 16;
        let erased_sig = crate::ty::FnTy::any_fn_with_this();
        let use_erased = !target.construct
            && distinct_adapter_keys > MAX_DIRECT_ADAPTER_KEYS
            && self.can_target_from_erased(target);
        let fixed_erased_spec: Option<(usize, bool)> = if use_erased
            && !target.rest
            && target.params.len() <= 5
        {
            Some((target.params.len(), target.this_param.is_some()))
        } else {
            None
        };
        let mut adapter_blocks: HashMap<AdapterKey, BlockId> = HashMap::default();
        let mut adapt_erased: Option<BlockId> = None;
        let mut adapt_erased_fixed: Option<BlockId> = None;
        let mut erased_routed: Vec<Ty> = Vec::new();
        let mut erased_fixed_routed: Vec<Ty> = Vec::new();
        for source in sources {
            let Ty::Fn(signature) = &source else { continue };
            let erasable = use_erased
                && self.can_erase_fn(signature)
                && !self.shares_copied_container(signature, target);
            let erasable_fixed = erasable && fixed_erased_spec.is_some() && !signature.rest;
            if let Some(id_val) = self.known_desc_id(&source) {
                if seen_ids.insert(id_val) {
                    if erasable_fixed {
                        let b = *adapt_erased_fixed.get_or_insert_with(|| self.fresh());
                        switch_arms.push((Const::Int(id_val), b));
                        erased_fixed_routed.push(source);
                    } else if erasable {
                        let b = *adapt_erased.get_or_insert_with(|| self.fresh());
                        switch_arms.push((Const::Int(id_val), b));
                        erased_routed.push(source);
                    } else {
                        let key = adapter_key_for(signature);
                        let b = *adapter_blocks.entry(key).or_insert_with(|| {
                            let bb = self.fresh();
                            adapt_plan.push((bb, source.clone(), (**signature).clone()));
                            bb
                        });
                        switch_arms.push((Const::Int(id_val), b));
                    }
                }
            } else if erasable_fixed {
                let _ = adapt_erased_fixed.get_or_insert_with(|| self.fresh());
                erased_fixed_routed.push(source.clone());
                fresh_erased_fixed.push(source);
            } else if erasable {
                let _ = adapt_erased.get_or_insert_with(|| self.fresh());
                erased_routed.push(source.clone());
                fresh_erased.push(source);
            } else {
                let key = adapter_key_for(signature);
                let b = *adapter_blocks.entry(key).or_insert_with(|| {
                    let bb = self.fresh();
                    adapt_plan.push((bb, source.clone(), (**signature).clone()));
                    bb
                });
                fresh_adapt.push((source, b));
            }
        }
        if has_foreign {
            for direct in std::iter::once(want.clone()).chain(abi_same) {
                if let Some(id_val) = self.known_desc_id(&direct) {
                    if seen_ids.insert(id_val) {
                        switch_arms.push((Const::Int(id_val), direct_hit));
                    }
                } else {
                    fresh_direct.push(direct);
                }
            }
        }
        let fallback_bb = self.fresh();
        if !switch_arms.is_empty() {
            let held_tag = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
            let is_desc = self.into_temp(
                RValue::Binary(BinOp::Eq, held_tag, Operand::Const(Const::Int(i64::from(tag)))),
                Ty::Bool,
                Repr::Int,
            );
            let non_null = self.into_temp(
                RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let non_undef = self.into_temp(
                RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let read_id = self.fresh();
            self.terminate(Term::If { cond: both, then: read_id, else_: fallback_bb });
            self.start(read_id);
            let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
            let default_bb = if fresh_adapt.is_empty()
                && fresh_erased.is_empty()
                && fresh_erased_fixed.is_empty()
                && fresh_direct.is_empty()
            {
                fallback_bb
            } else {
                self.fresh()
            };
            self.terminate(Term::Switch { scrutinee: id.clone(), arms: switch_arms, default: default_bb });
            if default_bb != fallback_bb {
                self.start(default_bb);
                let is_fresh = self.into_temp(
                    RValue::Binary(BinOp::Ge, id, Operand::Const(Const::Int(desc_len))),
                    Ty::Bool,
                    Repr::Int,
                );
                let fresh_bb = self.fresh();
                self.terminate(Term::If { cond: is_fresh, then: fresh_bb, else_: fallback_bb });
                self.start(fresh_bb);
                for (source, adapt_bb) in fresh_adapt {
                    let matches = self.into_temp(
                        RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(source), tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let next = self.fresh();
                    self.terminate(Term::If { cond: matches, then: adapt_bb, else_: next });
                    self.start(next);
                }
                if let Some(erased_bb) = adapt_erased {
                    for source in fresh_erased {
                        let matches = self.into_temp(
                            RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(source), tag },
                            Ty::Bool,
                            Repr::Int,
                        );
                        let next = self.fresh();
                        self.terminate(Term::If { cond: matches, then: erased_bb, else_: next });
                        self.start(next);
                    }
                }
                if let Some(fixed_bb) = adapt_erased_fixed {
                    for source in fresh_erased_fixed {
                        let matches = self.into_temp(
                            RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(source), tag },
                            Ty::Bool,
                            Repr::Int,
                        );
                        let next = self.fresh();
                        self.terminate(Term::If { cond: matches, then: fixed_bb, else_: next });
                        self.start(next);
                    }
                }
                for direct in fresh_direct {
                    let matches = self.into_temp(
                        RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(direct), tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let next = self.fresh();
                    self.terminate(Term::If { cond: matches, then: direct_hit, else_: next });
                    self.start(next);
                }
                self.terminate(Term::Goto(fallback_bb));
            }
        } else {
            for (source, adapt_bb) in fresh_adapt {
                let matches = self.into_temp(
                    RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(source), tag },
                    Ty::Bool,
                    Repr::Int,
                );
                let next = self.fresh();
                self.terminate(Term::If { cond: matches, then: adapt_bb, else_: next });
                self.start(next);
            }
            if let Some(erased_bb) = adapt_erased {
                for source in fresh_erased {
                    let matches = self.into_temp(
                        RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(source), tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let next = self.fresh();
                    self.terminate(Term::If { cond: matches, then: erased_bb, else_: next });
                    self.start(next);
                }
            }
            if let Some(fixed_bb) = adapt_erased_fixed {
                for source in fresh_erased_fixed {
                    let matches = self.into_temp(
                        RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(source), tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let next = self.fresh();
                    self.terminate(Term::If { cond: matches, then: fixed_bb, else_: next });
                    self.start(next);
                }
            }
            for direct in fresh_direct {
                let matches = self.into_temp(
                    RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(direct), tag },
                    Ty::Bool,
                    Repr::Int,
                );
                let next = self.fresh();
                self.terminate(Term::If { cond: matches, then: direct_hit, else_: next });
                self.start(next);
            }
            self.terminate(Term::Goto(fallback_bb));
        }
        for (b, source, sig) in adapt_plan {
            self.start(b);
            let got = self.into_temp(
                RValue::SumGet {
                    value: value.clone(),
                    ty: source.clone(),
                    slot: crate::ty::SumSlot::Desc,
                },
                source,
                Repr::F64,
            );
            let (rv, _, _) = self.fn_adapter(RValue::Use(got), sig, target.clone(), &want, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        }
        if let Some(erased_bb) = adapt_erased {
            self.start(erased_bb);
            let erased_ty = Ty::Fn(Arc::new(erased_sig.clone()));
            let unk = if *of == Ty::Unknown {
                value.clone()
            } else {
                let (rv, t, r) = self.convert(RValue::Use(value.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                self.materialise(rv, t, r)
            };
            match self.fn_to_erased_helper() {
                Ok(helper) => {
                    self.erased_fn_sources
                        .entry(helper.clone())
                        .or_default()
                        .extend(erased_routed);
                    let call = self.user_call(helper, vec![unk], erased_ty.clone(), Repr::F64);
                    let erased_op = self.materialise(call, erased_ty, Repr::F64);
                    let erased_abi_same = crate::ty::fn_abi_same(&erased_sig, target, self.a.target)
                        || self.try_elide_fn_adapter(&erased_sig, target)
                        || (!target.construct
                            && !target.abstract_construct
                            && target.rest
                            && target.params.len() == 1
                            && !target.params[0].is_opt()
                            && target
                                .this_param
                                .as_deref()
                                .is_some_and(|tp| matches!(tp.inner(), Ty::Unknown | Ty::Any))
                            && matches!(
                                target.params[0].inner(),
                                Ty::Array(e) if matches!(e.inner(), Ty::Unknown | Ty::Any)
                            )
                            && matches!(target.ret.inner(), Ty::Unknown | Ty::Any));
                    let rv = if erased_abi_same {
                        RValue::Use(erased_op)
                    } else {
                        self.fn_adapter(RValue::Use(erased_op), erased_sig, target.clone(), &want, repr).0
                    };
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                }
                Err(e) => {
                    self.record(e);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(&want, repr))));
                }
            }
            self.terminate(Term::Goto(join));
        }
        if let (Some(fixed_bb), Some((k, has_this))) = (adapt_erased_fixed, fixed_erased_spec) {
            self.start(fixed_bb);
            let fixed_sig = Self::erased_fixed_sig(k, has_this);
            let fixed_ty = Ty::Fn(Arc::new(fixed_sig.clone()));
            let unk = if *of == Ty::Unknown {
                value.clone()
            } else {
                let (rv, t, r) = self.convert(RValue::Use(value.clone()), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                self.materialise(rv, t, r)
            };
            match self.fn_to_erased_fixed_helper(k, has_this) {
                Ok(helper) => {
                    self.erased_fn_sources
                        .entry(helper.clone())
                        .or_default()
                        .extend(erased_fixed_routed);
                    let call = self.user_call(helper, vec![unk], fixed_ty.clone(), Repr::F64);
                    let erased_op = self.materialise(call, fixed_ty, Repr::F64);
                    let fixed_abi_same = crate::ty::fn_abi_same(&fixed_sig, target, self.a.target)
                        || self.try_elide_fn_adapter(&fixed_sig, target)
                        || (!target.construct
                            && !target.abstract_construct
                            && !target.rest
                            && target.params.len() == k
                            && target.this_param.is_some() == has_this
                            && target
                                .this_param
                                .as_deref()
                                .is_none_or(|tp| matches!(tp.inner(), Ty::Unknown | Ty::Any))
                            && target.params.iter().all(|p| matches!(p.inner(), Ty::Unknown | Ty::Any))
                            && matches!(target.ret.inner(), Ty::Unknown | Ty::Any));
                    let rv = if fixed_abi_same {
                        RValue::Use(erased_op)
                    } else {
                        self.fn_adapter(RValue::Use(erased_op), fixed_sig, target.clone(), &want, repr).0
                    };
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                }
                Err(e) => {
                    self.record(e);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(&want, repr))));
                }
            }
            self.terminate(Term::Goto(join));
        }
        self.start(fallback_bb);
        if !has_foreign {
            self.terminate(Term::Goto(direct_hit));
        } else {
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
        }
        self.start(direct_hit);
        let got = self.tagged_member_read(of, &want, value, repr);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(got)));
        self.terminate(Term::Goto(join));
        self.start(join);
        (RValue::Use(Operand::Copy(Place::Local(out))), want, repr, has_foreign)
    }

    /// The function that moves a value of one tagged type under another,
    /// once for the pair. Its body is the dispatch over every member the
    /// source may hold, which for an `unknown` is every type the program
    /// boxes: written out at each conversion, it was most of a witness entry
    /// that reads a property into a union, and there were thousands of those.
    pub(in crate::build) fn is_js_nullable_narrow(&self) -> bool {
        self.js_nullable_narrow
            .unwrap_or_else(|| self.graph.unit(self.file).program.source_type.is_javascript())
    }

    fn tagged_converter(&mut self, pair: (Ty, Repr, Ty, Repr, bool, bool)) -> String {
        if let Some(name) = self.tagged_converters.get(&pair) { return name.clone(); }
        let name = format!("ts.convert.{}", self.tagged_converters.len());
        self.tagged_converters.insert(pair.clone(), name.clone());
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::TaggedConvert { name: name.clone(), pair });
            return name;
        }
        let body = self.build_tagged_converter_body(&name, &pair);
        self.extra.push(body);
        name
    }

    pub(in crate::build) fn build_tagged_converter_body(
        &mut self,
        name: &str,
        pair: &(Ty, Repr, Ty, Repr, bool, bool),
    ) -> Body {
        let (from, fr, to, tr, guarded, js_nullable) = pair.clone();
        let saved = self.swap_out();
        let was_guarded = std::mem::replace(&mut self.guarded, guarded);
        let was_js_nullable = self.js_nullable_narrow.replace(js_nullable);
        self.body = Body::new(name.to_string(), (to.clone(), tr));
        let input = self.body.new_local(from.clone(), fr, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let (rv, t, r) = self.convert_body(RValue::Use(Operand::Copy(Place::Local(input))), from, fr, &to, tr);
        let out = self.materialise(rv, t, r);
        self.terminate(Term::Return(Some(out)));
        let mut body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        body.small = body.blocks.len() > 16
            || body.blocks.iter().map(|b| b.stmts.len()).sum::<usize>() > 32;
        self.guarded = was_guarded;
        self.js_nullable_narrow = was_js_nullable;
        self.swap_in(saved);
        body
    }

    fn narrow_tagged_option(&mut self, rv: RValue, ty: Ty, repr: Repr, want: &Ty, wr: Repr) -> (RValue, Ty, Repr) {
        let value = self.materialise(rv, ty.clone(), repr);
        let out = self.temp(want.clone(), wr);
        let absent = self.fresh();
        let present = self.fresh();
        let join = self.fresh();
        let missing = self.is_nullish(value.clone(), &ty);
        self.terminate(Term::If { cond: missing, then: absent, else_: present });
        self.start(absent);
        if is_opt_num(want) {
            let null = self.fresh();
            let undefined = self.fresh();
            let is_null = self.into_temp(RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(Const::Null)), Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: is_null, then: null, else_: undefined });
            for (block, kind) in [(null, crate::ty::Nullish::NULL), (undefined, crate::ty::Nullish::UNDEF)] {
                self.start(block);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::F64(crate::ty::opt_num_absent(kind))))));
                self.terminate(Term::Goto(join));
            }
        } else if matches!(ty.inner(), Ty::Sum(_))
            && self.a.slot_of(ty.inner(), &Ty::Undef).is_some_and(|(_, t)| t != 0)
        {
            let null = self.fresh();
            let undefined = self.fresh();
            let is_null = self.into_temp(RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(Const::Null)), Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: is_null, then: null, else_: undefined });
            self.start(null);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Null))));
            self.terminate(Term::Goto(join));
            self.start(undefined);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            self.terminate(Term::Goto(join));
        } else {
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(value.clone())));
            self.terminate(Term::Goto(join));
        }
        self.start(present);
        let inner = want.inner().clone();
        let (rv, ty, repr) = self.convert(RValue::Use(value), ty, repr, &inner, wr);
        let rv = if matches!(ty.inner(), Ty::Sum(_) | Ty::Unknown) {
            RValue::Use(zero_of(want, wr))
        } else {
            self.convert(rv, ty, repr, want, wr).0
        };
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr)
    }

    /// An arm for each type a described box may hold that `admits`, chosen
    /// by the box's id and handed the value out of the box, each going on to
    /// `join`. A switch rather than a test a type, so a subclass of a type
    /// the program boxes is the id of its own it resolves to as the program
    /// runs. Leaves the default arm started, for the caller to finish.
    ///
    /// `of` is the tagged type of a value that may be something other than a
    /// box, which is asked first: the id is read through the box.
    pub(in crate::build) fn desc_switch(
        &mut self, value: &Operand, of: Option<&Ty>, join: BlockId,
        admits: impl Fn(&Self, &Ty) -> bool,
        mut arm: impl FnMut(&mut Self, Operand, &Ty) -> R<()>,
    ) -> R<()> {
        let default = self.fresh();
        if let Some(of) = of {
            let tag = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
            let boxed = Operand::Const(Const::Int(i64::from(self.desc_tag(of))));
            let is = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed), Ty::Bool, Repr::Int);
            let present = self.into_temp(RValue::Binary(BinOp::Ne, value.clone(), Operand::Const(Const::Null)), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is, present), Ty::Bool, Repr::Int);
            let read = self.fresh();
            self.terminate(Term::If { cond: both, then: read, else_: default });
            self.start(read);
        }
        let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
        let matched: Vec<(i64, Ty)> = self
            .live_described_ids()
            .filter(|(_, ty)| admits(self, ty))
            .map(|(i, ty)| (i, ty.clone()))
            .collect();
        for (id_val, ty) in matched {
            let b = self.fresh();
            arms.push((Const::Int(id_val), b));
            plan.push((b, ty));
        }
        self.terminate(Term::Switch { scrutinee: id, arms, default });
        for (b, ty) in plan {
            self.start(b);
            let raw = RValue::SumGet { value: value.clone(), ty: ty.clone(), slot: crate::ty::SumSlot::Desc };
            let raw = self.into_temp(raw, ty.clone(), Repr::F64);
            arm(self, raw, &ty)?;
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        Ok(())
    }

    pub(in crate::build) fn desc_tag(&self, of: &Ty) -> u8 {
        self.a.slot_of(of, &Ty::Described).map_or(0, |(_, t)| t)
    }

    pub(in crate::build) fn related(&self, got: &Ty, want: &Ty) -> bool {
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: false };
        relation.compatible(got, want)
    }

    fn same_word(&self, x: &Ty, y: &Ty) -> bool {
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: false };
        relation.same_word(x, y)
    }

    /// Whether two array element types have identical runtime slot representation
    /// so an array pointer can cross without copying elements.
    pub(in crate::build) fn same_array_repr(&self, from: &Ty, to: &Ty) -> bool {
        if from == to {
            return true;
        }
        if matches!((from, to), (Ty::Any, Ty::Unknown) | (Ty::Unknown, Ty::Any)) {
            return true;
        }
        if from.is_opt() != to.is_opt() {
            return false;
        }
        match (from.inner(), to.inner()) {
            (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => true,
            (Ty::Num | Ty::NumSet(_), Ty::Num | Ty::NumSet(_)) => true,
            (Ty::Bool | Ty::BoolLit(_), Ty::Bool | Ty::BoolLit(_)) => true,
            (Ty::Class(a), Ty::Class(b))
                if a == b || self.a.descends(a, b) || self.a.descends(b, a) || self.same_word(from, to) =>
            {
                true
            }
            (Ty::Shape(a), Ty::Shape(b)) => {
                crate::relation::shapes_same_layout(self.a, *a, *b)
                    || self.a.widened.get(b).is_some_and(|w| w.contains(a))
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                a.len() == b.len()
                    && a.required_count() == b.required_count()
                    && a.iter().zip(b.iter()).all(|(x, y)| self.same_array_repr(x, y))
            }
            _ => false,
        }
    }

    /// Whether `ty` has an entry in `Analysis::described_ids()` (so its
    /// `TsElemOps` carries `TSI_ANY_DESC` and a valid `desc >= 0`).
    pub(in crate::build) fn is_described_id(&self, ty: &Ty) -> bool {
        self.cached_described_index.contains_key(ty)
    }

    /// Finds the member of `sum` that narrows into `want` when `tagged_member_for`
    /// (which tests widening `want -> m`) found no slot: contravariant `Fn` members,
    /// `Array`/`ArrayMin`/`OpenTuple` element narrowing, and array-to-tuple narrowing.
    fn tagged_member_narrow(&self, sum: &Ty, want: &Ty) -> Option<Ty> {
        let members = self.a.tagged_members(sum)?;
        let want = want.inner();
        if matches!(want, Ty::Fn(_)) {
            return members
                .iter()
                .find(|m| matches!(m.inner(), Ty::Fn(_)) && self.related(m, want))
                .or_else(|| {
                    members
                        .iter()
                        .find(|m| matches!(m.inner(), Ty::Fn(_)) && self.comparable(m, want))
                })
                .cloned();
        }
        let seq_elem = |t: &Ty| -> Option<Ty> {
            match t.inner() {
                Ty::Array(e) => Some((**e).clone()),
                Ty::ArrayMin(arr, _) => match arr.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                Ty::OpenTuple(o) => match o.array.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                _ => None,
            }
        };
        if let Some(we) = seq_elem(want) {
            return members
                .iter()
                .find(|m| seq_elem(m).is_some_and(|me| self.comparable(&me, &we)))
                .or_else(|| {
                    members
                        .iter()
                        .find(|m| seq_elem(m).is_some_and(|me| matches!(me.inner(), Ty::Unknown | Ty::Any)))
                })
                .cloned();
        }
        if let Ty::Tuple(items) = want {
            return members
                .iter()
                .find(|m| {
                    seq_elem(m).is_some_and(|me| {
                        matches!(me.inner(), Ty::Unknown | Ty::Any)
                            || items.iter().all(|it| self.comparable(&me, it))
                    })
                })
                .cloned();
        }
        None
    }

    pub(in crate::build) fn tagged_member_for(&self, of: &Ty, ty: &Ty) -> Option<Ty> {
        if matches!(ty, Ty::Never | Ty::Any) {
            return None;
        }
        let members = self.a.tagged_members(of)?;
        members
            .iter()
            .find(|m| *m == ty)
            .or_else(|| members.iter().find(|m| matches!(m, Ty::Indexed { .. }) && m.inner() == ty.inner()))
            // An instance under a class it is one of before anything it
            // merely fits: a `Readable` under `Stream | PipelineOptions` is
            // the stream, not a view of it as a layout of optional fields.
            .or_else(|| match ty.inner() {
                Ty::Class(_) => members.iter().find(|m| matches!(m, Ty::Class(_)) && crate::infer::check::sub_member(self.a, ty, m)),
                _ => None,
            })
            // A promise of a value under a promise of one rather than under
            // `Promise<void>`, which takes it too and would settle it as
            // nothing. Never let bottom `Ty::Never` or top `Ty::Any` match an
            // arbitrary first member (like `Ty::Str` in `unknown`) via `assignable_to`.
            .or_else(|| {
                (!matches!(ty, Ty::Never | Ty::Any))
                    .then(|| members.iter().find(|m| ty.assignable_to(m) && !crate::ty::drops_settled(ty, m)))
                    .flatten()
            })
            .or_else(|| (!matches!(ty, Ty::Never | Ty::Any)).then(|| members.iter().find(|m| ty.assignable_to(m))).flatten())
            // The subtyping the checker has and `assignable_to` does not,
            // because it needs the program's class table: a `Buffer` under the
            // `Uint8Array` a union declares, a `CustomEvent` under its `Event`,
            // a subclass under its base. `crate::infer::check::sub_member` is
            // the one definition of it, so the rule that let the assignment
            // through is the rule that picks the slot. Without it the value
            // went into the cell untagged, read back as tag zero, and the
            // sum's drop had no arm for it.
            .or_else(|| {
                members.iter().find(|m| crate::infer::check::sub_member(self.a, ty, m))
            })
            // A promise that never fulfils, `Promise.reject(e)`, carries no
            // value to view, so it goes under whichever promise the sum names.
            .or_else(|| match ty.inner() {
                Ty::Promise(v) if **v == Ty::Never => members.iter().find(|m| matches!(m, Ty::Promise(_))),
                _ => None,
            })
            // A `Uint8Array` under the `Buffer` a sum names, where it has no
            // `Uint8Array` member: an `instanceof Buffer` arm narrows a
            // `Uint8Array` the program declared, and the value is the buffer.
            .or_else(|| match ty.inner() {
                Ty::TypedArray(crate::ty::Prim::U8) => members.iter().find(|m| matches!(m, Ty::TypedArray(crate::ty::Prim::U8B))),
                _ => None,
            })
            // A `boolean` goes into whichever literal member the sum names.
            // The two share one slot and the value picks the singleton, so
            // this is exact rather than a widening: `b && "s"` keeps `b` on
            // the branch where it was false, and the member there is `false`.
            .or_else(|| members.iter().find(|m| ty.is_bool() && m.is_bool()))
            // `[A, ...A[]]` is the array it wraps with a minimum length the
            // checker has proved, held in the same storage.
            .or_else(|| members.iter().find(|m| matches!(m, Ty::ArrayMin(array, _) if **array == *ty.inner())))
            // A member held as the same word, its classes instances of one
            // generic that lay out alike: a handler taking `Context<E, "/">`
            // under one taking `Context<E, string>`.
            .or_else(|| members.iter().find(|m| self.same_word(ty, m)))
            // A function taking those twins whose answer converts into the
            // member's, which the adapter `convert` makes does.
            .or_else(|| members.iter().find(|m| match (ty.inner(), m) {
                (Ty::Fn(f), Ty::Fn(g)) => {
                    f.params.len() == g.params.len()
                        && f.params.iter().zip(&g.params).all(|(p, q)| self.same_word(p, q))
                        && self.related(&f.ret, &g.ret)
                }
                _ => false,
            }))
            .cloned()
            // An `unknown`'s array member stands for any array and its record
            // member for any record, so a `string[]` goes in under the tag its
            // shape gives it and comes back out under the same one. `object`
            // is that cell without its primitives, so the same holds there and
            // the box is how a class or a `Date` gets in at all.
            .or_else(|| {
                crate::ty::shape_tagged(of, &members)
                    .then(|| crate::ty::unknown_member_for(ty))
                    .flatten()
                    .filter(|m| members.contains(m))
            })
            // The value arriving wider than the member it belongs to. A sum
            // collapses every string literal it names into one member and
            // every number likewise, so there is at most one of each kind in
            // it and a `Str` here can only be that one. The checker has
            // already proved the value fits; what is left is which slot.
            //
            // Without this the arm below handed the value through untagged,
            // and a sum keeps its tag in the low three bits: an untagged
            // pointer reads back as tag zero, which is the tag reserved for
            // the values that are not there. `[string, number] | "x"` holding
            // `"x"` answered `object`.
            .or_else(|| {
                let kind = |t: &Ty| match t.inner() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(0u8),
                    Ty::Num | Ty::NumSet(_) => Some(1u8),
                    Ty::Bool | Ty::BoolLit(_) => Some(2u8),
                    _ => None,
                };
                let k = kind(ty)?;
                let mut same = members.iter().filter(|m| kind(m) == Some(k));
                match (same.next(), same.next()) {
                    (Some(m), None) => Some(m.clone()),
                    _ => None,
                }
            })
            // A member the value becomes by conversion: a layout or a class
            // under the view of it the sum names. The widening converts to
            // the member before it tags, so the cell holds the witness.
            .or_else(|| {
                let boxed = std::cell::RefCell::default();
                let assuming = std::cell::RefCell::default();
                let widened = std::cell::RefCell::default();
                let viewed = std::cell::RefCell::default();
                let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: false };
                // A function under a function member it fits before a witness
                // view of an all-optional options interface: `(err, a, b) => void`
                // under `Options | ((err, any, any) => void)` is the callback,
                // not a view of the function as an options object.
                match ty.inner() {
                    Ty::Fn(f) => members
                        .iter()
                        .find(|m| matches!(m, Ty::Fn(_)) && relation.compatible(ty, m))
                        .or_else(|| {
                            let mut same_arity = members
                                .iter()
                                .filter(|m| matches!(m, Ty::Fn(g) if g.params.len() == f.params.len()));
                            match (same_arity.next(), same_arity.next()) {
                                (Some(m), None) => Some(m),
                                _ => None,
                            }
                        })
                        .or_else(|| {
                            let mut fns = members.iter().filter(|m| matches!(m, Ty::Fn(_)));
                            match (fns.next(), fns.next()) {
                                (Some(m), None) => Some(m),
                                _ => None,
                            }
                        }),
                    Ty::Class(c) => members.iter().find(|m| {
                        matches!(m, Ty::Iface(b) if self.a.view_classes.read().unwrap().contains(&(c.clone(), *b)))
                            && self.discriminants_agree(ty, m)
                            && relation.member_converts(ty, m)
                    }),
                    _ => None,
                }
                .or_else(|| members.iter().find(|m| self.discriminants_agree(ty, m) && relation.member_converts(ty, m)))
                    // A class whose own literal discriminants name exactly one
                    // view of the sum: `SomeImpl` (`_tag: "Some"`) under
                    // `None<A> | Some<A>`. Its other members are held wider
                    // than the view's (`value: unknown` for `value: A`), which
                    // no static relation proves; the view's table reads and
                    // narrows each one when it is asked for.
                    .or_else(|| {
                        if !matches!(ty.inner(), Ty::Class(_)) {
                            return None;
                        }
                        let mut named = members.iter().filter(|m| self.a.class_discriminants(ty, m) == Some(true));
                        match (named.next(), named.next()) {
                            (Some(m), None) => Some(m),
                            _ => None,
                        }
                    })
                    // And last the relation itself, which is the rule that
                    // let the assignment through and so the rule that says
                    // where the value goes: a tuple under the array a sum
                    // names, converted to it on the way in as an assignment
                    // to a slot of the array's own type converts it.
                    //
                    // Not a value the box is for, under a cell tagged by
                    // shape: a layout is a record to the relation, by a copy
                    // of its fields, and an `unknown` holding that copy is
                    // not holding the object. A box the analysis did not
                    // count is the refusal below rather than a second value.
                    .or_else(|| {
                        let boxes = crate::ty::shape_tagged(of, &members) && crate::ty::boxable(ty.inner());
                        members
                            .iter()
                            .filter(|_| !boxes)
                            .find(|m| **m != Ty::Described && self.discriminants_agree(ty, m) && relation.compatible(ty, m))
                    })
                    .or_else(|| {
                        let boxes = crate::ty::shape_tagged(of, &members) && crate::ty::boxable(ty.inner());
                        if boxes {
                            return None;
                        }
                        let js_rel = crate::relation::TypeRelation {
                            a: self.a,
                            boxed: &boxed,
                            assuming: &assuming,
                            widened: &widened,
                            viewed: &viewed,
                            no_views: true,
                            type_level: false,
                            js_erased: true,
                        };
                        members
                            .iter()
                            .find(|m| {
                                **m != Ty::Described
                                    && self.discriminants_agree(ty, m)
                                    && (js_rel.compatible(ty, m) || matches!(m, Ty::Iface(b) if js_rel.satisfies_view(ty, *b)))
                            })
                            .or_else(|| {
                                if ty.is_num() {
                                    members.iter().find(|m| m.is_bool())
                                } else {
                                    None
                                }
                            })
                            .or_else(|| {
                                if matches!(ty.inner(), Ty::Shape(_)) {
                                    members
                                        .iter()
                                        .find(|m| matches!(m.inner(), Ty::Shape(_) | Ty::Iface(_)) && self.discriminants_agree(ty, m))
                                } else {
                                    None
                                }
                            })
                    })
                    .cloned()
            })
    }

    /// A member read out of a tagged value after checking the tag says so.
    ///
    /// The read itself is the one a proved narrowing makes; what is added is
    /// the test, because nothing proved this one. `ts_unknown_opaque` is the
    /// refusal, so the program stops naming what happened rather than reading
    /// a box as whatever the assertion said.
    /// `"object"` for a `String` object and `"string"` for a primitive.
    fn string_type_word(&mut self, s: Operand) -> Operand {
        let is = self.rt_call("ts_string_is_object", vec![s], Ty::Bool, Repr::Int);
        let is = self.into_temp(is, Ty::Bool, Repr::Int);
        let out = self.temp(Ty::Str, Repr::F64);
        let (yes, no, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is, then: yes, else_: no });
        for (block, word) in [(yes, "object"), (no, "string")] {
            self.start(block);
            let i = self.intern(word);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(i)))));
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        Operand::Copy(Place::Local(out))
    }

    /// `x instanceof String`: a string asks its header whether `new String`
    /// made it, and every other value is not one. Read at the declared type,
    /// as a class test is.
    fn string_instance_test(&mut self, left: &'a Expression<'a>) -> R<(RValue, Ty, Repr)> {
        let raw = matches!(left, Expression::Identifier(_));
        let keep = raw || self.no_narrow;
        let prev = std::mem::replace(&mut self.no_narrow, keep);
        let read = self.expr(left);
        self.no_narrow = prev;
        let (rv, lt, lr) = read?;
        let v = self.materialise(rv, lt.clone(), lr);
        let ask = |b: &mut Self, value: Operand, member: &Ty| -> R<(RValue, Ty, Repr)> {
            Ok(match member.inner().widen_lits() {
                Ty::Str => (b.rt_call("ts_string_is_object", vec![value], Ty::Bool, Repr::Int), Ty::Bool, Repr::Int),
                _ => (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int),
            })
        };
        match lt.inner() {
            Ty::Sum(_) | Ty::Unknown if self.a.tagged_members(lt.inner()).is_some_and(|ms| ms.contains(&Ty::Str)) => {
                let source = lt.inner().clone();
                self.dispatch_members(v, &source, Ty::Bool, Repr::Int, self.span, |b, value, member| ask(b, value, &member))
            }
            other => {
                let other = other.clone();
                ask(self, v, &other)
            }
        }
    }

    fn class_dynamic_has(&mut self, object: &Operand, class: &str, key: Operand) -> R<Operand> {
        let has_rest = crate::infer::class_rest_slot(self.a, class).is_some();
        let has_proto = self.a.classes.get(class).is_some_and(|ci| ci.instance_proto.is_some());
        if has_rest && has_proto {
            let in_rest = self.class_rest_has(object, class, key.clone())?;
            let out = self.temp(Ty::Bool, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(in_rest.clone())));
            let (done, check_proto) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: in_rest, then: done, else_: check_proto });
            self.start(check_proto);
            let in_proto = self.class_instance_proto_has(object, class, key)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(in_proto)));
            self.terminate(Term::Goto(done));
            self.start(done);
            Ok(Operand::Copy(Place::Local(out)))
        } else if has_rest {
            self.class_rest_has(object, class, key)
        } else if has_proto {
            self.class_instance_proto_has(object, class, key)
        } else {
            Ok(Operand::Const(Const::Bool(false)))
        }
    }

    /// `name in value` for a value of this class: its own fields, the
    /// prototype's members, and what a class under it adds, which the
    /// object's header says it is.
    fn class_in(&mut self, subject: Operand, c: &str, name: &str, span: Span) -> R<Operand> {
        let yes = |v: bool| Operand::Const(Const::Bool(v));
        if self.a.error_stack(c, name) {
            return Ok(yes(true));
        }
        let own_field = self.a.classes.get(c).is_some_and(|ci| ci.field(name).is_some());
        if !own_field && self.class_proto_member(c, name) {
            return Ok(yes(true));
        }
        // A class without the field may still hold an object of a
        // class below it that has one, which its header says.
        if !own_field {
            let mut roots = crate::infer::Infer::field_roots(self.a, c, name, true);
            roots.extend(self.a.class_order.iter()
                .filter(|k| k.as_str() != c && self.a.instantiated.contains(*k)
                    && crate::infer::Infer::derives_from(self.a, k, c))
                .filter(|k| self.class_proto_member(k, name))
                .filter(|k| self.a.classes.get(*k).and_then(|ci| ci.base.as_deref())
                    .is_none_or(|b| !self.class_proto_member(b, name)))
                .cloned()
                .collect::<Vec<_>>());
            let has_dynamic = crate::infer::class_rest_slot(self.a, c).is_some()
                || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some());
            if roots.is_empty() {
                if has_dynamic {
                    let key = Operand::Const(Const::Str(self.intern(name)));
                    return self.class_dynamic_has(&subject, c, key);
                }
                return Ok(yes(false));
            }
            let out = self.temp(Ty::Bool, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(yes(false))));
            let join = self.fresh();
            for root in roots {
                let test = self.into_temp(
                    RValue::IsInstance { value: subject.clone(), base: c.to_string(), class: root.clone() },
                    Ty::Bool,
                    Repr::Int,
                );
                let (hit, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: test, then: hit, else_: next });
                self.start(hit);
                // An error has only the properties something set.
                let found = if self.a.attached_error_property(&root, name) {
                    let held = Ty::Class(root.clone());
                    let Some((rv, t, r)) = self.named_field_value(&subject, &held, name, span)? else {
                        return err(self.file, span, "a system error field has no slot");
                    };
                    let (boxed, bt, br) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
                    let boxed = self.materialise(boxed, bt, br);
                    self.into_temp(RValue::Binary(BinOp::Ne, boxed, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int)
                } else {
                    yes(true)
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(found)));
                self.terminate(Term::Goto(join));
                self.start(next);
            }
            if has_dynamic {
                let key = Operand::Const(Const::Str(self.intern(name)));
                let found = self.class_dynamic_has(&subject, c, key)?;
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(found)));
            }
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        if self.a.attached_error_property(c, name) {
            // Where the class keeps a bit for it, the bit is the
            // answer: `Object.assign(e, { status: undefined })` gave
            // the error the property, holding `undefined`.
            let owner = FieldOwner::Class(c.to_string());
            if let Some(base) = subject.local()
                && let Some((index, _)) = self.a.classes[c].field(name)
                && self.presence_of(&owner).is_some()
                && let Some(present) = self.is_present(base, &owner, index as u32)
            {
                return Ok(present);
            }
            let ot = Ty::Class(c.to_string());
            let Some((rv, t, r)) = self.named_field_value(&subject, &ot, name, span)? else {
                return err(self.file, span, "an error's attached property has no slot");
            };
            let (boxed, bt, br) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
            let boxed = self.materialise(boxed, bt, br);
            return Ok(self.into_temp(RValue::Binary(BinOp::Ne, boxed, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int));
        }
        // A property the object may be without is its presence bit.
        let owner = FieldOwner::Class(c.to_string());
        if let Some(base) = subject.local()
            && let Some((index, f)) = self.a.classes[c].field(name)
            && f.may_be_absent()
            && self.presence_of(&owner).is_some()
        {
            return Ok(self.is_present(base, &owner, index as u32).expect("tracked"));
        }
        Ok(yes(true))
    }

    /// The names a class and its bases put on the prototype, a method's or
    /// an accessor's, leaving out private and symbol-keyed ones.
    pub(in crate::build) fn class_proto_names(&self, class: &str) -> Vec<String> {
        let mut out: Vec<String> = self.a.proto_slot_names(class);
        let mut queue = std::collections::VecDeque::new();
        let mut seen: HashSet<String> = HashSet::default();
        queue.push_back(class.to_string());
        while let Some(c) = queue.pop_front() {
            if !seen.insert(c.clone()) {
                continue;
            }
            let Some(ci) = self.a.classes.get(&c) else { continue };
            for name in ci.methods.keys().chain(ci.getters.keys()).chain(ci.setters.keys()) {
                if !name.starts_with('#') && !name.starts_with("@@") && !out.contains(name) {
                    out.push(name.clone());
                }
            }
            if let Some(base) = &ci.base {
                queue.push_back(base.clone());
            }
            if let Some(parent) = self.a.proto_parents.get(&c) {
                queue.push_back(parent.clone());
            }
        }
        out.sort();
        out
    }

    /// Whether a class or one of its bases puts this name on the prototype:
    /// a method, accessor, or prototype slot.
    fn class_proto_member(&self, class: &str, name: &str) -> bool {
        if self.a.proto_slot(class, name).is_some() {
            return true;
        }
        let mut queue = std::collections::VecDeque::new();
        let mut seen: HashSet<String> = HashSet::default();
        queue.push_back(class.to_string());
        while let Some(c) = queue.pop_front() {
            if !seen.insert(c.clone()) {
                continue;
            }
            let Some(ci) = self.a.classes.get(&c) else { continue };
            if ci.methods.contains_key(name) || ci.getters.contains_key(name) || ci.setters.contains_key(name) {
                return true;
            }
            if let Some(base) = &ci.base {
                queue.push_back(base.clone());
            }
            if let Some(parent) = self.a.proto_parents.get(&c) {
                queue.push_back(parent.clone());
            }
        }
        false
    }

    pub(in crate::build) fn checked_narrow(
        &mut self,
        rv: RValue,
        got: Ty,
        r: Repr,
        want: &Ty,
    ) -> R<(RValue, Ty, Repr)> {
        let v = self.materialise(rv, got.clone(), r);
        if self.is_js_nullable_narrow()
            && !self.guarded
            && !want.is_opt()
            && want.is_ptr()
            && matches!(got.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_))
            && !matches!(
                want,
                Ty::Sum(_) | Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef | Ty::Void | Ty::Never | Ty::Module(_)
            )
        {
            let out = self.temp(want.clone(), Repr::F64);
            let (absent, present, join) = (self.fresh(), self.fresh(), self.fresh());
            let missing = self.is_nullish(v.clone(), &got);
            self.terminate(Term::If { cond: missing, then: absent, else_: present });
            self.start(absent);
            let is_undef = self.is_undefined(v.clone(), &got);
            let (is_u, is_n) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_undef, then: is_u, else_: is_n });
            self.start(is_u);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            self.terminate(Term::Goto(join));
            self.start(is_n);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Null))));
            self.terminate(Term::Goto(join));
            self.start(present);
            let prev = self.js_nullable_narrow.replace(false);
            let built = self.checked_narrow_present(v, got, r, want);
            self.js_nullable_narrow = prev;
            let (cv, ct, cr) = built?;
            let (cv, ct, cr) = self.convert(cv, ct, cr, want, Repr::F64);
            let cv = self.materialise(cv, ct, cr);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(cv)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), Repr::F64));
        }
        self.checked_narrow_present(v, got, r, want)
    }

    fn checked_narrow_present(
        &mut self,
        v: Operand,
        got: Ty,
        r: Repr,
        want: &Ty,
    ) -> R<(RValue, Ty, Repr)> {
        // A view is of whatever object the cell holds, so there is no one
        // member to test for; where the view may be absent the cell's own
        // absence is what it is absent for.
        // One with an index signature is the same view under a type that
        // says what its other members hold.
        let view = |t: &Ty| matches!(t, Ty::Iface(_)) || matches!(t, Ty::Indexed { object, .. } if matches!(**object, Ty::Iface(_)));
        let viewed = view(want) || (want.is_opt() && view(want.inner()));
        if viewed && self.a.tagged_members(got.inner()).is_some() {
            // The value is the view's own, whatever the type says of its
            // other members, so it is made as the view and held as asked.
            let plain = match want {
                Ty::Indexed { object, .. } => (**object).clone(),
                Ty::Opt(inner, absent) => match &**inner {
                    Ty::Indexed { object, .. } => (**object).clone().opt_with(*absent),
                    _ => want.clone(),
                },
                _ => want.clone(),
            };
            // An `object` is the cell an `unknown` is with its primitives
            // left out, and it is as that cell that every boxed type has a
            // table to stand behind the view with.
            let within = self.a.tagged_members(&Ty::Unknown).unwrap_or_default();
            let (v, got, r) = match got.inner() {
                Ty::Sum(id) if self.a.sums[*id as usize].members.iter().all(|m| *m == Ty::Described || within.contains(m)) => {
                    let (rv, ty, repr) = self.convert(RValue::Use(v), got.clone(), r, &Ty::Unknown, Repr::F64);
                    (self.materialise(rv, ty.clone(), repr), ty, repr)
                }
                _ => (v, got, r),
            };
            let (rv, _, repr) = self.convert(RValue::Use(v), got, r, &plain, Repr::F64);
            return Ok((rv, want.clone(), repr));
        }
        if matches!(got.inner(), Ty::Unknown | Ty::Any)
            && !self.guarded
            && let Some(adapted) = self.unknown_as(&v, want, Repr::F64)
        {
            return adapted;
        }
        // A union with a member an `unknown` holds differently, a tuple it
        // holds as an array or a `string[]` it holds as cells, passes a tag
        // test, and a copy of the word would then read one as the other.
        if matches!(got.inner(), Ty::Unknown | Ty::Any)
            && !self.guarded
            && matches!(want.inner(), Ty::Sum(_))
            && self.a.tagged_members(want.inner()).is_some_and(|ms| ms.iter().any(crate::ty::read_from_unknown_by_conversion))
        {
            return self.unknown_as_sum(&v, want, Repr::F64);
        }
        // A sum of `unknown`'s own members read at a layout is the same
        // reading: `"k" in u` leaves an `unknown` as its records and its
        // described boxes, and either may be what the layout is read out of.
        // So is one read at a container whose slots are typed, `object as
        // Record<string, Entry>`: its record member holds cells, and the tag
        // test alone would hand them over as entries.
        let typed_container = matches!(want.inner(), Ty::Union(_) | Ty::Tuple(_))
            || matches!(want.inner(), Ty::Array(e) | Ty::Dict(e) if !matches!(**e, Ty::Unknown | Ty::Any))
            || (matches!(want.inner(), Ty::Dict(_))
                && self.a.described.iter().any(|t| {
                    matches!(
                        t,
                        Ty::Shape(_) | Ty::Class(_) | Ty::Module(Dep::Builtin("globalThis"))
                    )
                }))
            || (matches!(want.inner(), Ty::Sum(_))
                && self.a.tagged_members(want.inner()).is_some_and(|ms| ms.iter().any(crate::ty::read_from_unknown_by_conversion)));
        if let Ty::Sum(id) = got.inner()
            && !self.guarded
            && (matches!(want.inner(), Ty::Shape(_)) || typed_container)
            && {
                // The box is `unknown`'s member only in a program that
                // boxes something, and an `object` names it either way.
                let within = self.a.tagged_members(&Ty::Unknown).unwrap_or_default();
                self.a.sums[*id as usize].members.iter().all(|m| *m == Ty::Described || within.contains(m))
            }
        {
            let (urv, ut, ur) = self.convert(RValue::Use(v.clone()), got.clone(), r, &Ty::Unknown, Repr::F64);
            let u = self.materialise(urv, ut, ur);
            if typed_container {
                return self.checked_narrow(RValue::Use(u), Ty::Unknown, Repr::F64, want);
            }
            if let Some(adapted) = self.unknown_as(&u, want, Repr::F64) {
                return adapted;
            }
        }
        // Narrowing a `Ty::Sum` to a `Ty::Fn` whose exact signature is not a
        // direct member (e.g. an overloaded generic factory like
        // `Context.Service<Self, Shape>()` whose runtime `Sum` carries the
        // wider uninstantiated `Ty::Fn`): erase through `Ty::Unknown` so
        // `unbox_function` adapts the held closure instead of leaving a tagged
        // `Ty::Sum` pointer in a raw `Callee::Closure` slot.
        if matches!(got.inner(), Ty::Sum(_))
            && matches!(want.inner(), Ty::Fn(_))
            && !self.guarded
            && self.tagged_member_for(got.inner(), want.inner()).is_none()
            && self.a.tagged_members(got.inner()).is_some_and(|ms| {
                ms.iter().any(|m| matches!(m.inner(), Ty::Fn(_) | Ty::Described))
            })
        {
            let (urv, ut, ur) = self.convert(RValue::Use(v), got, r, &Ty::Unknown, Repr::F64);
            let u = self.materialise(urv, ut, ur);
            return self.checked_narrow(RValue::Use(u), Ty::Unknown, Repr::F64, want);
        }
        // A sum carrying multiple distinct function variants (e.g. dual APIs
        // like `Effect.provideService` returning `Effect | FnA | FnB`) narrowed
        // to a single `Fn`: bypass single-tag `narrow_guard` so `convert`
        // dispatches over all `Fn` arms and traps non-`Fn` arms with
        // `ts_unknown_cast`.
        if matches!((got.inner(), want.inner()), (Ty::Sum(_), Ty::Fn(_)))
            && !self.guarded
            && !got.is_opt()
            && !want.is_opt()
            && self.a.tagged_members(got.inner()).is_some_and(|ms| {
                !crate::ty::shape_tagged(got.inner(), &ms)
                    && ms.iter().filter(|m| matches!(m.inner(), Ty::Fn(_))).count() >= 2
            })
        {
            self.guarded = true;
            let out = self.convert(RValue::Use(v), got, r, want, Repr::F64);
            self.guarded = false;
            return Ok(out);
        }
        // Narrowing one tagged sum to another (e.g. `Exit<unknown, unknown>` to
        // `Exit<A, SchemaError>`): dispatch member-by-member through
        // `read_asserted` rather than testing a single tag in `narrow_guard`.
        if matches!(got.inner(), Ty::Sum(_))
            && matches!(want.inner(), Ty::Sum(_))
            && !self.guarded
            && let Some(plan) = self.asserted(&got, want)
            && !matches!(plan, crate::relation::Asserted::Tagged)
        {
            let read = self.read_asserted(&plan, v, &got, r, want, Repr::F64)?;
            return Ok((RValue::Use(read), want.clone(), Repr::F64));
        }
        if !self.narrow_guard(&v, &got, want) {
            return Ok((RValue::Use(v), got, r));
        }
        // The cell holds all sixty-four bits whatever representation a
        // `number` has elsewhere in the program.
        let wr = if want.inner().is_num() { Repr::F64 } else { r };
        self.guarded = true;
        let out = self.convert(RValue::Use(v), got, r, want, wr);
        self.guarded = false;
        Ok(out)
    }

    /// The test that a tagged value holds the member a narrowing names,
    /// stopping the program where it does not: the tag first, and for a
    /// described box, which stands for every object type, the id of the
    /// type it was boxed as. Whether there was anything to test.
    pub(in crate::build) fn narrow_guard(&mut self, v: &Operand, got: &Ty, want: &Ty) -> bool {
        let Some(ok) = self.narrow_test(v, got, want) else { return false };
        let good = self.fresh();
        let bad = self.fresh();
        self.terminate(Term::If { cond: ok, then: good, else_: bad });
        self.start(bad);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(good);
        true
    }

    pub(in crate::build) fn narrow_test(&mut self, v: &Operand, got: &Ty, want: &Ty) -> Option<Operand> {
        self.narrow_test_with(v, got, want, FnMatch::Any)
    }

    pub(in crate::build) fn narrow_test_with(
        &mut self,
        v: &Operand,
        got: &Ty,
        want: &Ty,
        fn_match: FnMatch,
    ) -> Option<Operand> {
        if matches!(want.inner(), Ty::Any | Ty::Unknown | Ty::Never | Ty::Sum(_))
            || matches!(want.inner(), Ty::Awaitable(inner) if matches!(inner.inner(), Ty::Any | Ty::Unknown))
        {
            return None;
        }
        let of = got.inner().clone();
        if fn_match == FnMatch::Any
            && matches!((&of, want.inner()), (Ty::Sum(_), Ty::Fn(_)))
            && let Some(ms) = self.a.tagged_members(&of)
            && !ms.contains(&Ty::Described)
        {
            let fn_tags: Vec<u8> = ms
                .iter()
                .filter(|m| matches!(m.inner(), Ty::Fn(_)))
                .filter_map(|m| self.a.slot_of(&of, m).map(|(_, tag)| tag))
                .collect();
            if fn_tags.len() >= 2 {
                let seen = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
                let mut ok: Option<Operand> = None;
                for tag in fn_tags {
                    let eq = self.into_temp(
                        RValue::Binary(
                            BinOp::Eq,
                            seen.clone(),
                            Operand::Const(Const::Int(i64::from(tag))),
                        ),
                        Ty::Bool,
                        Repr::Int,
                    );
                    ok = Some(match ok {
                        None => eq,
                        Some(prev) => self.into_temp(
                            RValue::Binary(BinOp::BitOr, prev, eq),
                            Ty::Bool,
                            Repr::Int,
                        ),
                    });
                }
                let mut ok = ok?;
                if let Some(nullish) = want.nullish() {
                    for (allowed, absent) in
                        [(nullish.null, Const::Null), (nullish.undef, Const::Undef)]
                    {
                        if allowed {
                            let missing = self.into_temp(
                                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(absent)),
                                Ty::Bool,
                                Repr::Int,
                            );
                            ok = self.into_temp(
                                RValue::Binary(BinOp::BitOr, ok, missing),
                                Ty::Bool,
                                Repr::Int,
                            );
                        }
                    }
                }
                return Some(ok);
            }
        }
        let member = self.tagged_member_for(&of, want.inner())?;
        let (_, tag) = self.a.slot_of(&of, &member)?;
        let seen = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
        let mut ok = self.into_temp(
            RValue::Binary(BinOp::Eq, seen, Operand::Const(Const::Int(i64::from(tag)))),
            Ty::Bool,
            Repr::Int,
        );
        // A described box says which type is in it, and only that type
        // may come out: a `Date` handed over where a `Foo` was wanted is
        // the wrong answer this exists to stop.
        if member == Ty::Described {
            if let Ty::Fn(target) = want.inner() {
                let (adapt, same, _) = self.unbox_function_candidates(&of, target);
                let out = self.temp(Ty::Bool, Repr::Int);
                let (check_id, yes_bb, no_bb, join_bb) =
                    (self.fresh(), self.fresh(), self.fresh(), self.fresh());
                let non_null = self.into_temp(
                    RValue::Binary(BinOp::Ne, v.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let non_undef = self.into_temp(
                    RValue::Binary(BinOp::Ne, v.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let present = self.into_temp(
                    RValue::Binary(BinOp::BitAnd, non_null, non_undef),
                    Ty::Bool,
                    Repr::Int,
                );
                let is_desc = self.into_temp(
                    RValue::Binary(BinOp::BitAnd, ok, present),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: is_desc, then: check_id, else_: no_bb });
                self.start(check_id);
                // Where the target is a single function (or a sum with at most
                // one function member), any boxed function is that member and
                // `unbox_function` adapts its signature. When a target sum
                // carries multiple distinct function members (`exact_fn`),
                // dispatch on the compatible `DescId`s so earlier arms do not
                // swallow functions belonging to later arms.
                let one_fn_member = fn_match == FnMatch::Any
                    && self
                        .a
                        .tagged_members(&of)
                        .is_some_and(|ms| ms.iter().filter(|m| matches!(m.inner(), Ty::Fn(_))).count() <= 1);
                if one_fn_member {
                    let is = self.into_temp(
                        RValue::DescIs { value: v.clone(), ask: crate::mir::DescAsk::Word("function"), tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond: is, then: yes_bb, else_: no_bb });
                    self.start(yes_bb);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join_bb));
                    self.start(no_bb);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                    self.terminate(Term::Goto(join_bb));
                    self.start(join_bb);
                    ok = Operand::Copy(Place::Local(out));
                } else {
                    let id = self.into_temp(RValue::DescId(v.clone()), Ty::Num, Repr::Int);
                    let mut arms: Vec<(Const, BlockId)> = Vec::new();
                    let mut fresh: Vec<Ty> = Vec::new();
                    let mut seen_ids: HashSet<i64> = HashSet::default();
                    let target_fixed = target.params.len() - usize::from(target.rest);
                    let want_fn = Ty::Fn(Arc::clone(target));
                    for cand in std::iter::once(want_fn).chain(same).chain(adapt) {
                        if fn_match == FnMatch::SameArity
                            && !matches!(
                                &cand,
                                Ty::Fn(sig) if sig.params.len() - usize::from(sig.rest) == target_fixed
                            )
                        {
                            continue;
                        }
                        if let Some(id_val) = self.known_desc_id(&cand) {
                            if seen_ids.insert(id_val) {
                                arms.push((Const::Int(id_val), yes_bb));
                            }
                        } else if !fresh.contains(&cand) {
                            fresh.push(cand);
                        }
                    }
                    let default_bb = if fresh.is_empty() { no_bb } else { self.fresh() };
                    if arms.is_empty() {
                        self.terminate(Term::Goto(default_bb));
                    } else {
                        self.terminate(Term::Switch { scrutinee: id.clone(), arms, default: default_bb });
                    }
                    if !fresh.is_empty() {
                        self.start(default_bb);
                        let desc_len = (self.cached_described_ids.len() + self.fresh_descs.len()) as i64;
                        let is_fresh = self.into_temp(
                            RValue::Binary(BinOp::Ge, id, Operand::Const(Const::Int(desc_len))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let fresh_bb = self.fresh();
                        self.terminate(Term::If { cond: is_fresh, then: fresh_bb, else_: no_bb });
                        self.start(fresh_bb);
                        for cand in fresh {
                            let is = self.into_temp(
                                RValue::DescIs { value: v.clone(), ask: crate::mir::DescAsk::Exact(cand), tag },
                                Ty::Bool,
                                Repr::Int,
                            );
                            let next_bb = self.fresh();
                            self.terminate(Term::If { cond: is, then: yes_bb, else_: next_bb });
                            self.start(next_bb);
                        }
                        self.terminate(Term::Goto(no_bb));
                    }
                    self.start(yes_bb);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join_bb));
                    self.start(no_bb);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                    self.terminate(Term::Goto(join_bb));
                    self.start(join_bb);
                    ok = Operand::Copy(Place::Local(out));
                }
            } else {
                let ask = match want.inner() {
                    Ty::Class(c) => Some(crate::mir::DescAsk::Class(c.clone())),
                    other if crate::ty::boxable(other) => {
                        Some(crate::mir::DescAsk::builtin(other.clone()))
                    }
                    _ => None,
                };
                if let Some(ask) = ask {
                    let is = self.into_temp(
                        RValue::DescIs { value: v.clone(), ask, tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    ok = is;
                }
            }
        }
        if let Some(nullish) = want.nullish() {
            for (allowed, absent) in [(nullish.null, Const::Null), (nullish.undef, Const::Undef)] {
                if allowed {
                    let missing = self.into_temp(RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(absent)), Ty::Bool, Repr::Int);
                    ok = self.into_temp(RValue::Binary(BinOp::BitOr, ok, missing), Ty::Bool, Repr::Int);
                }
            }
        }
        Some(ok)
    }

    /// `convert` with the guard already made.
    pub(in crate::build) fn convert_unguarded(&mut self, rv: RValue, ty: Ty, repr: Repr, want: &Ty, wr: Repr) -> (RValue, Ty, Repr) {
        let was = std::mem::replace(&mut self.guarded, true);
        let out = self.convert(rv, ty, repr, want, wr);
        self.guarded = was;
        out
    }

    /// Whether a read out of an `unknown` needs no test: the target is a
    /// member the cell can only hold one way, `undefined` being the null
    /// pointer, or a tagged type itself.
    fn narrowing_proved(&self, _ty: &Ty, want: &Ty) -> bool {
        matches!(want.inner(), Ty::Undef | Ty::Null | Ty::Void | Ty::Never | Ty::Unknown | Ty::Sum(_))
    }

    /// A boxed optional compared with a value of the type it holds.
    ///
    /// Absent equals nothing, which is what `undefined === true` answers, so
    /// the test is the absence first and the held value second.
    fn boxed_opt_eq(
        &mut self,
        (bv, bt): (Operand, Ty),
        (ov, ot, or_): (Operand, Ty, Repr),
        eq: bool,
        (ty, repr): (Ty, Repr),
    ) -> (RValue, Ty, Repr) {
        let held = bt.inner().clone();
        let out = self.temp(Ty::Bool, Repr::Int);
        let join = self.fresh();
        let absent = self.is_nullish(bv.clone(), &bt);
        let gone = self.fresh();
        let here = self.fresh();
        self.terminate(Term::If { cond: absent, then: gone, else_: here });

        self.start(gone);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Bool(!eq))),
        ));
        self.terminate(Term::Goto(join));

        self.start(here);
        let hr = if held.is_bool() { Repr::Int } else { Repr::F64 };
        let inner = self.into_temp(RValue::Unbox(bv, held.clone()), held.clone(), hr);
        let (orv, ot, or_) = self.convert(RValue::Use(ov), ot, or_, &held, hr);
        let other = self.materialise(orv, ot, or_);
        let op = if eq { BinOp::Eq } else { BinOp::Ne };
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Binary(op, inner, other),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let _ = (ty, repr);
        (RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int)
    }

    /// Park on a promise and come back with what it settled with.
    ///
    /// Factored out so an optional promise can take the same path once the
    /// absence has been ruled out.
    pub(in crate::build) fn await_one(
        &mut self,
        p: Operand,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<Operand> {
        let _ = span;
        let (rv, ty, repr) = self.await_value(p, ty.clone(), repr)?;
        Ok(self.materialise(rv, ty, repr))
    }

    /// The object a value crosses into a structural type as.
    ///
    /// One closure per method, each over the value itself, and the code is a
    /// thunk the emitter writes from the member's own lowering. The value is
    /// captured the way a lambda captures, so the closure's release is the
    /// environment's and the receiver is let go with the witness.
    pub(in crate::build) fn witness(
        &mut self,
        rv: RValue,
        ty: Ty,
        repr: Repr,
        shape: u32,
        want: &Ty,
        wr: Repr,
    ) -> (RValue, Ty, Repr) {
        let value = self.materialise(rv, ty.clone(), repr);
        // In Phase 2 every `Ty::Iface` value is view-independent (`TS_OBJ_PLAIN`
        // or `TS_OBJ_DESC`), so any `Iface(from) -> Iface(shape)` flows directly
        // via 0-instruction `RValue::Recast` (or `ViewOf` for aliased views)
        // and `view_flows` propagates every live concrete receiver from `from`
        // into `shape` without ever registering a nested `vt.<shape>.iface_<from>`.
        if let Ty::Iface(from) = ty.inner() {
            let from = *from;
            if from == shape {
                return (RValue::Use(value), want.clone(), wr);
            }
            self.view_flows.insert((from, shape));
            self.recast_pairs.insert((from, shape), String::new());
            if self.a.aliased_views.read().unwrap().contains(&from) {
                self.always_active_flows.insert((from, shape));
                self.ensure_views(shape);
                return (RValue::ViewOf { value, view: shape }, want.clone(), wr);
            }
            return (RValue::Recast { value, from, to: shape }, want.clone(), wr);
        }
        let vtable = format!(
            "vt.{}.{}",
            shape,
            crate::ty::sanitise_ty(&format!("{}", ty.inner()))
        );
        self.ensure_witness_table(&vtable, ty.inner(), shape);
        let unwrapped = crate::mir::is_unwrapped_iface_receiver(self.a, &ty);
        (RValue::IfaceNew { value, vtable, on_stack: false, unwrapped }, want.clone(), wr)
    }

    pub(in crate::build) fn reference_identity(&mut self, value: Operand, ty: &Ty) -> Operand {
        let rv = match ty.inner() {
            Ty::Iface(_) => RValue::IfaceIdentity(value),
            Ty::Fn(_) => self.rt_call("ts_closure_identity", vec![value], Ty::Undef, Repr::F64),
            _ => return value,
        };
        self.into_temp(rv, Ty::Undef, Repr::F64)
    }

    /// `x === y` where one side is a tagged cell and the other is a value of
    /// one of its members.
    ///
    /// A member the tagged type does not name can never be in the cell, so the
    /// answer is a constant. Otherwise the encoding decides: `null` and the
    /// two booleans are singletons and an object is itself, so all three are
    /// the word compared against the word the widening would have built. A
    /// string is its contents and a number is a cell of its own, and those two
    /// go to a helper.
    fn tagged_eq(
        &mut self,
        tagged: (Operand, Ty),
        other: (Operand, Ty, Repr),
        eq: bool,
        out: (Ty, Repr),
    ) -> (RValue, Ty, Repr) {
        let (tv, tt) = tagged;
        let (ov, ot, or_) = other;
        let (ty, repr) = out;
        let of = tt.inner().clone();
        let not = |v: RValue, s: &mut Self| {
            if eq {
                v
            } else {
                let o = s.into_temp(v, Ty::Bool, Repr::Int);
                RValue::Unary(UnOp::Not, o)
            }
        };
        let Some(m) = self.tagged_member_for(&of, ot.inner()) else {
            return (RValue::Use(Operand::Const(Const::Bool(!eq))), Ty::Bool, Repr::Int);
        };
        let Some((slot, tag)) = self.a.slot_of(&of, &m) else {
            return (RValue::Use(Operand::Const(Const::Bool(!eq))), Ty::Bool, Repr::Int);
        };
        let tag = Operand::Const(Const::Int(i64::from(tag)));
        match m {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let (rv, t, r) =
                    self.convert(RValue::Use(ov), ot, or_, &Ty::Str, Repr::F64);
                let s = self.materialise(rv, t, r);
                let c = self.rt_call("ts_sum_eq_str", vec![tv, s, tag], Ty::Bool, Repr::Int);
                let c = not(c, self);
                (c, Ty::Bool, Repr::Int)
            }
            Ty::Num | Ty::NumSet(_) => {
                let d = self.coerce(ov, ot, or_, Repr::F64);
                let c = self.rt_call("ts_sum_eq_num", vec![tv, d, tag], Ty::Bool, Repr::Int);
                let c = not(c, self);
                (c, Ty::Bool, Repr::Int)
            }
            // A described box is sixteen bytes the allocator handed out, so
            // tagging the other side the way the arm below does makes a second
            // box and compares two addresses that can never be the same:
            // `const u: unknown = e; u === e` answered false for the `e` the
            // line above had put in `u`. What the box holds is the value
            // itself, so the comparison reads it back, under the tag test that
            // says there is one there to read.
            Ty::Described => {
                let out = self.temp(Ty::Bool, Repr::Int);
                let join = self.fresh();
                let held = self.into_temp(RValue::SumTag(tv.clone()), Ty::Num, Repr::Int);
                let is = self.into_temp(
                    RValue::Binary(BinOp::Eq, held, tag),
                    Ty::Bool,
                    Repr::Int,
                );
                let yes = self.fresh();
                let no = self.fresh();
                self.terminate(Term::If { cond: is, then: yes, else_: no });
                self.start(no);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Bool(!eq))),
                ));
                self.terminate(Term::Goto(join));
                self.start(yes);
                // The word in the box, not a reference to it. Reading it at
                // the member's own type gives the counting pass a `Date` it
                // takes and gives back, and what `--rc-check` finds is a dup
                // of one already freed; the comparison wants an address and
                // nothing else, which is what the witness arm above reads for
                // the same reason.
                let held = self.sum_get(&of, ot.inner(), tv);
                let inner = self.into_temp(held, Ty::Undef, Repr::F64);
                let op = if eq { BinOp::Eq } else { BinOp::Ne };
                let c = self.into_temp(RValue::Binary(op, inner, ov), Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(c)));
                self.terminate(Term::Goto(join));
                self.start(join);
                (RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int)
            }
            _ => {
                let (rv, t, r) = self.convert(RValue::Use(ov), ot, or_, &m, or_);
                let o = self.materialise(rv, t, r);
                let Some((_, tagn)) = self.a.slot_of(&of, &m) else {
                    return (RValue::Use(Operand::Const(Const::Bool(!eq))), Ty::Bool, Repr::Int);
                };
                let w = self.into_temp(
                    RValue::SumNew { tag: tagn, slot, value: o, desc: None, on_stack: false },
                    of,
                    Repr::F64,
                );
                let op = if eq { BinOp::Eq } else { BinOp::Ne };
                (RValue::Binary(op, tv, w), ty, repr)
            }
        }
    }

    /// Two tagged values compared by what their slots hold.
    ///
    /// Each side is passed the table `ty::sum_kinds` wrote for its own type,
    /// so the runtime reads a tag it was not given the meaning of only where
    /// the two types disagree, and there the kinds still agree.
    ///
    /// `same` asks for `SameValueZero`, which is what a scan for a value uses
    /// and what tells `includes` from `indexOf`: only `NaN` separates the two.
    pub(in crate::build) fn sum_eq_call(
        &mut self,
        l: Operand,
        lt: &Ty,
        r: Operand,
        rt: &Ty,
        same: bool,
    ) -> RValue {
        self.sum_compare_call(l, lt, r, rt, i64::from(same))
    }

    pub(in crate::build) fn sum_compare_call(
        &mut self,
        l: Operand,
        lt: &Ty,
        r: Operand,
        rt: &Ty,
        mode: i64,
    ) -> RValue {
        let table = |b: &Self, t: &Ty| {
            Operand::Const(Const::Int(
                b.a.tagged_slots(t.inner()).map_or(0, |s| crate::ty::sum_kinds(&s)),
            ))
        };
        let (ls, rs) = (table(self, lt), table(self, rt));
        let nan = Operand::Const(Const::Int(mode));
        // The same word is the same value unless it is a number cell holding
        // `NaN` under `===`, so where that cannot be, the call is only asked
        // about two words that differ. An emitter's `name === lastName` is
        // that: one string pointer, compared once per event.
        let numeric = |b: &Self, t: &Ty| {
            b.a.tagged_slots(t.inner()).is_none_or(|s| s.iter().any(|(m, ..)| m.is_num()))
        };
        if mode != 0 || !numeric(self, lt) || !numeric(self, rt) {
            let out = self.temp(Ty::Bool, Repr::Int);
            let same = self.into_temp(RValue::Binary(BinOp::Eq, l.clone(), r.clone()), Ty::Bool, Repr::Int);
            let (yes, no, done) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: same, then: yes, else_: no });
            self.start(yes);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
            self.terminate(Term::Goto(done));
            self.start(no);
            let call = self.rt_call("ts_sum_eq", vec![l, r, ls, rs, nan], Ty::Bool, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(out), call));
            self.terminate(Term::Goto(done));
            self.start(done);
            return RValue::Use(Operand::Copy(Place::Local(out)));
        }
        self.rt_call("ts_sum_eq", vec![l, r, ls, rs, nan], Ty::Bool, Repr::Int)
    }

    fn sum_eq(
        &mut self,
        left: (Operand, Ty),
        right: (Operand, Ty),
        eq: bool,
    ) -> (RValue, Ty, Repr) {
        let (l, lt) = left;
        let (r, rt) = right;
        let c = self.sum_eq_call(l, &lt, r, &rt, false);
        if eq {
            return (c, Ty::Bool, Repr::Int);
        }
        let o = self.into_temp(c, Ty::Bool, Repr::Int);
        (RValue::Unary(UnOp::Not, o), Ty::Bool, Repr::Int)
    }

    /// How an element of `T[]` is held. Only `number` has a choice, and it is
    /// a whole-program one: see `Analysis::num_elem`.
    pub(in crate::build) fn elem_r(&self, elem: &Ty) -> Repr {
        self.a.elem_repr(elem)
    }

    /// `convert` for a value on its way into an array's payload.
    ///
    /// The element representation is what `infer.rs` demotes on the first
    /// store it cannot prove integral, so a double arriving at an `i64`
    /// element means that fixpoint missed this site. Truncating it here would
    /// answer `a[0] = 0.5; a[0]` with `0`, so it names the expression instead.
    fn elem_convert(
        &mut self,
        rv: RValue,
        ty: Ty,
        repr: Repr,
        elem: &Ty,
        elem_repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if elem_repr == Repr::Int && ty.is_num() && repr == Repr::F64 {
            return err(
                self.file,
                span,
                "this value is a double, but the array holds its numbers as \
                 integers: the element representation fixpoint missed this write",
            );
        }
        Ok(self.convert(rv, ty, repr, elem, elem_repr))
    }


    pub(in crate::build) fn runtime_array(&self, elem: &Ty, what: &str, span: Span) -> R<()> {
        if elem.is_num() && self.a.elem_repr(elem) == Repr::Int {
            return err(
                self.file,
                span,
                format!(
                    "`{what}` hands back an array of doubles, but the program \
                     holds array numbers as integers: the element representation \
                     fixpoint missed this snapshot"
                ),
            );
        }
        Ok(())
    }

    /// `expr_as` for a value on its way into an array's payload.
    pub(in crate::build) fn elem_as(
        &mut self,
        e: &'a Expression<'a>,
        elem: &Ty,
        elem_repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, ty, repr) = self.expr(e)?;
        self.elem_convert(rv, ty, repr, elem, elem_repr, e.span())
    }

    /// Force an rvalue into an operand, introducing a temporary when it is not
    /// already one.
    /// A promise already resolved with `value`.
    ///
    /// A pointer goes over as a pointer rather than as bits, and that is the
    /// whole of it. `RValue::ToBits` makes the conversion the value's last
    /// read, so the release pass puts the release *there*, before the promise
    /// it was on its way to has taken its own reference: `await
    /// Promise.resolve("a" + b)` freed the string and then resolved with it,
    /// and only a heap one showed it, because a literal's count is zero and a
    /// release of one does nothing. Passing the pointer means the value dies at
    /// the call, which is a place the pass knows to release after.
    ///
    /// A number or a boolean is not counted and has no such problem, and has to
    /// go over as bits because that is the only way a double fits.
    /// A module's namespace as a value. The type is the whole of it, so the
    /// word holds nothing, but it is a word that is there: `undefined` is
    /// the null pointer, and a `typeof import("./m") | undefined` has to
    /// tell the two apart. A static string is never counted or freed.
    pub(in crate::build) fn module_word(&mut self, dep: Dep) -> (RValue, Ty, Repr) {
        if matches!(dep, Dep::Builtin("Object.prototype")) {
            let rv = self.rt_call("ts_object_prototype", vec![], Ty::Unknown, Repr::F64);
            return (rv, Ty::Unknown, Repr::F64);
        }
        let tag = match dep {
            Dep::Builtin(name) => format!("\0module:{name}"),
            Dep::File(id) => format!("\0module:file:{id}"),
            Dep::Wasm(id) => format!("\0module:wasm:{id}"),
            Dep::Napi(id, _) => format!("\0module:napi:{id}"),
            Dep::AnyBuiltin => "\0module:any".to_string(),
        };
        let word = Operand::Const(Const::Str(self.intern(&tag)));
        (RValue::Use(word), Ty::Module(dep), Repr::F64)
    }

    pub(in crate::build) fn resolved_promise(
        &mut self,
        o: Operand,
        vt: Ty,
        vr: Repr,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        let ops = Operand::Const(Const::ValueOps(vt.clone()));
        if vt.ll() == "ptr" {
            self.used_rt.insert("ts_promise_resolved_obj");
            return self.rt_call("ts_promise_resolved_obj", vec![o, ops], ty, repr);
        }
        let o = self.coerce(o, vt, vr, Repr::F64);
        let bits = self.into_temp(RValue::ToBits(o), Ty::Num, Repr::Int);
        self.used_rt.insert("ts_promise_resolved");
        self.rt_call("ts_promise_resolved", vec![bits, ops], ty, repr)
    }

    /// Waiting on one value that may or may not be a promise.
    ///
    /// A value that is not a promise still suspends: JavaScript wraps it in a
    /// resolved one, so a body that waits on a plain value comes back on the
    /// next turn rather than running straight through. `for await` over an
    /// ordinary array and `Array.fromAsync` draining one are both this, which
    /// is why it is here rather than written out at each.
    pub(in crate::build) fn await_settled(
        &mut self,
        v: Operand,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        if let Ty::Promise(t) = ty.inner() {
            let inner = (**t).clone();
            let ir = self.elem_r(&inner);
            return self.await_value(v, inner, ir);
        }
        let held = Ty::Promise(Arc::new(ty.clone()));
        let rv = self.resolved_promise(v, ty.clone(), repr, held.clone(), Repr::F64);
        let p = self.materialise(rv, held, Repr::F64);
        self.await_value(p, ty, repr)
    }

    /// `for await` over a *sync* source, which is not one `await`.
    ///
    /// The specification wraps the iterator in `CreateAsyncFromSyncIterator`,
    /// whose `next()` answers a promise carrying the element and whose
    /// continuation resolves that promise with the element. A turn goes to
    /// each, so node schedules two per element and does it whether the array
    /// holds numbers or promises. One of them read a `for await (const v of
    /// [1, 2])` a turn early, which shows wherever something else is awaiting
    /// alongside the loop.
    pub(in crate::build) fn await_sync_element(
        &mut self,
        v: Operand,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, t, r) = self.await_settled(v, ty, repr)?;
        let held = self.materialise(rv, t.clone(), r);
        self.await_settled(held, t, r)
    }

    /// `await` of a value already in hand, which is every `await` once its
    /// operand is evaluated and what a `finally` does with its callback's
    /// answer. `ty` is what the wait settles with.
    pub(in crate::build) fn await_operand(
        &mut self, p: Operand, pt: Ty, pr: Repr, ty: Ty, repr: Repr, span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if matches!(pt.inner(), Ty::Unknown) {
            let promise = Ty::Promise(Arc::new(Ty::Unknown));
            let output = self.temp(promise.clone(), Repr::F64);
            let (test, tt, tr) = self.instance_value_test(p.clone(), &pt, &promise)?;
            let cond = self.materialise(test, tt, tr);
            let yes = self.fresh();
            let no = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond, then: yes, else_: no });
            self.start(yes);
            let (rv, _, _) = self.checked_narrow(RValue::Use(p.clone()), pt.clone(), pr, &promise)?;
            self.emit(StmtKind::Assign(Place::Local(output), rv));
            self.terminate(Term::Goto(join));
            self.start(no);
            let rv = self.resolved_promise(p, pt, pr, promise, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(output), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            let (rv, got, r) = self.await_value(Operand::Copy(Place::Local(output)), Ty::Unknown, Repr::F64)?;
            return Ok(self.convert(rv, got, r, &ty, repr));
        }
        // A union holding a promise: each member becomes a promise of
        // what the union settles to, the promise by its value view and
        // anything else as one already settled, and that is awaited.
        if let Some(members) = self.a.tagged_members(pt.inner())
            && members.iter().any(|m| matches!(m, Ty::Promise(_)))
        {
            let promise = Ty::Promise(Arc::new(ty.clone()));
            let source = pt.inner().clone();
            let held = if pt.is_opt() {
                let out = self.temp(promise.clone(), Repr::F64);
                let absent = self.is_nullish(p.clone(), &pt);
                let (gone, here, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: absent, then: gone, else_: here });
                self.start(gone);
                let rv = self.resolved_promise(p.clone(), pt.clone(), pr, promise.clone(), Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(here);
                let (crv, ct, cr) = self.convert(RValue::Use(p), pt.clone(), pr, &source, Repr::F64);
                let inner = self.materialise(crv, ct, cr);
                let (rv, _, _) = self.promise_of_members(inner, &source, &promise, span)?;
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(join);
                Operand::Copy(Place::Local(out))
            } else {
                let (rv, _, _) = self.promise_of_members(p, &source, &promise, span)?;
                self.materialise(rv, promise.clone(), Repr::F64)
            };
            let (rv, got, r) = self.await_value(held, ty.clone(), Repr::F64)?;
            return Ok(self.convert(rv, got, r, &ty, repr));
        }
        // `await undefined` is `undefined`. A promise that may not be
        // there is the absence first: handing the null pointer to
        // `ts_await` read a promise that was never allocated, which is
        // what `await command.run(ctx)` is when the handler answered
        // with nothing.
        if pt.is_opt() && matches!(pt.inner(), Ty::Promise(_)) {
            // A promise of nothing has no slot to answer through, and
            // a local of `void` is not a local at all.
            let out = (!matches!(ty, Ty::Void | Ty::Never))
                .then(|| self.temp(ty.clone(), repr));
            let join = self.fresh();
            let absent = self.is_nullish(p.clone(), &pt);
            let gone = self.fresh();
            let here = self.fresh();
            self.terminate(Term::If { cond: absent, then: gone, else_: here });
            self.start(gone);
            // The absence is awaited as any value that is not a promise is,
            // so the body still comes back a turn later.
            self.await_turn();
            if let Some(o) = out {
                self.emit(StmtKind::Assign(
                    Place::Local(o),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
            }
            self.terminate(Term::Goto(join));
            self.start(here);
            let inner = pt.inner().clone();
            let (crv, ct, cr) =
                self.convert(RValue::Use(p), pt, pr, &inner, Repr::F64);
            let held = self.materialise(crv, ct, cr);
            // What the promise settles with, read as that and then held as
            // the answer, which may also be the absence.
            let settled = match &inner {
                Ty::Promise(value) if ty.is_opt() && !value.is_opt() && !matches!(**value, Ty::Void | Ty::Undef) => (**value).clone(),
                _ => ty.clone(),
            };
            let sr = if settled == ty { repr } else if settled.is_bool() { Repr::Int } else { Repr::F64 };
            let got = self.await_one(held, &settled, sr, span)?;
            let (got, _, _) = self.convert(RValue::Use(got), settled, sr, &ty, repr);
            if let Some(o) = out {
                self.emit(StmtKind::Assign(Place::Local(o), got));
            }
            self.terminate(Term::Goto(join));
            self.start(join);
            let answer = match out {
                Some(o) => Operand::Copy(Place::Local(o)),
                None => Operand::Const(Const::Undef),
            };
            return Ok((RValue::Use(answer), ty, repr));
        }
        // `await` of something that is not a promise still suspends.
        // JavaScript wraps it in a resolved one, so a body that awaits
        // a plain value comes back on the next turn rather than
        // running straight through, and `console.log` between the two
        // lands where node puts it. Handing the value to `ts_await`
        // unwrapped produced IR that did not verify.
        let p = if matches!(pt.inner(), Ty::Promise(_)) {
            p
        } else {
            let held = Ty::Promise(Arc::new(pt.clone()));
            let rv =
                self.resolved_promise(p, pt, pr, held.clone(), Repr::F64);
            self.materialise(rv, held, Repr::F64)
        };
        self.await_value(p, ty, repr)
    }

    /// Awaiting a promise, wherever the `await` came from.
    ///
    /// A terminator, because `coro.rs` splits the body here: the half after it
    /// becomes a resume target. Awaiting a rejected promise throws, so it
    /// carries an unwind edge like any other call that can. The promise
    /// carries its value as raw bits.
    pub(in crate::build) fn await_value(&mut self, p: Operand, ty: Ty, repr: Repr) -> R<(RValue, Ty, Repr)> {
        let dest = self.temp(Ty::Num, Repr::Int);
        let next = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: p.clone(),
            dest: Some(Place::Local(dest)),
            ret: next,
            unwind,
        });
        self.start(next);
        let bits = Operand::Copy(Place::Local(dest));
        self.used_rt.insert("ts_await");
        // `await Promise.reject(e)` has no value type: it throws. There is
        // nothing to unpack and no slot to unpack it into.
        if ty == Ty::Never {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        // A `void` answer is no bits at all unless the function behind the
        // promise answered something, which a handler read through
        // `Function` may, and that something came counted.
        if ty == Ty::Void {
            let some = self.into_temp(RValue::Binary(BinOp::Ne, bits.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
            let (release, done) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: some, then: release, else_: done });
            self.start(release);
            let call = self.rt_call("ts_promise_release_value", vec![p, bits], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(done));
            self.start(done);
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        let value = self.unpack_promise_value(p, bits, &ty, repr)?;
        Ok((RValue::Use(value), ty, repr))
    }

    pub(in crate::build) fn unpack_promise_value(
        &mut self, promise: Operand, bits: Operand, ty: &Ty, repr: Repr,
    ) -> R<Operand> {
        self.unpack_producer_value(crate::infer::ValueProducer::Promise, promise, bits, ty, repr)
    }

    pub(in crate::build) fn unpack_generator_value(
        &mut self, generator: Operand, bits: Operand, ty: &Ty, repr: Repr,
    ) -> R<Operand> {
        self.unpack_producer_value(crate::infer::ValueProducer::Generator, generator, bits, ty, repr)
    }

    fn unpack_producer_value(
        &mut self, kind: crate::infer::ValueProducer, producer: Operand, bits: Operand, ty: &Ty, repr: Repr,
    ) -> R<Operand> {
        let getter = match kind {
            crate::infer::ValueProducer::Promise => "ts_promise_value_ops",
            crate::infer::ValueProducer::Generator => "ts_gen_value_ops",
        };
        self.unpack_tagged(kind, bits, ty, repr, |b| {
            let ops = b.rt_call(getter, vec![producer], Ty::Undef, Repr::F64);
            b.into_temp(ops, Ty::Undef, Repr::F64)
        })
    }

    /// Bits a producer holds, read as `ty`: directly where nothing of another
    /// type can reach it, and otherwise by asking `ops` which type wrote them.
    pub(in crate::build) fn unpack_tagged(
        &mut self, kind: crate::infer::ValueProducer, bits: Operand, ty: &Ty, repr: Repr,
        ops: impl FnOnce(&mut Self) -> Operand,
    ) -> R<Operand> {
        #[derive(PartialEq, Eq, Hash)]
        enum ValueOpsKey {
            Num,
            Bool,
            Runtime(&'static str),
            Exact(Ty),
        }

        let value_ops_key = |t: &Ty| -> ValueOpsKey {
            if t.is_num() && !t.is_opt() {
                ValueOpsKey::Num
            } else if t.is_bool() && !t.is_opt() {
                ValueOpsKey::Bool
            } else if crate::own::table::runtime_value_ops(t) {
                if let Some(b) = crate::ty::builtin(t) {
                    ValueOpsKey::Runtime(b.elem_ops)
                } else if *t == Ty::Str {
                    ValueOpsKey::Runtime("@ts_elem_str")
                } else {
                    ValueOpsKey::Exact(t.clone())
                }
            } else {
                ValueOpsKey::Exact(t.clone())
            }
        };

        let mut sources = std::collections::BTreeSet::from([ty.clone()]);
        // A generator boxed into `unknown` may have been collected into
        // `a.described` after `asserted_in` ran, or narrowed back without
        // `asserted_in`. Include its yielded, returned, and sent types when
        // they can flow into `ty`.
        let mut described_sources: Vec<Ty> = Vec::new();
        if kind == crate::infer::ValueProducer::Generator {
            for boxed in self.a.described.iter().chain(self.fresh_descs.iter()) {
                if let Ty::Gen(gy, gr, gs) = boxed {
                    for from in [gy.as_ref(), gr.as_ref()] {
                        if from != ty && !matches!(from, Ty::Never | Ty::Void) {
                            described_sources.push(from.clone());
                        }
                    }
                    if gs.as_ref() == ty
                        || (matches!(gs.as_ref(), Ty::Unknown | Ty::Any)
                            && matches!(ty, Ty::Unknown | Ty::Any))
                    {
                        described_sources.push(Ty::Unknown);
                        described_sources.push(Ty::Any);
                    }
                }
            }
        }
        if !described_sources.is_empty() {
            let boxed = std::cell::RefCell::default();
            let assuming = std::cell::RefCell::default();
            let widened = std::cell::RefCell::default();
            let viewed = std::cell::RefCell::default();
            let js_erased = self.graph.unit(self.file).program.source_type.is_javascript();
            let relation = crate::relation::TypeRelation {
                a: self.a,
                boxed: &boxed,
                assuming: &assuming,
                widened: &widened,
                viewed: &viewed,
                no_views: false,
                type_level: true,
                js_erased,
            };
            for from in described_sources {
                if matches!(ty, Ty::Unknown | Ty::Any)
                    || matches!(from, Ty::Unknown | Ty::Any)
                    || relation.compatible(&from, ty)
                    || relation.asserted(&from, ty).is_some()
                {
                    sources.insert(from);
                }
            }
        }
        let views = self.a.value_views.read().unwrap();
        loop {
            let before = sources.len();
            for (producer, from, to) in views.iter() {
                if *producer == kind
                    && (sources.contains(to)
                        || (*to == Ty::Any && sources.contains(&Ty::Unknown))
                        || (*to == Ty::Unknown && sources.contains(&Ty::Any)))
                {
                    sources.insert(from.clone());
                }
            }
            if sources.len() == before { break; }
        }
        drop(views);
        // `@vops(Ty::Unknown)` and `@vops(Ty::Any)` are distinct runtime tables
        // even though both hold tagged `TsVal` cells. Whenever either can reach
        // this unpack site, check both.
        if (sources.contains(&Ty::Unknown) && *ty != Ty::Unknown)
            || (matches!(ty, Ty::Unknown | Ty::Any) && sources.len() > 1)
        {
            sources.insert(Ty::Any);
        }
        if (sources.contains(&Ty::Any) && *ty != Ty::Any)
            || (matches!(ty, Ty::Unknown | Ty::Any) && sources.len() > 1)
        {
            sources.insert(Ty::Unknown);
        }
        sources.remove(ty);
        sources.remove(&Ty::Never);

        let ty_key = value_ops_key(ty);
        let target_first = !matches!(ty, Ty::NumSet(_) | Ty::BoolLit(_) | Ty::UniqueSym(_))
            || !sources.iter().any(|s| value_ops_key(s) == ty_key);

        let num_sources = sources.iter().filter(|s| s.is_num() && !s.is_opt()).count();
        let bool_sources = sources.iter().filter(|s| s.is_bool() && !s.is_opt()).count();
        let sym_sources = sources.iter().filter(|s| matches!(s, Ty::Symbol | Ty::UniqueSym(_))).count();
        let has_ty_num = sources.contains(&Ty::Num);
        let has_ty_bool = sources.contains(&Ty::Bool);
        let has_ty_sym = sources.contains(&Ty::Symbol);

        let mut seen_keys: HashSet<ValueOpsKey> = HashSet::default();
        if target_first {
            seen_keys.insert(ty_key);
        }

        let mut ordered_sources: Vec<Ty> = Vec::with_capacity(sources.len());
        if sources.contains(&Ty::Unknown) && seen_keys.insert(value_ops_key(&Ty::Unknown)) {
            ordered_sources.push(Ty::Unknown);
        }
        if sources.contains(&Ty::Any) && seen_keys.insert(value_ops_key(&Ty::Any)) {
            ordered_sources.push(Ty::Any);
        }
        for source in sources {
            if !seen_keys.insert(value_ops_key(&source)) {
                continue;
            }
            let canonical = if source.is_num() && !source.is_opt() && (num_sources > 1 || has_ty_num) {
                Ty::Num
            } else if source.is_bool() && !source.is_opt() && (bool_sources > 1 || has_ty_bool) {
                Ty::Bool
            } else if matches!(source, Ty::Symbol | Ty::UniqueSym(_)) && (sym_sources > 1 || has_ty_sym) {
                Ty::Symbol
            } else {
                source
            };
            ordered_sources.push(canonical);
        }

        if ordered_sources.is_empty() {
            let value = self.into_temp(RValue::FromBits(bits, ty.clone()), ty.clone(), Repr::F64);
            let (rv, t, r) = self.convert(RValue::Use(value), ty.clone(), Repr::F64, ty, repr);
            return Ok(self.materialise(rv, t, r));
        }
        let ops = ops(self);
        let result = self.temp(ty.clone(), repr);
        let done = self.fresh();
        let direct_bb = self.fresh();
        // `Effect.gen` resumes typed generator yields with `sent: unknown`,
        // so check `@vops(Ty::Unknown)` first when a generator expects a
        // non-`unknown` type (e.g. `any` or `A`) and `Ty::Unknown` is a source.
        // `@ts.eops.Unknown` is disjoint from every other type's `@vops`, so
        // checking it before `ty` preserves exact semantics while putting the
        // hot hit at #1 instead of #2.
        let unknown_first = kind == crate::infer::ValueProducer::Generator
            && target_first
            && ordered_sources.first() == Some(&Ty::Unknown);
        if target_first && !unknown_first {
            let matches_ty = self.into_temp(
                RValue::Binary(BinOp::Eq, ops.clone(), Operand::Const(Const::ValueOps(ty.clone()))),
                Ty::Bool,
                Repr::Int,
            );
            let check_sources = self.fresh();
            self.terminate(Term::If { cond: matches_ty, then: direct_bb, else_: check_sources });
            self.start(check_sources);
        }
        let ordered_len = ordered_sources.len();
        for (idx, source) in ordered_sources.into_iter().enumerate() {
            let matches = self.into_temp(RValue::Binary(BinOp::Eq, ops.clone(),
                Operand::Const(Const::ValueOps(source.clone()))), Ty::Bool, Repr::Int);
            let convert = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: matches, then: convert, else_: next });
            self.start(convert);
            let (value, source) = if source == Ty::Void {
                (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef)
            } else {
                (RValue::FromBits(bits.clone(), source.clone()), source)
            };
            let direct = {
                let boxed = std::cell::RefCell::default();
                let assuming = std::cell::RefCell::default();
                let widened = std::cell::RefCell::default();
                let viewed = std::cell::RefCell::default();
                // A view the source already satisfies is made of it directly,
                // which is the one way to it that keeps every value: through
                // an `unknown`, only a box of the view's own layout would do.
                let view = match ty.inner() {
                    Ty::Iface(_) => true,
                    Ty::Shape(i) => self.a.viewed.contains(i),
                    _ => false,
                };
                let views = view && matches!(source.inner(), Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_));
                let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: !views, type_level: false, js_erased: false };
                let whole = relation.compatible(&source, ty);
                let present = !whole && views && source.is_opt() && !ty.is_opt() && relation.compatible(source.inner(), ty);
                let sum_has_slot = !matches!(ty.inner(), Ty::Sum(_))
                    || matches!(source.inner(), Ty::Sum(_) | Ty::Union(_))
                    || self.tagged_member_for(ty.inner(), source.inner()).is_some();
                (!matches!(source.inner(), Ty::Unknown | Ty::Any) && sum_has_slot && (whole || present), present)
            };
            let (direct, present) = direct;
            // What may be absent where the answer may not be is present or
            // is not the type, and the view is made of what is there.
            let (value, source) = if present {
                let held = self.materialise(value, source.clone(), Repr::F64);
                let absent = self.is_nullish(held.clone(), &source);
                self.stop_where(absent);
                let (payload, _) = self.payload_of(held, &source, Repr::F64);
                (RValue::Use(payload), source.inner().clone())
            } else {
                (value, source)
            };
            // The operations table proves the source type. Preserve ordinary
            // structural widening rather than demand an exact unknown descriptor.
            let (value, _, _) = if direct {
                self.convert(value, source, Repr::F64, ty, repr)
            } else if let Some(reading) = self.asserted(&source, ty).filter(|reading| *reading != crate::relation::Asserted::Widened) {
                // A promise asserted to settle with a narrower type: the test
                // the assertion could not make before there was a value. A
                // source the relation takes as it is, an `any`, is not that
                // and is tested below as the `unknown` it is held as.
                let held = self.materialise(value, source.clone(), Repr::F64);
                let read = self.read_asserted(&reading, held, &source, Repr::F64, ty, repr)?;
                (RValue::Use(read), ty.clone(), repr)
            } else {
                let (value, from, r) = self.convert(value, source, Repr::F64, &Ty::Unknown, Repr::F64);
                let (value, from, r) = self.checked_narrow(value, from, r, ty)?;
                self.convert(value, from, r, ty, repr)
            };
            self.emit(StmtKind::Assign(Place::Local(result), value));
            self.terminate(Term::Goto(done));
            self.start(next);
            if unknown_first && idx == 0 && ordered_len > 1 {
                let matches_ty = self.into_temp(
                    RValue::Binary(BinOp::Eq, ops.clone(), Operand::Const(Const::ValueOps(ty.clone()))),
                    Ty::Bool,
                    Repr::Int,
                );
                let check_rest = self.fresh();
                self.terminate(Term::If { cond: matches_ty, then: direct_bb, else_: check_rest });
                self.start(check_rest);
            }
        }
        self.terminate(Term::Goto(direct_bb));
        self.start(direct_bb);
        let (value, _, _) = self.convert(RValue::FromBits(bits, ty.clone()), ty.clone(), Repr::F64, ty, repr);
        self.emit(StmtKind::Assign(Place::Local(result), value));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok(Operand::Copy(Place::Local(result)))
    }

    pub(in crate::build) fn materialise(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        match rv {
            RValue::Use(o) => o,
            other => self.into_temp(other, ty, repr),
        }
    }

    /// A place read taken now rather than where it is used.
    ///
    /// JavaScript evaluates a list left to right, so `f(i++, i)` passes 5 and
    /// 6. A bare local reads through its place, and the place is read where the
    /// call is rather than where the source wrote it, so both arguments saw the
    /// same value: `f(i++, i, ++i)` answered "5,7,7" against node's "5,6,7".
    ///
    /// Only a list with something impure still to come pays for the temporary.
    /// Everywhere else nothing can move the read, which is every argument list
    /// in the benchmarks.
    pub(in crate::build) fn snapshot(&mut self, o: Operand, ty: &Ty, repr: Repr, rest_impure: bool) -> Operand {
        if !rest_impure || o.place().is_none() {
            return o;
        }
        self.into_temp(RValue::Use(o), ty.clone(), repr)
    }

    /// Whether anything left in a list can write to a place an earlier element
    /// read.
    pub(in crate::build) fn rest_impure(&self, rest: impl Iterator<Item = Option<&'a Expression<'a>>>) -> bool {
        for e in rest {
            match e {
                Some(e) if self.pure_expr(e) => {}
                _ => return true,
            }
        }
        false
    }

    /// An operand for a position that takes ownership of what it is given: a
    /// `return`, or a `throw`.
    ///
    /// A read through a cell borrows, because the cell goes on holding what it
    /// holds. Handing that straight to a caller gives away a reference nobody
    /// gave up, and the caller releases it: the next read of the captured
    /// variable is then a read of freed memory. Every other kind of place read
    /// already arrives through a temporary, where the ordinary rules take a
    /// reference for it; this makes the cell read do the same.
    pub(in crate::build) fn owned(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        if let RValue::Use(o) = &rv
            && matches!(o.place(), Some(Place::Cell(_)))
        {
            return self.into_temp(RValue::Load(o.place().expect("just matched").clone()), ty, repr);
        }
        self.materialise(rv, ty, repr)
    }

    fn ident(&mut self, id: &'a IdentifierReference<'a>) -> R<(RValue, Ty, Repr)> {
        if self.a.unbound_reads.contains(&(self.file, id.span.start)) {
            let message = Operand::Const(Const::Str(self.intern(&format!("{} is not defined", id.name))));
            let throw = self.rt_call("ts_check_initialized", vec![Operand::Const(Const::Undef), message], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            let after = self.fresh();
            self.start(after);
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Never, Repr::F64));
        }
        // `arguments`, which no scope holds a symbol for: the body built it on
        // entry from its own parameters and the count it was called with.
        if id.name == "arguments"
            && let Some(l) = self.ensure_arguments_local()?
        {
            return Ok((RValue::Use(Operand::Copy(Place::Local(l))), Ty::Arguments, Repr::F64));
        }
        let Some(sym) = self.sym_of_ref(id) else {
            // A global the program declared, which has no symbol to look up: the
            // name is the binding. Must only apply when the identifier is not
            // lexically bound in scope (otherwise a module `export const
            // setImmediate` gets shadowed by `(globalThis as { setImmediate?:
            // unknown }).setImmediate`).
            if let Some(g) = self.a.ext_globals.get(id.name.as_str()).cloned() {
                return Ok((RValue::Load(Place::Global(g.slot)), g.ty, g.repr));
            }
            if matches!(self.node_ty(id.node_id()).inner(), Ty::Fn(_))
                && let Some(member) = crate::api::find("globalThis", id.name.as_str()).filter(|m| m.has_value())
            {
                return self.api_as_value(member, id.span);
            }
            if let Some(module) = crate::infer::global_module(id.name.as_str()) {
                return Ok(self.module_word(Dep::Builtin(module)));
            }
            // A builtin's static side or constructor read as a value.
            if let Some(surface) = crate::api::surface_name(id.name.as_str())
                .or_else(|| crate::ty::builtin_ctor_name(id.name.as_str()))
            {
                return Ok(self.module_word(Dep::Builtin(surface)));
            }
            return err(self.file, 
                id.span,
                format!("`{}` is not supported yet in the MIR builder", id.name),
            );
        };
        if let Some(dep @ (Dep::File(_) | Dep::Builtin(_))) = self.a.namespaces.get(&sym).copied() {
            return Ok(self.module_word(dep));
        }
        // A generic function or generic alias instantiated specifically for
        // this value site takes precedence over loading an erased binding.
        if let Some(key) = self.a.fn_value.get(&(self.scope, id.node_id())).cloned()
            && let Some(sig) = self.a.fns.get(&key).cloned()
        {
            return Ok(self.fn_as_value(&key, &sig));
        }
        if let Some(init) = self.literal_consts.get(&sym).copied()
            && let Some((_, ty, repr)) = self.globals.get(&sym).cloned()
        {
            let (rv, _, _) = self.expr_as(init, &ty, repr)?;
            return Ok((rv, ty, repr));
        }
        if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
            // The worklet scope's `port`, which the library declares once and
            // the checker typed by the conversation's pair. The value is the
            // same pointer either way.
            let ty = self.a.worklet_port_types.get(&id.node_id()).cloned().unwrap_or(ty);
            return Ok((RValue::Load(Place::Global(name)), ty, repr));
        }
        let Some(&l) = self.vars.get(&sym) else {
            // A named function used as a value. A closure's ABI takes an
            // environment pointer and passes every number as a double, which a
            // function with integer parameters does not, so it is reached
            // through a thunk rather than directly.
            if let Some(sig) = self.fn_sig(id.name.as_str()).cloned() {
                let name = self.fn_key(id.name.as_str()).cloned().unwrap_or_default();
                return Ok(self.fn_as_value(&name, &sig));
            }
            // A generic one, whose value is the instantiation at the widest
            // each of its parameters admits. Which body that is, is what
            // checking settled; read here rather than worked out again.
            if let Some(key) = self.a.fn_value.get(&(self.scope, id.node_id())).cloned()
                && let Some(sig) = self.a.fns.get(&key).cloned()
            {
                return Ok(self.fn_as_value(&key, &sig));
            }
            // A property imported by name: `import { builtinModules } from
            // "node:module"` binds no value, so the read is the same one
            // `module.builtinModules` would be. The checker already answers it
            // this way, and this half did not, so such an import compiled only
            // where it was called. A function imported by name and read
            // rather than called is the same read, of a member that is a
            // value: `const paint = styleText`.
            if let Some((module, member)) = self.a.imports.get(&sym).cloned()
                && (crate::api::property(&module, &member).is_some()
                    || crate::api::find(&module, &member)
                        .is_some_and(|m| m.has_value()))
            {
                let m = crate::api::resolved(&module).unwrap_or("");
                return self.module_property(Dep::Builtin(m), &member, id.span, id.node_id());
            }
            // A builtin class or namespace imported by name (`import { Buffer } from "node:buffer"`,
            // `import { Console } from "node:console"`) read as a value (e.g. for
            // `Buffer[Symbol.species]` or `Console[Symbol.hasInstance]`).
            if let Some(name) = self.a.ns_imports.get(&sym).cloned()
                && let Some(surface) = crate::api::surface_name(&name)
                    .or_else(|| crate::ty::builtin_ctor_name(&name))
            {
                let want = self.node_ty(id.node_id());
                let (rv, got, r) = self.module_word(Dep::Builtin(surface));
                return Ok(self.convert(rv, got, r, &want, Repr::F64));
            }
            // A named function expression referring to itself. The checker
            // binds the name so the call type-checks; lowering it is a closure
            // whose environment holds a pointer to itself, which nothing here
            // builds yet. Naming the construct is the contract: the
            // alternative is "`number` is not callable" from a symbol nothing
            // had bound, which points at neither the name nor the reason.
            if self.a.var_ty.contains_key(&sym)
                && matches!(self.a.var_ty.get(&sym), Some(crate::ty::Ty::Fn(_)))
            {
                return err(
                    self.file,
                    id.span,
                    format!(
                        "a named function expression cannot call itself yet: declare \
                         `function {}(...)` and use the name, or assign the function \
                         to a `const` first",
                        id.name
                    ),
                );
            }
            // A binding holding a module, read from a body that has no slot
            // for it: `const proc = globalThis.process` at the top of a file
            // and `proc.cwd?.()` inside a function, where the chain reads the
            // name to test it. The word carries nothing, so the read is the
            // type's, as `module_value` already answers a call through it.
            if let Ty::Module(dep) = self.var_ty(sym) {
                return Ok(self.module_word(dep));
            }
            return err(self.file, 
                id.span,
                format!("`{}` is not supported yet in the MIR builder", id.name),
            );
        };
        let ty = self.body.ty_of(l).clone();
        let repr = self.body.repr_of(l);
        let place =
            if self.body.locals[l as usize].boxed { Place::Cell(l) } else { Place::Local(l) };
        let rv = RValue::Use(Operand::Copy(place));
        // A binding a closure took before its declaration ran is read out of
        // a cell that may still be empty, which is JavaScript's temporal dead
        // zone and its `ReferenceError`. Only a value with an empty form of
        // its own can say so, a pointer that is null: a number in that state
        // reads as its zero.
        let rv = if self.a.late_bound.contains(&sym) && ty.ll() == "ptr" && !ty.is_opt() && ty != Ty::Unknown {
            let held = self.materialise(rv, ty.clone(), repr);
            let message = self.intern(&format!("Cannot access '{}' before initialization", id.name));
            let check = self.rt_call(
                "ts_check_initialized",
                vec![held.clone(), Operand::Const(Const::Str(message))],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(check));
            RValue::Use(held)
        } else {
            rv
        };

        // A control flow narrowing gives this use a tighter type than the
        // declaration has. Reading `number | undefined` as `number` after the
        // undefined case is excluded has to read the box, so the narrowed type
        // is what the read produces.
        //
        // A binding nothing ever writes holds what its initialiser or its
        // argument made it, so what the test that narrowed it proved still
        // holds at this read, and the read takes the value without asking
        // the tag again. Two things keep the test. A binding written
        // anywhere: an assignment inside a callback between the test and the
        // read is what the checker does not see, and the test is what stops
        // that being a wrong load. And a binding a program's own `v is T`
        // guard narrowed, because that guard's answer is a claim and not a
        // test, and a claim that is wrong has to stop the program rather than
        // read a box as whatever it said. Inside a loop over a `Map<any,
        // any>` narrowed from an `unknown` the test was six instructions and
        // a branch per turn, and the reason the table's shape could not be
        // lifted out.
        let node = id.node_id();
        match self.node_ty_opt(node) {
            Some(Ty::Never) if !self.no_narrow => {
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Never, Repr::F64))
            }
            Some(narrowed)
                if narrowed != ty
                    && !self.no_narrow
                    && !matches!(narrowed.inner(), Ty::Unknown | Ty::Any) =>
            {
                let wr = self.node_repr_opt(node).unwrap_or(repr);
                let scoping = self.sem().scoping();
                let settled = scoping.get_reference(id.reference_id()).symbol_id()
                    .is_some_and(|s| !scoping.symbol_is_mutated(s))
                    && !self.a.predicate_narrowed.contains(&sym);
                if settled {
                    return Ok(self.convert_unguarded(rv, ty, repr, &narrowed, wr));
                }
                Ok(self.convert(rv, ty, repr, &narrowed, wr))
            }
            _ => Ok((rv, ty, repr)),
        }
    }

    /// Every operator a `bigint` has, which is a call rather than an
    /// instruction: the value is a heap object of no fixed width, so there is
    /// nothing for an `add` to add.
    ///
    /// The comparisons are one call and a test of its answer, `ts_bigint_cmp`
    /// giving the three-way result every one of them is a question about.
    fn bigint_binary(&mut self, b: &'a BinaryExpression<'a>) -> R<(RValue, Ty, Repr)> {
        use BinaryOperator as B;
        let (lrv, lt, lr) = self.expr(&b.left)?;
        let l = self.materialise(lrv, lt, lr);
        let (rrv, rt, rr) = self.expr(&b.right)?;
        let r = self.materialise(rrv, rt, rr);
        let helper = match b.operator {
            B::Addition
            | B::Subtraction
            | B::Multiplication
            | B::Division
            | B::Remainder
            | B::Exponential
            | B::BitwiseAnd
            | B::BitwiseOR
            | B::BitwiseXOR
            | B::ShiftLeft
            | B::ShiftRight => bigint_helper(b.operator).unwrap_or("ts_bigint_add"),
            B::LessThan
            | B::LessEqualThan
            | B::GreaterThan
            | B::GreaterEqualThan
            | B::Equality
            | B::StrictEquality
            | B::Inequality
            | B::StrictInequality => {
                let c = self.rt_call("ts_bigint_cmp", vec![l, r], Ty::Num, Repr::Int);
                let c = self.into_temp(c, Ty::Num, Repr::Int);
                let op = match b.operator {
                    B::LessThan => BinOp::Lt,
                    B::LessEqualThan => BinOp::Le,
                    B::GreaterThan => BinOp::Gt,
                    B::GreaterEqualThan => BinOp::Ge,
                    B::Equality | B::StrictEquality => BinOp::Eq,
                    _ => BinOp::Ne,
                };
                let zero = Operand::Const(Const::Int(0));
                return Ok((RValue::Binary(op, c, zero), Ty::Bool, Repr::Int));
            }
            other => {
                return err(
                    self.file,
                    b.span,
                    format!("`{}` is not defined for a `bigint`", other.as_str()),
                )
            }
        };
        let rv = self.rt_call(helper, vec![l, r], Ty::BigInt, Repr::F64);
        Ok((rv, Ty::BigInt, Repr::F64))
    }

    /// Compare two concrete numeric operands (`number` or `bigint`) under an
    /// ordering or equality operator without rounding either side.
    fn compare_numeric_operands(
        &mut self,
        l: Operand,
        lt: &Ty,
        lr: Repr,
        r: Operand,
        rt: &Ty,
        rr: Repr,
        op: BinaryOperator,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        use BinaryOperator as B;
        if *lt == Ty::BigInt && *rt == Ty::BigInt {
            let c = self.rt_call("ts_bigint_cmp", vec![l, r], Ty::Num, Repr::Int);
            let c = self.into_temp(c, Ty::Num, Repr::Int);
            let bin = match op {
                B::LessThan => BinOp::Lt,
                B::LessEqualThan => BinOp::Le,
                B::GreaterThan => BinOp::Gt,
                B::GreaterEqualThan => BinOp::Ge,
                B::Equality | B::StrictEquality => BinOp::Eq,
                _ => BinOp::Ne,
            };
            return Ok((RValue::Binary(bin, c, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int));
        }
        if lt.is_num() && rt.is_num() {
            let want_repr = lr.join(rr);
            let (lrv, ltt, lrr) = self.convert(RValue::Use(l), lt.clone(), lr, &Ty::Num, want_repr);
            let l = self.materialise(lrv, ltt, lrr);
            let (rrv, rtt, rrr) = self.convert(RValue::Use(r), rt.clone(), rr, &Ty::Num, want_repr);
            let r = self.materialise(rrv, rtt, rrr);
            let bin = match op {
                B::LessThan => BinOp::Lt,
                B::LessEqualThan => BinOp::Le,
                B::GreaterThan => BinOp::Gt,
                B::GreaterEqualThan => BinOp::Ge,
                B::Equality | B::StrictEquality => BinOp::Eq,
                _ => BinOp::Ne,
            };
            return Ok((RValue::Binary(bin, l, r), Ty::Bool, Repr::Int));
        }
        let left_is_bigint = *lt == Ty::BigInt;
        let (big, num) = if left_is_bigint {
            let (rrv, rtt, rrr) = self.convert(RValue::Use(r), rt.clone(), rr, &Ty::Num, Repr::F64);
            (l, self.materialise(rrv, rtt, rrr))
        } else {
            let (lrv, ltt, lrr) = self.convert(RValue::Use(l), lt.clone(), lr, &Ty::Num, Repr::F64);
            (r, self.materialise(lrv, ltt, lrr))
        };
        let eff_op = if left_is_bigint {
            op
        } else {
            match op {
                B::LessThan => B::GreaterThan,
                B::LessEqualThan => B::GreaterEqualThan,
                B::GreaterThan => B::LessThan,
                B::GreaterEqualThan => B::LessEqualThan,
                other => other,
            }
        };
        match eff_op {
            B::StrictEquality => {
                return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
            }
            B::StrictInequality => {
                return Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int));
            }
            _ => {}
        }
        let c = self.rt_call("ts_bigint_cmp_f64", vec![big, num], Ty::Num, Repr::Int);
        let c = self.into_temp(c, Ty::Num, Repr::Int);
        let rv = match eff_op {
            B::LessThan => RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(-1))),
            B::LessEqualThan => RValue::Binary(BinOp::Le, c, Operand::Const(Const::Int(0))),
            B::GreaterThan => RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(1))),
            B::GreaterEqualThan => {
                let eq0 = self.into_temp(
                    RValue::Binary(BinOp::Eq, c.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let eq1 = self.into_temp(
                    RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(1))),
                    Ty::Bool,
                    Repr::Int,
                );
                RValue::Binary(BinOp::BitOr, eq0, eq1)
            }
            B::Equality => RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(0))),
            B::Inequality => RValue::Binary(BinOp::Ne, c, Operand::Const(Const::Int(0))),
            other => {
                return err(
                    self.file,
                    span,
                    format!("`{}` cannot mix `bigint` and `number`", other.as_str()),
                );
            }
        };
        Ok((rv, Ty::Bool, Repr::Int))
    }

    /// Comparison between a `bigint`, a `number`, or a `number | bigint` union
    /// on either side, preserving left-to-right operand evaluation order.
    fn bigint_num_compare(
        &mut self,
        b: &'a BinaryExpression<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let (lrv, lt, lr) = self.expr(&b.left)?;
        let l = self.materialise(lrv, lt.clone(), lr);
        let (rrv, rt, rr) = self.expr(&b.right)?;
        let r = self.materialise(rrv, rt.clone(), rr);
        let op = b.operator;
        let span = b.span;
        if matches!(lt, Ty::Sum(_)) {
            self.dispatch_members(l, &lt, Ty::Bool, Repr::Int, span, move |this, lv, lmem| {
                if matches!(rt, Ty::Sum(_)) {
                    this.dispatch_members(r.clone(), &rt, Ty::Bool, Repr::Int, span, move |this, rv, rmem| {
                        this.compare_numeric_operands(lv.clone(), &lmem, Repr::F64, rv, &rmem, Repr::F64, op, span)
                    })
                } else {
                    this.compare_numeric_operands(lv, &lmem, Repr::F64, r.clone(), &rt, rr, op, span)
                }
            })
        } else if matches!(rt, Ty::Sum(_)) {
            self.dispatch_members(r, &rt, Ty::Bool, Repr::Int, span, move |this, rv, rmem| {
                this.compare_numeric_operands(l.clone(), &lt, lr, rv, &rmem, Repr::F64, op, span)
            })
        } else {
            self.compare_numeric_operands(l, &lt, lr, r, &rt, rr, op, span)
        }
    }

    /// The same eleven helpers for `x op= y`, which is `x = x op y` and so is
    /// the same call with the target read first.
    pub(in crate::build) fn bigint_assign(
        &mut self,
        op: BinaryOperator,
        l: Operand,
        r: Operand,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(helper) = bigint_helper(op) else {
            return Ok((RValue::Use(l), Ty::BigInt, Repr::F64));
        };
        let rv = self.rt_call(helper, vec![l, r], Ty::BigInt, Repr::F64);
        Ok((rv, Ty::BigInt, Repr::F64))
    }

    fn binary(&mut self, b: &'a BinaryExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_binary(b);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);

        // `"m" in X.prototype`, which the checker answered from the surface:
        // there is no prototype object to walk and `X` is not a value, so
        // neither side can be lowered. `Graph::fold_bool` kills this where it
        // guards something; here is what is left when a program reads it.
        if b.operator == BinaryOperator::In
            && let Ty::BoolLit(v) = ty.inner()
        {
            let proto = matches!(&b.right, Expression::StaticMemberExpression(m)
                if m.property.name.as_str() == "prototype");
            let global = matches!(&b.right, Expression::Identifier(o)
                if matches!(o.name.as_str(), "globalThis" | "global"));
            // Whether a value is walked is its type's to say, and the type
            // said: the value is still evaluated, for whatever that does.
            let walked = crate::infer::well_known_iteration(&b.left).is_some();
            if walked {
                let (rv, t, r) = self.expr(&b.right)?;
                self.materialise(rv, t, r);
            }
            if proto || global || walked {
                let v = *v;
                return Ok((
                    RValue::Use(Operand::Const(Const::Bool(v))),
                    Ty::Bool,
                    Repr::Int,
                ));
            }
        }
        // Dynamic `Symbol.iterator in v` where `v` is `unknown`, `any`, or a
        // sum containing `unknown`/`described`/`dict`: box `v` to `TsVal` and
        // query `ts_val_has_iterator`.
        if b.operator == BinaryOperator::In
            && crate::infer::well_known_iteration(&b.left) == Some(false)
            && matches!(&b.left, Expression::StaticMemberExpression(m)
                if matches!(&m.object, Expression::Identifier(id) if self.sym_of_ref(id).is_none()))
        {
            let (rv, rt, rr) = self.expr(&b.right)?;
            let (boxed_rv, boxed_ty, boxed_r) = self.convert(rv, rt, rr, &Ty::Unknown, Repr::F64);
            let val = self.materialise(boxed_rv, boxed_ty, boxed_r);
            let raw = self.rt_call("ts_val_has_iterator", vec![val], Ty::Num, Repr::Int);
            let raw = self.into_temp(raw, Ty::Num, Repr::Int);
            return Ok((
                RValue::Binary(BinOp::Ne, raw, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            ));
        }

        // Decided by the operands rather than by the result, a comparison of
        // two `bigint`s or a `bigint` / `number` / `number | bigint` union
        // answering a `boolean`.
        let lt_bin = self.node_ty_opt(b.left.node_id());
        let rt_bin = self.node_ty_opt(b.right.node_id());
        if lt_bin.as_ref().is_some_and(|t| *t == Ty::Never) || rt_bin.as_ref().is_some_and(|t| *t == Ty::Never) {
            return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr));
        }
        let is_big_sum = |t: &Ty| -> bool {
            matches!(t, Ty::Sum(i) if {
                let ms = &self.a.sums[*i as usize].members;
                !ms.is_empty() && ms.contains(&Ty::BigInt) && ms.iter().all(|m| m.is_num() || *m == Ty::BigInt)
            })
        };
        let l_big = lt_bin.as_ref().is_some_and(|t| !t.is_opt() && *t.inner() == Ty::BigInt);
        let r_big = rt_bin.as_ref().is_some_and(|t| !t.is_opt() && *t.inner() == Ty::BigInt);
        let l_num = lt_bin.as_ref().is_some_and(|t| !t.is_opt() && t.is_num());
        let r_num = rt_bin.as_ref().is_some_and(|t| !t.is_opt() && t.is_num());
        let l_big_sum = lt_bin.as_ref().is_some_and(|t| !t.is_opt() && is_big_sum(t));
        let r_big_sum = rt_bin.as_ref().is_some_and(|t| !t.is_opt() && is_big_sum(t));
        if l_big && r_big {
            return self.bigint_binary(b);
        }
        if (((l_big || l_big_sum) && (r_num || r_big || r_big_sum))
            || ((l_num || l_big || l_big_sum) && (r_big || r_big_sum)))
            && matches!(
                b.operator,
                BinaryOperator::LessThan
                    | BinaryOperator::LessEqualThan
                    | BinaryOperator::GreaterThan
                    | BinaryOperator::GreaterEqualThan
                    | BinaryOperator::Equality
                    | BinaryOperator::Inequality
                    | BinaryOperator::StrictEquality
                    | BinaryOperator::StrictInequality
            )
        {
            return self.bigint_num_compare(b);
        }

        // `+` on strings concatenates and allocates; it is not the same
        // operation as numeric addition and the release pass has to see that.
        // Either side may be a number or a boolean, which has to become a
        // string before the concatenation, by what it is rather than by what
        // the result type says. A chain of them is one concatenation rather
        // than one per operator, which is what `concat_parts` gathers.
        if b.operator == BinaryOperator::Addition && ty == Ty::Unknown {
            let (rv, lt, lr) = self.expr(&b.left)?;
            let left = self.materialise(rv, lt.clone(), lr);
            let later = !self.pure_expr(&b.right);
            let left = self.snapshot(left, &lt, lr, later);
            let (rv, rt, rr) = self.expr(&b.right)?;
            let right = self.materialise(rv, rt.clone(), rr);
            let sum = self.dynamic_add((left, lt, lr), (right, rt, rr), b.span)?;
            return Ok((RValue::Use(sum), Ty::Unknown, Repr::F64));
        }
        if b.operator == BinaryOperator::Addition && ty == Ty::Str {
            let mut leaves = Vec::new();
            self.concat_leaves(&b.left, &mut leaves);
            self.concat_leaves(&b.right, &mut leaves);
            let parts = self.concat_operands(&leaves)?;
            return Ok(self.join_parts(parts));
        }

        // A test against `null` or `undefined` where the other side is held in
        // a register rather than as a pointer is decided here: the checker
        // allows the test because the path was declared nullable, and a store
        // or an earlier test is what proved it is not. Comparing the two
        // anyway asked the emitter for a `double` against a pointer.
        if matches!(
            b.operator,
            BinaryOperator::StrictEquality
                | BinaryOperator::StrictInequality
                | BinaryOperator::Equality
                | BinaryOperator::Inequality
        ) {
            let nullish = |e: &Expression<'a>| {
                matches!(e, Expression::NullLiteral(_))
                    || matches!(e, Expression::Identifier(i) if i.name == "undefined")
            };
            let other = match (nullish(&b.left), nullish(&b.right)) {
                (true, false) => Some(&b.right),
                (false, true) => Some(&b.left),
                _ => None,
            };
            if let Some(e) = other {
                let t = self.node_ty(e.node_id());
                if !t.is_opt() && !t.is_ptr() && !matches!(t, Ty::Null | Ty::Undef | Ty::Void) {
                    // The operand is still evaluated: `f() === null` calls `f`.
                    let (rv, et, er) = self.expr(e)?;
                    let _ = self.materialise(rv, et, er);
                    let eq = matches!(
                        b.operator,
                        BinaryOperator::StrictEquality | BinaryOperator::Equality
                    );
                    return Ok((
                        RValue::Use(Operand::Const(Const::Bool(!eq))),
                        Ty::Bool,
                        Repr::Int,
                    ));
                }
            }
        }

        // `typeof x === "string"` over a tagged value is a test on the tag,
        // not a string built and then compared.
        //
        // Lowering the two halves separately builds one of six literals and
        // calls `ts_str_eq` on it, which is a switch, an allocation-free but
        // pointer-chasing compare, and six blocks of MIR for every test a
        // program writes. The question being asked is which shape the cell
        // holds, and the tag is that answer already.
        if matches!(
            b.operator,
            BinaryOperator::StrictEquality
                | BinaryOperator::StrictInequality
                | BinaryOperator::Equality
                | BinaryOperator::Inequality
        ) {
            let eq = matches!(
                b.operator,
                BinaryOperator::StrictEquality | BinaryOperator::Equality
            );
            let pair = typeof_literal(&b.left, &b.right)
                .or_else(|| typeof_literal(&b.right, &b.left));
            if let Some((arg, word)) = pair {
                let at = self.node_ty_opt(arg.node_id());
                // A string's tag cannot say whether `new String` made it, so
                // where the program makes them `"string"` and `"object"` checks
                // build and compare the word; all other `typeof` tags are unaffected.
                if let Some(at) = at
                    && matches!(at.inner(), Ty::Sum(_) | Ty::Unknown)
                    && !(self.a.string_objects
                        && matches!(word.as_str(), "string" | "object")
                        && self.a.tagged_members(at.inner()).is_some_and(|ms| ms.contains(&Ty::Str)))
                {
                    return self.typeof_tag_test(arg, &at, &word, eq);
                }
            }
        }

        // `x instanceof C`. The hierarchy answers most of these outright: a
        // value already typed as a `C` is one, and a value of an unrelated
        // class can never become one.
        if b.operator == BinaryOperator::Instanceof {
            if self.a.dynamic_instanceof.contains(&(self.scope, b.node_id())) {
                let raw = matches!(&b.left, Expression::Identifier(_));
                let (lrv, lt, lr) = if raw {
                    let prev = std::mem::replace(&mut self.no_narrow, true);
                    let read = self.expr(&b.left);
                    self.no_narrow = prev;
                    read?
                } else {
                    self.expr(&b.left)?
                };
                let v = self.materialise(lrv, lt.clone(), lr);
                let (rrv, rt, rr) = self.expr(&b.right)?;
                let rhs = self.materialise(rrv, rt.clone(), rr);
                if let Ty::Module(Dep::Builtin(name)) = rt.inner()
                    && let Some(named) = crate::ty::builtin_ctor_instance(name)
                {
                    if rt.is_opt() {
                        let missing = self.is_nullish(rhs, &rt);
                        let (bad, ok) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: missing, then: bad, else_: ok });
                        self.start(bad);
                        let msg = self.intern("Right-hand side of 'instanceof' is not an object");
                        let throw = self.rt_call("ts_not_a_function", vec![Operand::Const(Const::Str(msg))], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(throw));
                        self.terminate(Term::Unreachable);
                        self.start(ok);
                    }
                    if matches!(named, Ty::Array(_)) {
                        return self.is_array_value(v, &lt);
                    }
                    return self.instance_value_test(v, &lt, &named);
                }
                let rhs_fn = if matches!(rt.inner(), Ty::Fn(_)) {
                    if rt.is_opt() {
                        let missing = self.is_nullish(rhs.clone(), &rt);
                        let (bad, ok) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: missing, then: bad, else_: ok });
                        self.start(bad);
                        let msg = self.intern("Right-hand side of 'instanceof' is not an object");
                        let throw = self.rt_call("ts_not_a_function", vec![Operand::Const(Const::Str(msg))], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(throw));
                        self.terminate(Term::Unreachable);
                        self.start(ok);
                    }
                    if let Ty::Fn(sig) = rt.inner()
                        && sig.construct
                        && crate::infer::class_constructed(sig).is_none()
                        && !matches!(sig.ret.inner(), Ty::Any | Ty::Unknown | Ty::Error)
                    {
                        let ret = sig.ret.inner().clone();
                        if matches!(ret, Ty::Array(_)) {
                            return self.is_array_value(v, &lt);
                        }
                        return self.instance_value_test(v, &lt, &ret);
                    }
                    rhs
                } else {
                    let (urv, ut, ur) = self.convert(RValue::Use(rhs), rt.clone(), rr, &Ty::Unknown, Repr::F64);
                    let u = self.materialise(urv, ut, ur);
                    let tag = self.desc_tag(&Ty::Unknown);
                    let is_fn = self.into_temp(
                        RValue::DescIs { value: u.clone(), ask: crate::mir::DescAsk::Word("function"), tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (ok, bad) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_fn, then: ok, else_: bad });
                    self.start(bad);
                    let msg = self.intern("Right-hand side of 'instanceof' is not callable");
                    let throw = self.rt_call("ts_not_a_function", vec![Operand::Const(Const::Str(msg))], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(throw));
                    self.terminate(Term::Unreachable);
                    self.start(ok);
                    let any_c = Ty::Fn(Arc::new(crate::ty::FnTy::any_ctor()));
                    let raw_fn = RValue::SumGet { value: u, ty: any_c.clone(), slot: crate::ty::SumSlot::Desc };
                    self.into_temp(raw_fn, any_c, Repr::F64)
                };
                let candidates: Vec<String> = if let Ty::Fn(sig) = rt.inner()
                    && let Some(root) = crate::infer::class_constructed(sig)
                {
                    self.a.class_order.iter()
                        .filter(|c| {
                            self.a.classes.contains_key(*c)
                                && !self.a.unbuilt_classes.contains(*c)
                                && (**c == root
                                    || (crate::infer::Infer::derives_from(self.a, c, &root)
                                        && self.a.class_values.contains(*c)))
                        })
                        .cloned()
                        .collect()
                } else {
                    let mut all: Vec<String> = self.a.class_order.iter()
                        .filter(|c| {
                            self.a.classes.contains_key(*c)
                                && !self.a.unbuilt_classes.contains(*c)
                                && self.a.class_values.contains(*c)
                        })
                        .cloned()
                        .collect();
                    for t in &self.a.described {
                        if let Ty::Fn(f) = t
                            && let Some(c) = crate::infer::class_constructed(f)
                            && self.a.classes.contains_key(&c)
                            && !self.a.unbuilt_classes.contains(&c)
                            && !all.contains(&c)
                        {
                            all.push(c);
                        }
                    }
                    all
                };
                let out = self.temp(Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                let join = self.fresh();
                for cls in candidates {
                    let entry = self.constructor_entry_of(&cls);
                    let is = self.rt_call(
                        "ts_class_is",
                        vec![rhs_fn.clone(), Operand::Const(Const::FnRef(entry))],
                        Ty::Bool,
                        Repr::Int,
                    );
                    let is = self.into_temp(is, Ty::Bool, Repr::Int);
                    let (hit, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is, then: hit, else_: next });
                    self.start(hit);
                    let (rv, _, _) = self.class_instance_test(v.clone(), lt.clone(), lr, cls)?;
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                    self.start(next);
                }
                self.terminate(Term::Goto(join));
                self.start(join);
                return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int));
            }
            let rhs_global = match b.right.without_parentheses() {
                Expression::Identifier(id) if self.sym_of_ref(id).is_none() => Some(id.name.as_str()),
                Expression::StaticMemberExpression(m)
                    if crate::loader::global_object(&m.object)
                        .is_some_and(|(root, _)| self.sym_of_ref(root).is_none()) =>
                {
                    Some(m.property.name.as_str())
                }
                _ => None,
            };
            if rhs_global == Some("Array") {
                let (rv, at, ar) = self.expr(&b.left)?;
                let o = self.materialise(rv, at.clone(), ar);
                return self.is_array_value(o, &at);
            }
            if rhs_global == Some("String") {
                return self.string_instance_test(&b.left);
            }
            if matches!(rhs_global, Some("Number" | "Boolean")) {
                let (lrv, lt, lr) = self.expr(&b.left)?;
                let _ = self.materialise(lrv, lt, lr);
                return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
            }
            if let Some(named) = self.builtin_value(&b.right).or_else(|| {
                let Expression::StaticMemberExpression(m) = b.right.without_parentheses() else {
                    return None;
                };
                let Some(Dep::Builtin(module)) = self.module_of(&m.object) else {
                    return None;
                };
                crate::api::module_class(module, m.property.name.as_str())
                    .then(|| crate::ty::builtin_named(m.property.name.as_str()))
                    .flatten()
            }) {
                return self.instance_tag_test(&b.left, &named);
            }
            // A generic class is one class per set of type arguments here and
            // one in JavaScript, so its test is asked of every instance.
            let targets = match self.a.instanceof_generic.get(&(self.scope, b.node_id())) {
                Some(&(file, node)) => {
                    let mut all: Vec<String> = self.a.class_declarations.iter()
                        .filter(|(_, (f, n, _))| *f == file && *n == node)
                        .map(|(k, _)| k.clone())
                        .collect();
                    all.sort();
                    all
                }
                None => match self.class_value(&b.right) {
                    Some(target) => vec![target],
                    None => return err(self.file, b.span, "`instanceof` needs a class name on the right"),
                },
            };
            // Read at the declared type: the branch this test decides is
            // where the narrowing applies, and reading the narrowed name here
            // would have already re-tagged the value into the class it is
            // about to prove.
            let raw = matches!(&b.left, Expression::Identifier(_));
            let (lrv, lt, lr) = if raw {
                let prev = std::mem::replace(&mut self.no_narrow, true);
                let read = self.expr(&b.left);
                self.no_narrow = prev;
                read?
            } else {
                self.expr(&b.left)?
            };
            let v = self.materialise(lrv, lt.clone(), lr);
            if let [target] = targets.as_slice() {
                return self.class_instance_test(v, lt, lr, target.clone());
            }
            // Any one of them: each test runs only where the ones before it
            // answered false, and none at all is an instance of nothing.
            let out = self.temp(Ty::Bool, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
            let join = self.fresh();
            for target in targets {
                let (rv, ty, repr) = self.class_instance_test(v.clone(), lt.clone(), lr, target)?;
                let hit = self.into_temp(rv, ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(hit.clone())));
                let next = self.fresh();
                self.terminate(Term::If { cond: hit, then: join, else_: next });
                self.start(next);
            }
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int));
        }

        if b.operator == BinaryOperator::In {
            let (krv, kt, kr) = self.expr(&b.left)?;
            let key = self.materialise(krv, kt.clone(), kr);
            let impure = self.rest_impure(std::iter::once(Some(&b.right)));
            let key = self.snapshot(key, &kt, kr, impure);
            let (orv, ot, or_) = self.expr(&b.right)?;
            let subject = self.materialise(orv, ot.clone(), or_);
            // A name written out is answered from the type where the type
            // knows, which a layout's does; a value that may be an array, a
            // string or a box is asked as it is, whatever the name.
            let named = matches!(b.left.without_parentheses(), Expression::StringLiteral(_));
            let asked = !named || matches!(ot.inner(), Ty::Sum(_) | Ty::Unknown);
            if matches!(ot.inner(), Ty::Dict(_)) {
                self.require_property_receiver(subject.clone());
                let dk = self.dict_key_from_val(key, kt, kr, b.left.span())?;
                return self.dispatch_dict_key(
                    dk,
                    Ty::Bool,
                    Repr::Int,
                    b.left.span(),
                    |this, s| {
                        let rv = this.object_has_property(subject.clone(), &ot, s, true)?;
                        Ok((rv, Ty::Bool, Repr::Int))
                    },
                    |this, sym| {
                        let out = this.temp(Ty::Bool, Repr::Int);
                        let own = this.rt_call("ts_dict_has_sym", vec![subject.clone(), sym.clone()], Ty::Bool, Repr::Int);
                        let own = this.into_temp(own, Ty::Bool, Repr::Int);
                        let (hit_own, check_proto, done) = (this.fresh(), this.fresh(), this.fresh());
                        this.terminate(Term::If { cond: own, then: hit_own, else_: check_proto });
                        this.start(hit_own);
                        this.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                        this.terminate(Term::Goto(done));
                        this.start(check_proto);
                        this.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                        let pkey = this.rt_call("ts_symbol_prop_key", vec![sym], Ty::Str.opt(), Repr::F64);
                        let pkey = this.into_temp(pkey, Ty::Str.opt(), Repr::F64);
                        let has_pkey = this.into_temp(
                            RValue::Binary(BinOp::Ne, pkey.clone(), Operand::Const(Const::Undef)),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let look_pkey = this.fresh();
                        this.terminate(Term::If { cond: has_pkey, then: look_pkey, else_: done });
                        this.start(look_pkey);
                        let (s_rv, _, _) = this.convert(RValue::Use(pkey), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
                        let s_op = this.materialise(s_rv, Ty::Str, Repr::F64);
                        let has_prop = this.object_has_property(subject.clone(), &ot, s_op, true)?;
                        this.emit(StmtKind::Assign(Place::Local(out), has_prop));
                        this.terminate(Term::Goto(done));
                        this.start(done);
                        Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int))
                    },
                );
            }
            if self.a.has_property_adapter(&ot) || (asked && self.a.answers_presence(&ot)) {
                self.require_property_receiver(subject.clone());
                let has_sym = matches!(kt.inner(), Ty::Symbol | Ty::UniqueSym(_) | Ty::Unknown | Ty::Any)
                    || (matches!(kt.inner(), Ty::Sum(_))
                        && self.a.tagged_members(kt.inner()).is_some_and(|ms| {
                            ms.iter().any(|m| matches!(m.inner(), Ty::Symbol | Ty::UniqueSym(_) | Ty::Described))
                        }));
                if has_sym {
                    let dk = self.dict_key_from_val(key, kt, kr, b.left.span())?;
                    return self.dispatch_dict_key(
                        dk,
                        Ty::Bool,
                        Repr::Int,
                        b.left.span(),
                        |this, s| {
                            let rv = this.object_has_property(subject.clone(), &ot, s, true)?;
                            Ok((rv, Ty::Bool, Repr::Int))
                        },
                        |this, sym| {
                            let out = this.temp(Ty::Bool, Repr::Int);
                            this.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                            let done = this.fresh();
                            // Well-known `Symbol.iterator` on any runtime iterable
                            // (`Array`, `Set`, `Map`, `TypedArray`, `Generator`,
                            // `Record` with own/proto `@@iterator`, etc.).
                            let iter_sym = this.rt_call(
                                "ts_symbol_well_known",
                                vec![Operand::Const(Const::Int(3))],
                                Ty::Symbol,
                                Repr::F64,
                            );
                            let iter_sym = this.into_temp(iter_sym, Ty::Symbol, Repr::F64);
                            let is_iter_sym = this.into_temp(
                                RValue::Binary(BinOp::Eq, sym.clone(), iter_sym),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let (check_iter, check_other) = (this.fresh(), this.fresh());
                            this.terminate(Term::If { cond: is_iter_sym, then: check_iter, else_: check_other });
                            this.start(check_iter);
                            let (subj_unk_rv, _, _) = this.convert(
                                RValue::Use(subject.clone()),
                                ot.clone(),
                                Repr::F64,
                                &Ty::Unknown,
                                Repr::F64,
                            );
                            let subj_unk = this.materialise(subj_unk_rv, Ty::Unknown, Repr::F64);
                            let has_it = this.rt_call("ts_val_has_iterator", vec![subj_unk], Ty::Bool, Repr::Int);
                            let has_it = this.into_temp(has_it, Ty::Bool, Repr::Int);
                            let hit_iter = this.fresh();
                            this.terminate(Term::If { cond: has_it, then: hit_iter, else_: check_other });
                            this.start(hit_iter);
                            this.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                            this.terminate(Term::Goto(done));
                            this.start(check_other);
                            // Check own symbol table on `TsMap` (anonymous or registry symbols),
                            // then fall back to the compiler's stringified symbol key (`@@iterator`,
                            // `@@sym:<key>`) on classes, shapes, views, and prototypes.
                            if matches!(ot.inner(), Ty::Sum(_) | Ty::Unknown) {
                                let (dict_rv, _, _) = this.dispatch_members(subject.clone(), ot.inner(), Ty::Bool, Repr::Int, b.span, |b2, val, member| {
                                    if matches!(member.inner(), Ty::Dict(_)) {
                                        let rv = b2.rt_call("ts_dict_has_sym", vec![val, sym.clone()], Ty::Bool, Repr::Int);
                                        Ok((rv, Ty::Bool, Repr::Int))
                                    } else {
                                        Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int))
                                    }
                                })?;
                                let dict_hit = this.into_temp(dict_rv, Ty::Bool, Repr::Int);
                                let (hit_dict, check_key) = (this.fresh(), this.fresh());
                                this.terminate(Term::If { cond: dict_hit, then: hit_dict, else_: check_key });
                                this.start(hit_dict);
                                this.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                                this.terminate(Term::Goto(done));
                                this.start(check_key);
                            }
                            let pkey = this.rt_call("ts_symbol_prop_key", vec![sym], Ty::Str.opt(), Repr::F64);
                            let pkey = this.into_temp(pkey, Ty::Str.opt(), Repr::F64);
                            let has_pkey = this.into_temp(
                                RValue::Binary(BinOp::Ne, pkey.clone(), Operand::Const(Const::Undef)),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let look_pkey = this.fresh();
                            this.terminate(Term::If { cond: has_pkey, then: look_pkey, else_: done });
                            this.start(look_pkey);
                            let (s_rv, _, _) = this.convert(RValue::Use(pkey), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
                            let s_op = this.materialise(s_rv, Ty::Str, Repr::F64);
                            let has_prop = this.object_has_property(subject.clone(), &ot, s_op, true)?;
                            this.emit(StmtKind::Assign(Place::Local(out), has_prop));
                            this.terminate(Term::Goto(done));
                            this.start(done);
                            Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int))
                        },
                    );
                }
                let key = self.to_string_op(key, &kt, kr, b.left.span())?;
                let rv = self.object_has_property(subject, &ot, key, true)?;
                return Ok((rv, Ty::Bool, Repr::Int));
            }
            let name = match &b.left {
                Expression::StringLiteral(s) => s.value.as_str().to_string(),
                _ => return err(self.file, b.span, "`in` over an object needs a literal property name"),
            };
            let present = match ot.inner() {
                Ty::Shape(i) => self
                    .a
                    .shapes
                    .get(*i as usize)
                    .is_some_and(|sh| sh.field(&name).is_some()),
                Ty::Class(c) => {
                    let c = c.clone();
                    let v = self.class_in(subject, &c, &name, b.span)?;
                    return Ok((RValue::Use(v), Ty::Bool, Repr::Int));
                }
                // A union does not fold: which layout it holds is in its
                // header, so this is a comparison against the members that
                // have the property and not a constant.
                Ty::Union(u) => {
                    let hits: Vec<u32> = self
                        .a
                        .union_arms(*u)
                        .iter()
                        .filter(|(_, layout, _)| {
                            self.a.member_fields(layout).iter().any(|f| f.name == name)
                                || matches!(
                                    layout,
                                    FieldOwner::Class(c)
                                        if self.class_proto_member(c, &name)
                                            || self.a.error_stack(c, &name)
                                )
                        })
                        .filter_map(|(_, layout, _)| self.a.layout_id(layout))
                        .collect();
                    if hits.is_empty() {
                        return Ok((
                            RValue::Use(Operand::Const(Const::Bool(false))),
                            Ty::Bool,
                            Repr::Int,
                        ));
                    }
                    let idx =
                        self.into_temp(RValue::UnionIndex(subject), Ty::Num, Repr::Int);
                    let mut acc: Option<Operand> = None;
                    for sh in hits {
                        let one = self.into_temp(
                            RValue::Binary(
                                BinOp::Eq,
                                idx.clone(),
                                Operand::Const(Const::Int(i64::from(sh))),
                            ),
                            Ty::Bool,
                            Repr::Int,
                        );
                        acc = Some(match acc {
                            None => one,
                            Some(prev) => self.into_temp(
                                RValue::Binary(BinOp::BitOr, prev, one),
                                Ty::Bool,
                                Repr::Int,
                            ),
                        });
                    }
                    return Ok((
                        RValue::Use(acc.expect("one member")),
                        Ty::Bool,
                        Repr::Int,
                    ));
                }
                // A sum carries the same question in its tag rather than in a
                // header word, so the test is over the tags of the members
                // that may have the property. A layout answers from its type,
                // a record from its keys and a described box from the type it
                // holds, each only where the tag says it is the one in there.
                Ty::Sum(_) => {
                    let of = ot.inner().clone();
                    let Some(slots) = self.a.tagged_slots(&of) else {
                        return err(self.file, b.span, format!("`in` is not defined for `{ot}`"));
                    };
                    let key = Operand::Const(Const::Str(self.intern(&name)));
                    let tag = self.into_temp(RValue::SumTag(subject.clone()), Ty::Num, Repr::Int);
                    let out = self.temp(Ty::Bool, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                    let join = self.fresh();
                    for (member, _, t) in slots {
                        let asks = match &member {
                            Ty::Dict(_) => true,
                            Ty::Described => true,
                            Ty::Class(_) => true,
                            m => self.a.member_has_field(m, &name),
                        };
                        if !asks {
                            continue;
                        }
                        let cond = self.into_temp(
                            RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(t)))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (here, next) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond, then: here, else_: next });
                        self.start(here);
                        match &member {
                            // Its keys and not its values, so a record that
                            // reached the `unknown` from a typed value answers
                            // as well as one of `unknown`s.
                            Ty::Dict(_) => {
                                let rv = self.sum_get(&of, &member, subject.clone());
                                let record = self.into_temp(rv, member.clone(), Repr::F64);
                                let rv = self.object_has_property(record, &member, key.clone(), true)?;
                                self.emit(StmtKind::Assign(Place::Local(out), rv));
                            }
                            Ty::Described => self.described_has_field(&subject, &of, &name, out, b.span)?,
                            Ty::Class(c) => {
                                let rv = self.sum_get(&of, &member, subject.clone());
                                let held = self.into_temp(rv, member.clone(), Repr::F64);
                                let v = self.class_in(held, c, &name, b.span)?;
                                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                            }
                            _ => self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true))))),
                        }
                        self.terminate(Term::Goto(join));
                        self.start(next);
                    }
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int));
                }
                _ => return err(self.file, b.span, format!("`in` is not defined for `{ot}`")),
            };
            return Ok((
                RValue::Use(Operand::Const(Const::Bool(present))),
                Ty::Bool,
                Repr::Int,
            ));
        }

        // `x == null` is a nullish test, not an identity test: it is true for
        // undefined as well. `===` stays strict and keeps the two apart.
        let loose = matches!(
            b.operator,
            BinaryOperator::Equality | BinaryOperator::Inequality
        );
        if loose {
            let against_nullish = |e: &Expression<'_>| {
                matches!(e, Expression::NullLiteral(_))
                    || matches!(e, Expression::Identifier(id) if id.name == "undefined")
            };
            let other = if against_nullish(&b.right) {
                Some(&b.left)
            } else if against_nullish(&b.left) {
                Some(&b.right)
            } else {
                None
            };
            if let Some(e) = other {
                let (rv, t, r) = self.expr_for_truthy(e)?;
                let o = self.materialise(rv, t.clone(), r);
                let test = self.is_nullish(o, &t);
                return Ok(match b.operator {
                    BinaryOperator::Equality => (RValue::Use(test), Ty::Bool, Repr::Int),
                    _ => (RValue::Unary(UnOp::Not, test), Ty::Bool, Repr::Int),
                });
            }
        }

        // Two numbers either of which may be absent. The absence is a NaN a
        // float comparison calls unequal to itself, so two `undefined`s
        // compared as numbers were unequal: whether both are absent the same
        // way is asked first, and the numbers only where neither is.
        if matches!(
            b.operator,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality | BinaryOperator::Equality | BinaryOperator::Inequality
        ) {
            let (lt, rt) = (self.node_ty(node_id_of(&b.left)), self.node_ty(node_id_of(&b.right)));
            if lt.is_opt() && rt.is_opt() && lt.inner().is_num() && rt.inner().is_num() {
                let (lrv, lty, lr) = self.expr(&b.left)?;
                let (lrv, lty, lr) = self.convert(lrv, lty, lr, &lt, Repr::F64);
                let l = self.materialise(lrv, lty, lr);
                let (rrv, rty, rr) = self.expr(&b.right)?;
                let (rrv, rty, rr) = self.convert(rrv, rty, rr, &rt, Repr::F64);
                let r = self.materialise(rrv, rty, rr);
                let numbers = self.into_temp(RValue::Binary(BinOp::Eq, l.clone(), r.clone()), Ty::Bool, Repr::Int);
                let strict = matches!(b.operator, BinaryOperator::StrictEquality | BinaryOperator::StrictInequality);
                let absent = if strict {
                    let (lu, ru) = (self.is_undefined(l.clone(), &lt), self.is_undefined(r.clone(), &rt));
                    let undefs = self.into_temp(RValue::Binary(BinOp::BitAnd, lu, ru), Ty::Bool, Repr::Int);
                    let (ln, rn) = (self.is_absent(l, &lt, crate::ty::Nullish::NULL), self.is_absent(r, &rt, crate::ty::Nullish::NULL));
                    let nulls = self.into_temp(RValue::Binary(BinOp::BitAnd, ln, rn), Ty::Bool, Repr::Int);
                    self.into_temp(RValue::Binary(BinOp::BitOr, undefs, nulls), Ty::Bool, Repr::Int)
                } else {
                    let (ln, rn) = (self.is_nullish(l, &lt), self.is_nullish(r, &rt));
                    self.into_temp(RValue::Binary(BinOp::BitAnd, ln, rn), Ty::Bool, Repr::Int)
                };
                let same = self.into_temp(RValue::Binary(BinOp::BitOr, numbers, absent), Ty::Bool, Repr::Int);
                let eq = matches!(b.operator, BinaryOperator::StrictEquality | BinaryOperator::Equality);
                return Ok(if eq { (RValue::Use(same), Ty::Bool, Repr::Int) } else { (RValue::Unary(UnOp::Not, same), Ty::Bool, Repr::Int) });
            }
        }

        let op = match b.operator {
            BinaryOperator::Addition => BinOp::Add,
            BinaryOperator::Subtraction => BinOp::Sub,
            BinaryOperator::Multiplication => BinOp::Mul,
            BinaryOperator::Division => BinOp::Div,
            BinaryOperator::Remainder => BinOp::Rem,
            BinaryOperator::Exponential => {
                let (lrv, lt, lr) = self.expr(&b.left)?;
                let l = self.materialise(lrv, lt.clone(), lr);
                let l = if !lt.is_num() || lr != Repr::F64 {
                    let (rv, t, r) = self.to_number_op(l, &lt, lr, Repr::F64, b.left.span())?;
                    self.materialise(rv, t, r)
                } else {
                    l
                };
                let (rrv, rt, rr) = self.expr(&b.right)?;
                let r = self.materialise(rrv, rt.clone(), rr);
                let r = if !rt.is_num() || rr != Repr::F64 {
                    let (rv, t, r) = self.to_number_op(r, &rt, rr, Repr::F64, b.right.span())?;
                    self.materialise(rv, t, r)
                } else {
                    r
                };
                return Ok((
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.pow.f64".into(), "double"),
                        args: vec![l, r],
                    },
                    ty,
                    Repr::F64,
                ));
            }
            BinaryOperator::LessThan => BinOp::Lt,
            BinaryOperator::LessEqualThan => BinOp::Le,
            BinaryOperator::GreaterThan => BinOp::Gt,
            BinaryOperator::GreaterEqualThan => BinOp::Ge,
            BinaryOperator::StrictEquality | BinaryOperator::Equality => BinOp::Eq,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => BinOp::Ne,
            BinaryOperator::BitwiseAnd => BinOp::BitAnd,
            BinaryOperator::BitwiseOR => BinOp::BitOr,
            BinaryOperator::BitwiseXOR => BinOp::BitXor,
            BinaryOperator::ShiftLeft => BinOp::Shl,
            BinaryOperator::ShiftRight => BinOp::Shr,
            BinaryOperator::ShiftRightZeroFill => BinOp::UShr,
            other => {
                return err(self.file, b.span, format!("`{}` is not supported yet in the MIR builder", other.as_str()));
            }
        };

        // Comparisons take their operand representation from the operands, not
        // from the boolean they produce.
        let want_repr = if matches!(
            op,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
        ) {
            self.node_repr(node_id_of(&b.left)).join(self.node_repr(node_id_of(&b.right)))
        } else {
            repr
        };

        let eq_cmp = matches!(op, BinOp::Eq | BinOp::Ne);
        let (lrv, lt, lr) = if eq_cmp {
            self.expr_for_truthy(&b.left)?
        } else {
            self.expr(&b.left)?
        };
        let l = self.materialise(lrv, lt.clone(), lr);
        let (rrv, rt, rr) = if eq_cmp {
            self.expr_for_truthy(&b.right)?
        } else {
            self.expr(&b.right)?
        };
        let r = self.materialise(rrv, rt.clone(), rr);

        // Booleans order as `false < true` (0 < 1). Lower directly with
        // boolean algebra so we never emit signed `i1` comparisons.
        if lt.is_bool()
            && rt.is_bool()
            && !lt.is_opt()
            && !rt.is_opt()
            && matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
        {
            let (lrv, ltt, lrr) = self.convert(RValue::Use(l), lt, lr, &Ty::Bool, Repr::Int);
            let l = self.materialise(lrv, ltt, lrr);
            let (rrv, rtt, rrr) = self.convert(RValue::Use(r), rt, rr, &Ty::Bool, Repr::Int);
            let r = self.materialise(rrv, rtt, rrr);
            let rv = match op {
                BinOp::Lt => {
                    let nl = self.into_temp(RValue::Unary(UnOp::Not, l), Ty::Bool, Repr::Int);
                    RValue::Binary(BinOp::BitAnd, nl, r)
                }
                BinOp::Le => {
                    let nl = self.into_temp(RValue::Unary(UnOp::Not, l), Ty::Bool, Repr::Int);
                    RValue::Binary(BinOp::BitOr, nl, r)
                }
                BinOp::Gt => {
                    let nr = self.into_temp(RValue::Unary(UnOp::Not, r), Ty::Bool, Repr::Int);
                    RValue::Binary(BinOp::BitAnd, l, nr)
                }
                BinOp::Ge => {
                    let nr = self.into_temp(RValue::Unary(UnOp::Not, r), Ty::Bool, Repr::Int);
                    RValue::Binary(BinOp::BitOr, l, nr)
                }
                _ => unreachable!(),
            };
            return Ok((rv, Ty::Bool, Repr::Int));
        }

        // `Date` relational comparisons order by `valueOf()` / `getTime()`
        // (`f64` milliseconds, preserving IEEE 754 `NaN` semantics for Invalid Date).
        if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
            && !lt.is_opt()
            && !rt.is_opt()
            && ((lt == Ty::Date && rt == Ty::Date)
                || (lt == Ty::Date && rt.is_num())
                || (lt.is_num() && rt == Ty::Date))
        {
            let lf = if lt == Ty::Date {
                let t = self.rt_call("ts_date_time", vec![l], Ty::Num, Repr::F64);
                self.into_temp(t, Ty::Num, Repr::F64)
            } else {
                self.coerce(l, lt, lr, Repr::F64)
            };
            let rf = if rt == Ty::Date {
                let t = self.rt_call("ts_date_time", vec![r], Ty::Num, Repr::F64);
                self.into_temp(t, Ty::Num, Repr::F64)
            } else {
                self.coerce(r, rt, rr, Repr::F64)
            };
            return Ok((RValue::Binary(op, lf, rf), Ty::Bool, Repr::Int));
        }

        // Strings order by content. Comparing the pointers would order them by
        // where they happen to sit in memory.
        if lt.inner().is_str() && rt.inner().is_str() {
            if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
                let c = self.rt_call("ts_str_cmp", vec![l, r], Ty::Num, Repr::Int);
                let c = self.materialise(c, Ty::Num, Repr::Int);
                return Ok((
                    RValue::Binary(op, c, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                ));
            }
            if matches!(op, BinOp::Eq | BinOp::Ne) {
                // `==` converts a `String` object beside a primitive to the
                // string it wraps, where `===` compares the two values.
                let loose = self.a.string_objects
                    && matches!(b.operator, BinaryOperator::Equality | BinaryOperator::Inequality);
                let helper = if loose { "ts_str_loose_eq" } else { "ts_str_eq" };
                let e = self.rt_call(helper, vec![l, r], Ty::Bool, Repr::Int);
                return Ok(match op {
                    BinOp::Eq => (e, Ty::Bool, Repr::Int),
                    _ => {
                        let v = self.materialise(e, Ty::Bool, Repr::Int);
                        (RValue::Unary(UnOp::Not, v), Ty::Bool, Repr::Int)
                    }
                });
            }
        }

        // Relational comparison where either side is `unknown` / `any` / `Sum` or
        // an object type without direct `to_number_op` lowering: widen both
        // operands to `unknown` and follow JS Abstract Relational Comparison.
        if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
            let numeric_or_coercible = |t: &Ty| {
                t.is_num()
                    || (t.is_opt() && t.inner().is_num())
                    || matches!(
                        t.inner(),
                        Ty::Str
                            | Ty::StrLit(_)
                            | Ty::StrSet(_)
                            | Ty::Bool
                            | Ty::BoolLit(_)
                            | Ty::Null
                            | Ty::Undef
                            | Ty::Void
                            | Ty::Date
                            | Ty::Array(_)
                            | Ty::TypedArray(_)
                            | Ty::BigInt
                    )
            };
            if matches!(lt.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_))
                || matches!(rt.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_))
                || !numeric_or_coercible(&lt)
                || !numeric_or_coercible(&rt)
            {
                // Fast-path `unknown <op> number` / `number <op> unknown`: check the
                // `SumSlot::Box` tag inline so numeric comparisons avoid boxing the
                // known number and calling `ts_unknown_cmp`.
                let l_is_unk = matches!(lt.inner(), Ty::Unknown | Ty::Any);
                let r_is_unk = matches!(rt.inner(), Ty::Unknown | Ty::Any);
                let l_is_num = lt.is_num();
                let r_is_num = rt.is_num();
                if (l_is_unk && r_is_num) || (l_is_num && r_is_unk) {
                    let unk = if l_is_unk { l.clone() } else { r.clone() };
                    let num = if l_is_num { l.clone() } else { r.clone() };
                    let num_repr = if l_is_num { lr } else { rr };
                    let num_f = if num_repr == Repr::Int { self.to_f64(num) } else { num };
                    let num_tag = self.a.tagged_slots(&Ty::Unknown)
                        .and_then(|slots| slots.into_iter().find(|(_, s, _)| *s == crate::ty::SumSlot::Box).map(|(_, _, t)| t));
                    if let Some(tag) = num_tag {
                        let out = self.temp(Ty::Bool, Repr::Int);
                        let got_tag = self.into_temp(RValue::SumTag(unk.clone()), Ty::Num, Repr::Int);
                        let is_num = self.into_temp(
                            RValue::Binary(BinOp::Eq, got_tag, Operand::Const(Const::Int(i64::from(tag)))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (fast, slow, done) = (self.fresh(), self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: is_num, then: fast, else_: slow });
                        self.start(fast);
                        let unboxed = self.into_temp(
                            RValue::SumGet { value: unk, ty: Ty::Num, slot: crate::ty::SumSlot::Box },
                            Ty::Num,
                            Repr::F64,
                        );
                        let (a, b) = if l_is_unk { (unboxed, num_f) } else { (num_f, unboxed) };
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Binary(op, a, b)));
                        self.terminate(Term::Goto(done));
                        self.start(slow);
                        let (lrv, ltt, lrr) = self.convert(RValue::Use(l), lt, lr, &Ty::Unknown, Repr::F64);
                        let l = self.materialise(lrv, ltt, lrr);
                        let (rrv, rtt, rrr) = self.convert(RValue::Use(r), rt, rr, &Ty::Unknown, Repr::F64);
                        let r = self.materialise(rrv, rtt, rrr);
                        let c = self.rt_call("ts_unknown_cmp", vec![l, r], Ty::Num, Repr::Int);
                        let c = self.into_temp(c, Ty::Num, Repr::Int);
                        let slow_rv = match op {
                            BinOp::Lt => RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(-1))),
                            BinOp::Le => RValue::Binary(BinOp::Le, c, Operand::Const(Const::Int(0))),
                            BinOp::Gt => RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(1))),
                            BinOp::Ge => {
                                let eq0 = self.into_temp(RValue::Binary(BinOp::Eq, c.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                                let eq1 = self.into_temp(RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(1))), Ty::Bool, Repr::Int);
                                RValue::Binary(BinOp::BitOr, eq0, eq1)
                            }
                            _ => unreachable!(),
                        };
                        self.emit(StmtKind::Assign(Place::Local(out), slow_rv));
                        self.terminate(Term::Goto(done));
                        self.start(done);
                        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int));
                    }
                }
                let (lrv, ltt, lrr) = self.convert(RValue::Use(l), lt, lr, &Ty::Unknown, Repr::F64);
                let l = self.materialise(lrv, ltt, lrr);
                let (rrv, rtt, rrr) = self.convert(RValue::Use(r), rt, rr, &Ty::Unknown, Repr::F64);
                let r = self.materialise(rrv, rtt, rrr);
                let c = self.rt_call("ts_unknown_cmp", vec![l, r], Ty::Num, Repr::Int);
                let c = self.into_temp(c, Ty::Num, Repr::Int);
                let rv = match op {
                    BinOp::Lt => RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(-1))),
                    BinOp::Le => RValue::Binary(BinOp::Le, c, Operand::Const(Const::Int(0))),
                    BinOp::Gt => RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(1))),
                    BinOp::Ge => {
                        let eq0 = self.into_temp(
                            RValue::Binary(BinOp::Eq, c.clone(), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let eq1 = self.into_temp(
                            RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(1))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        RValue::Binary(BinOp::BitOr, eq0, eq1)
                    }
                    _ => unreachable!(),
                };
                return Ok((rv, Ty::Bool, Repr::Int));
            }
        }

        // Views and callable ABI adapters preserve the receiver's identity.
        // Use the same normalization for either side of either comparison.
        if matches!(op, BinOp::Eq | BinOp::Ne)
            && (matches!(lt.inner(), Ty::Iface(_)) || matches!(rt.inner(), Ty::Iface(_))
                || (matches!(lt.inner(), Ty::Fn(_)) && matches!(rt.inner(), Ty::Fn(_))))
        {
            if self.a.tagged_members(lt.inner()).is_some() || self.a.tagged_members(rt.inner()).is_some() {
                let (left, lt, lr) = self.convert(RValue::Use(l), lt, lr, &Ty::Unknown, Repr::F64);
                let l = self.materialise(left, lt.clone(), lr);
                let (right, rt, rr) = self.convert(RValue::Use(r), rt, rr, &Ty::Unknown, Repr::F64);
                let r = self.materialise(right, rt.clone(), rr);
                return Ok(self.sum_eq((l, lt), (r, rt), op == BinOp::Eq));
            }
            let l = self.reference_identity(l, &lt);
            let r = self.reference_identity(r, &rt);
            return Ok((RValue::Binary(op, l, r), Ty::Bool, Repr::Int));
        }

        // A tagged value compared with one of its members. What the cell
        // holds is the member's own value, so the comparison is the member's:
        // two strings by their contents, two numbers by their doubles, and
        // everything else by the identity the pointer already carries.
        //
        // Falling through instead emitted an `icmp` between a pointer and an
        // `i1`, which the module refused to assemble; where the types happened
        // to line up it compared a fresh cell's address, so `u === "a"` was
        // false for every string.
        let lt = if matches!(lt.inner(), Ty::Module(Dep::Builtin("Object.prototype"))) {
            Ty::Unknown
        } else {
            lt
        };
        let rt = if matches!(rt.inner(), Ty::Module(Dep::Builtin("Object.prototype"))) {
            Ty::Unknown
        } else {
            rt
        };
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let tagged = |t: &Ty| matches!(t.inner(), Ty::Sum(_) | Ty::Unknown | Ty::Any);
            let pair = match (tagged(&lt), tagged(&rt)) {
                (true, false) => Some(((l.clone(), lt.clone()), (r.clone(), rt.clone(), rr))),
                (false, true) => Some(((r.clone(), rt.clone()), (l.clone(), lt.clone(), lr))),
                _ => None,
            };
            // `=== null` and `=== undefined` already compare the word itself:
            // the singleton and the null pointer are what a tagged value holds
            // for those, under a tag of zero — except when `Ty::Sum` gave
            // `Ty::Undef` its own non-zero tag.
            if let Some(((tv, tt), (_, ot, _))) = &pair
                && *ot == Ty::Undef
                && matches!(tt.inner(), Ty::Sum(_))
                && self.a.slot_of(tt.inner(), &Ty::Undef).is_some_and(|(_, t)| t != 0)
            {
                let is_u = self.is_undefined(tv.clone(), tt);
                return Ok(match op {
                    BinOp::Eq => (RValue::Use(is_u), Ty::Bool, Repr::Int),
                    _ => (RValue::Unary(UnOp::Not, is_u), Ty::Bool, Repr::Int),
                });
            }
            if let Some(((tv, tt), (ov, ot, or_))) = pair
                && !matches!(ot.inner(), Ty::Null | Ty::Undef | Ty::Never)
            {
                return Ok(self.tagged_eq(
                    (tv, tt),
                    (ov, ot, or_),
                    op == BinOp::Eq,
                    (ty, repr),
                ));
            }
            // Two tagged values. Comparing the words asks where each widening
            // put its value rather than what it put there, and two of the five
            // slots allocate: `const a: unknown = 5; const b: unknown = 5`
            // made two cells and `a === b` answered false where node answers
            // true. Each side carries the table its own type wrote, so two
            // differently-typed sums, whose tags disagree about which member
            // is which, still compare by the member.
            if tagged(&lt) && tagged(&rt) {
                return Ok(self.sum_eq(
                    (l, lt),
                    (r, rt),
                    op == BinOp::Eq,
                ));
            }
        }

        // A boxed optional compared with a value of what it holds. The box is
        // an allocation rather than the value, so comparing the word compares
        // an address with the value: `o.flag === true` on a
        // `boolean | undefined` emitted an `icmp` between a pointer and an
        // `i1` and would not assemble. Absent is equal to nothing.
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let boxed =
                |t: &Ty| t.nullish().is_some() && crate::ty::opt_boxed(t.inner());
            let pair = match (boxed(&lt), boxed(&rt)) {
                (true, false) => Some(((l.clone(), lt.clone()), (r.clone(), rt.clone(), rr))),
                (false, true) => Some(((r.clone(), rt.clone()), (l.clone(), lt.clone(), lr))),
                _ => None,
            };
            if let Some(((bv, bt), (ov, ot, or_))) = pair
                && !matches!(ot.inner(), Ty::Null | Ty::Undef | Ty::Never)
            {
                return Ok(self.boxed_opt_eq(
                    (bv, bt),
                    (ov, ot, or_),
                    op == BinOp::Eq,
                    (ty, repr),
                ));
            }
        }

        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let opt_num_nullish = (lt.is_opt() && lt.inner().is_num() && matches!(rt.inner(), Ty::Null | Ty::Undef))
                || (rt.is_opt() && rt.inner().is_num() && matches!(lt.inner(), Ty::Null | Ty::Undef));
            let l_ll = if lt == Ty::Void { "ptr" } else { lt.ll_repr(lr) };
            let r_ll = if rt == Ty::Void { "ptr" } else { rt.ll_repr(rr) };
            if !opt_num_nullish && ((l_ll == "ptr") != (r_ll == "ptr") || (l_ll == "i1") != (r_ll == "i1")) {
                if matches!(b.operator, BinaryOperator::StrictEquality | BinaryOperator::StrictInequality)
                    || matches!(lt.inner(), Ty::Null | Ty::Undef | Ty::Void)
                    || matches!(rt.inner(), Ty::Null | Ty::Undef | Ty::Void)
                {
                    return Ok((
                        RValue::Use(Operand::Const(Const::Bool(op == BinOp::Ne))),
                        Ty::Bool,
                        Repr::Int,
                    ));
                }
                if (lt.inner().is_str() || lt.inner().is_bool() || lt.inner().is_num())
                    && (rt.inner().is_str() || rt.inner().is_bool() || rt.inner().is_num())
                {
                    let (lrv, ltt, lrr) = self.to_number_op(l, &lt, lr, Repr::F64, b.left.span())?;
                    let l = self.materialise(lrv, ltt, lrr);
                    let (rrv, rtt, rrr) = self.to_number_op(r, &rt, rr, Repr::F64, b.right.span())?;
                    let r = self.materialise(rrv, rtt, rrr);
                    return Ok((RValue::Binary(op, l, r), Ty::Bool, Repr::Int));
                }
                let (lrv, ltt, lrr) = self.convert(RValue::Use(l), lt, lr, &Ty::Unknown, Repr::F64);
                let l = self.materialise(lrv, ltt.clone(), lrr);
                let (rrv, rtt, rrr) = self.convert(RValue::Use(r), rt, rr, &Ty::Unknown, Repr::F64);
                let r = self.materialise(rrv, rtt.clone(), rrr);
                return Ok(self.sum_eq((l, ltt), (r, rtt), op == BinOp::Eq));
            }
        }

        if is_bitwise(op) {
            let (l, lt, lr) = if !lt.is_num() {
                let (rv, t, r) = self.to_number_op(l, &lt, lr, Repr::F64, b.left.span())?;
                (self.materialise(rv, t.clone(), r), t, r)
            } else {
                (l, lt, lr)
            };
            let (r, rt, rr) = if !rt.is_num() {
                let (rv, t, r) = self.to_number_op(r, &rt, rr, Repr::F64, b.right.span())?;
                (self.materialise(rv, t.clone(), r), t, r)
            } else {
                (r, rt, rr)
            };
            return Ok(self.bitwise(op, (l, lt, lr), (r, rt, rr), ty, repr));
        }

        // A constant a double holds exactly compares as one, which is the
        // `fcmp` below and nothing else: `x * x + y * y <= 4.0` in a loop
        // paid a range check, a rounding and a conversion every time round.
        let exact = |o: &Operand| matches!(o, Operand::Const(Const::Int(n)) if n.unsigned_abs() <= 1 << 53);
        if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
            && lt.is_num() && rt.is_num() && !lt.is_opt() && !rt.is_opt() && lr != rr
            && !exact(if lr == Repr::Int { &l } else { &r })
        {
            let (integer, limit, op) = if lr == Repr::Int { (l, r, op) } else {
                let reversed = match op {
                    BinOp::Lt => BinOp::Gt, BinOp::Le => BinOp::Ge,
                    BinOp::Gt => BinOp::Lt, BinOp::Ge => BinOp::Le,
                    _ => unreachable!(),
                };
                (r, l, reversed)
            };
            return Ok(self.integer_float_cmp(integer, limit, op));
        }

        let (l, lt, lr) = if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
            && !lt.is_num()
            && !(lt.is_opt() && lt.inner().is_num())
        {
            let (rv, t, r) = self.to_number_op(l, &lt, lr, want_repr, b.left.span())?;
            (self.materialise(rv, t.clone(), r), t, r)
        } else {
            (l, lt, lr)
        };
        let (r, rt, rr) = if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
            && !rt.is_num()
            && !(rt.is_opt() && rt.inner().is_num())
        {
            let (rv, t, r) = self.to_number_op(r, &rt, rr, want_repr, b.right.span())?;
            (self.materialise(rv, t.clone(), r), t, r)
        } else {
            (r, rt, rr)
        };
        let want_repr = if lt.is_opt() || rt.is_opt() { Repr::F64 } else { want_repr };
        let l = self.coerce(l, lt, lr, want_repr);
        let r = self.coerce(r, rt, rr, want_repr);
        Ok((RValue::Binary(op, l, r), ty, repr))
    }

    fn integer_float_cmp(&mut self, integer: Operand, limit: Operand, op: BinOp) -> (RValue, Ty, Repr) {
        let upper = matches!(op, BinOp::Le | BinOp::Gt);
        let rv = self.rt_call("ts_f64_integer_bound", vec![limit.clone(), Operand::Const(Const::Int(i64::from(upper)))], Ty::Num, Repr::Int);
        let bound = self.into_temp(rv, Ty::Num, Repr::Int);
        let below = self.into_temp(RValue::Binary(BinOp::Lt, integer, bound), Ty::Bool, Repr::Int);
        let outside = self.into_temp(RValue::Binary(
            if upper { BinOp::Ge } else { BinOp::Gt }, limit.clone(),
            Operand::Const(Const::F64(9223372036854775808.0_f64.to_bits())),
        ), Ty::Bool, Repr::Int);
        let below = self.into_temp(RValue::Binary(BinOp::BitOr, below, outside), Ty::Bool, Repr::Int);
        if matches!(op, BinOp::Lt | BinOp::Le) { return (RValue::Use(below), Ty::Bool, Repr::Int); }
        let above = self.into_temp(RValue::Unary(UnOp::Not, below), Ty::Bool, Repr::Int);
        let ordered = self.into_temp(RValue::Binary(BinOp::Eq, limit.clone(), limit), Ty::Bool, Repr::Int);
        (RValue::Binary(BinOp::BitAnd, above, ordered), Ty::Bool, Repr::Int)
    }

    /// The bitwise operators, which work on 32-bit integers whatever the
    /// operands were. `>>>` produces an unsigned one, which is why `-1 >>> 0`
    /// is 4294967295 rather than -1.
    ///
    /// `a &= b` needs every bit of this and had none of it: it was emitted as
    /// a plain `BinOp` and `c >>>= 2` on -16 answered 4611686018427387900
    /// where the same expression written out answered 1073741820.
    pub(in crate::build) fn bitwise(
        &mut self,
        op: BinOp,
        left: (Operand, Ty, Repr),
        right: (Operand, Ty, Repr),
        ty: Ty,
        repr: Repr,
    ) -> (RValue, Ty, Repr) {
        let (l, _, _) = left;
        let (r, _, _) = right;
        let li = self.to_wrapped_int(l);
        let ri = self.to_wrapped_int(r);
        let wrap = if op == BinOp::UShr { UnOp::ToUint32 } else { UnOp::Trunc32 };
        let a = self.into_temp(RValue::Unary(wrap, li), Ty::Num, Repr::Int);
        // Only the low five bits of a shift count are used.
        let b_op = if matches!(op, BinOp::Shl | BinOp::Shr | BinOp::UShr) {
            self.into_temp(
                RValue::Binary(BinOp::BitAnd, ri, Operand::Const(Const::Int(31))),
                Ty::Num,
                Repr::Int,
            )
        } else {
            self.into_temp(RValue::Unary(UnOp::Trunc32, ri), Ty::Num, Repr::Int)
        };
        let raw = self.into_temp(RValue::Binary(op, a, b_op), Ty::Num, Repr::Int);
        let out = if op == BinOp::UShr {
            RValue::Unary(UnOp::ToUint32, raw)
        } else {
            RValue::Unary(UnOp::Trunc32, raw)
        };
        self.convert(out, Ty::Num, Repr::Int, &ty, repr)
    }

    fn local_or_cell_ty(&self, o: &Operand) -> Option<(Ty, Repr)> {
        match o.place() {
            Some(Place::Local(l)) | Some(Place::Cell(l)) => {
                let local = &self.body.locals[*l as usize];
                Some((local.ty.clone(), local.repr))
            }
            _ => None,
        }
    }

    /// An index is an integer regardless of how the expression that produced
    /// it was represented, but converting one that is already an integer would
    /// emit an fptosi over an i64.
    pub(in crate::build) fn to_int(&mut self, o: Operand) -> Operand {
        if let Operand::Const(Const::Bool(b)) = o {
            return Operand::Const(Const::Int(i64::from(b)));
        }
        if let Some((ty, r)) = self.local_or_cell_ty(&o)
            && !ty.is_num()
        {
            return match self.to_number_op(o, &ty, r, Repr::Int, Span::default()) {
                Ok((rv, _, _)) => self.materialise(rv, Ty::Num, Repr::Int),
                Err(_) => Operand::Const(Const::Int(0)),
            };
        }
        if self.operand_repr(&o) == Repr::Int {
            return o;
        }
        self.into_temp(RValue::Cast { op: CastOp::F64ToInt, val: o }, Ty::Num, Repr::Int)
    }

    /// The value a typed array element load answers.
    ///
    /// Every width but the `BigInt64Array` pair is the load itself, widened by
    /// the emitter. Those two answer a counted object built from the payload,
    /// and it is built here rather than in the emitter because a load is a
    /// borrow to the release pass: a borrow of something freshly allocated is
    /// a count that never comes back down, which is a leak of one value per
    /// element read.
    pub(in crate::build) fn elem_after_load(
        &mut self,
        prim: crate::ty::Prim,
        load: RValue,
    ) -> (RValue, Ty, Repr) {
        if !prim.is_big() {
            return (load, prim.elem_ty(), prim.repr());
        }
        let raw = self.into_temp(load, Ty::Num, Repr::Int);
        // Signedness is the reader's here as at every other width: the same
        // eight bytes are -1 through a `BigInt64Array` and
        // 18446744073709551615 through a `BigUint64Array`.
        let f = if prim.is_signed() { "ts_bigint_from_i64" } else { "ts_bigint_from_u64" };
        let rv = self.rt_call(f, vec![raw], Ty::BigInt, Repr::F64);
        (rv, Ty::BigInt, Repr::F64)
    }

    pub(in crate::build) fn to_f64(&mut self, o: Operand) -> Operand {
        if let Operand::Const(Const::Bool(b)) = o {
            return Operand::Const(Const::F64((if b { 1.0_f64 } else { 0.0_f64 }).to_bits()));
        }
        if let Some((ty, r)) = self.local_or_cell_ty(&o)
            && !ty.is_num()
            && !(ty.is_opt() && ty.inner().is_num())
        {
            return match self.to_number_op(o, &ty, r, Repr::F64, Span::default()) {
                Ok((rv, _, _)) => self.materialise(rv, Ty::Num, Repr::F64),
                Err(_) => Operand::Const(Const::F64(f64::NAN.to_bits())),
            };
        }
        if self.operand_repr(&o) == Repr::F64 {
            return o;
        }
        self.into_temp(RValue::Cast { op: CastOp::IntToF64, val: o }, Ty::Num, Repr::F64)
    }

    /// `ToInt64`, which `fptosi` is not.
    ///
    /// A double outside an `i64`'s range is poison under `fptosi`, and
    /// JavaScript defines the answer for every finite one: truncate toward
    /// zero, then reduce modulo 2^64. The two disagree at a width narrower
    /// than the range that goes wrong, which is where this was found. Node
    /// stores 2048 into a `Uint16Array` for `2 ** 63 + 2 ** 11` and the
    /// hardware conversion stores 0.
    ///
    /// A value already held as an `i64` needs none of it: the truncation to
    /// the payload is `ToIntN` exactly, which is what the byte width has
    /// always relied on.
    fn to_wrapped_int(&mut self, o: Operand) -> Operand {
        if let Operand::Const(Const::Bool(b)) = o {
            return Operand::Const(Const::Int(i64::from(b)));
        }
        if let Some((ty, r)) = self.local_or_cell_ty(&o)
            && !ty.is_num()
        {
            let d = match self.to_number_op(o, &ty, r, Repr::F64, Span::default()) {
                Ok((rv, _, _)) => self.materialise(rv, Ty::Num, Repr::F64),
                Err(_) => Operand::Const(Const::F64(0.0_f64.to_bits())),
            };
            let rv = self.rt_call("ts_f64_wrap_i64", vec![d], Ty::Num, Repr::Int);
            return self.into_temp(rv, Ty::Num, Repr::Int);
        }
        if self.operand_repr(&o) == Repr::Int {
            return o;
        }
        let rv = self.rt_call("ts_f64_wrap_i64", vec![o], Ty::Num, Repr::Int);
        self.into_temp(rv, Ty::Num, Repr::Int)
    }

    /// The value on its way into a typed array's payload, in the
    /// representation that width's store narrows from.
    ///
    /// A float width wants the double, and so does `Uint8ClampedArray`, whose
    /// store rounds half to even before it clamps and so needs the fraction a
    /// truncation would have thrown away first.
    pub(in crate::build) fn to_elem(&mut self, p: crate::ty::Prim, o: Operand) -> Operand {
        // The emitter narrows BigInt at the store; its pointer must survive until then.
        if p.is_big() {
            return o;
        }
        match p.store_repr() {
            Repr::F64 => self.to_f64(o),
            Repr::Int => self.to_wrapped_int(o),
        }
    }

    /// How an operand is actually held. A constant carries its own answer; a
    /// place takes it from the local it names.
    pub(in crate::build) fn operand_repr(&self, o: &Operand) -> Repr {
        match o {
            Operand::Const(Const::Int(_)) | Operand::Const(Const::Bool(_)) => Repr::Int,
            Operand::Const(_) => Repr::F64,
            _ => match o.place() {
                // An optional number is a double however its local was
                // declared: the absent one is a NaN no integer holds, and the
                // storage the emitter gives it is a double either way.
                Some(Place::Local(l)) | Some(Place::Cell(l)) if is_opt_num(&self.body.locals[*l as usize].ty) => Repr::F64,
                Some(Place::Local(l)) | Some(Place::Cell(l)) => self.body.repr_of(*l),
                Some(Place::Index { base, .. }) => {
                    match self.body.locals[*base as usize].ty.inner() {
                        Ty::Array(e) => self.a.elem_repr(e),
                        Ty::TypedArray(p) => p.repr(),
                        _ => Repr::F64,
                    }
                }
                Some(Place::Field { owner: FieldOwner::Class(c), index, .. }) => self
                    .a
                    .classes
                    .get(c)
                    .and_then(|i| i.fields.get(*index as usize))
                    .map(|f| f.repr)
                    .unwrap_or(Repr::F64),
                _ => Repr::F64,
            },
        }
    }

    pub(in crate::build) fn coerce(&mut self, o: Operand, ty: Ty, from: Repr, to: Repr) -> Operand {
        if !ty.is_num() || from == to {
            return o;
        }
        let op = if to == Repr::F64 { CastOp::IntToF64 } else { CastOp::F64ToInt };
        self.into_temp(RValue::Cast { op, val: o }, Ty::Num, to)
    }

    fn unary(&mut self, u: &'a UnaryExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = node_id_of_unary(u);
        let typeof_ty = match self.node_ty_opt(node) {
            Some(t) if matches!(t, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => t,
            _ => Ty::Str,
        };
        if u.operator == UnaryOperator::Typeof
            && self.a.cjs_units.contains(&self.file)
            && let Expression::Identifier(id) = u.argument.without_parentheses()
            && matches!(id.name.as_str(), "module" | "exports")
            && self.sym_of_ref(id).is_none()
        {
            let value = self.intern("object");
            return Ok((RValue::Use(Operand::Const(Const::Str(value))), typeof_ty, Repr::F64));
        }
        if u.operator == UnaryOperator::Typeof
            && let Some(word) = self.graph.evaluator(self.file).configuration_type(&u.argument)
        {
            let value = self.intern(word);
            return Ok((RValue::Use(Operand::Const(Const::Str(value))), typeof_ty, Repr::F64));
        }
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        // Negating and complementing a `bigint` are calls, the value being a
        // heap object with no register to negate.
        if matches!(u.operator, UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot)
            && self.node_ty_opt(u.argument.node_id()).map(|t| t.inner().clone()) == Some(Ty::BigInt)
        {
            let (rv, t, r) = self.expr(&u.argument)?;
            let v = self.materialise(rv, t, r);
            let helper = if u.operator == UnaryOperator::UnaryNegation {
                "ts_bigint_neg"
            } else {
                "ts_bigint_not"
            };
            let rv = self.rt_call(helper, vec![v], Ty::BigInt, Repr::F64);
            return Ok((rv, Ty::BigInt, Repr::F64));
        }
        let op = match u.operator {
            UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus => {
                // Share Number's conversion path. Numeric operands retain
                // the representation already proved by the analysis.
                let (rv, t, r) = self.expr(&u.argument)?;
                let value = self.materialise(rv, t.clone(), r);
                let numeric_repr = if t.is_num() { repr } else { Repr::F64 };
                let (rv, t, r) = self.to_number_op(value, &t, r, numeric_repr, u.argument.span())?;
                if u.operator == UnaryOperator::UnaryPlus { return Ok((rv, t, r)); }
                let value = self.materialise(rv, t.clone(), r);
                return Ok((RValue::Unary(UnOp::Neg, value), t, r));
            }
            UnaryOperator::LogicalNot => UnOp::Not,
            UnaryOperator::BitwiseNot => UnOp::BitNot,
            UnaryOperator::Typeof => {
                // A generator over a builtin's cursor steps and has neither of
                // the other two, as the cursor node hands back has not.
                if self.a.native_method_tests.contains(&(self.scope, node))
                    && let Expression::StaticMemberExpression(m) = u.argument.without_parentheses()
                    && matches!(m.property.name.as_str(), "return" | "throw")
                    && matches!(self.node_ty(m.object.node_id()).inner(), Ty::Gen(..))
                {
                    let (rv, t, r) = self.expr(&m.object)?;
                    let g = self.materialise(rv, t, r);
                    let has = self.rt_call("ts_gen_resumable", vec![g], Ty::Bool, Repr::Int);
                    let has = self.materialise(has, Ty::Bool, Repr::Int);
                    return Ok(self.function_or_undefined(has, typeof_ty));
                }
                // A class's method, which an instance has unless the class
                // declared it optional and nothing the instance is
                // implements it, or one it was given in place of it.
                if self.a.native_method_tests.contains(&(self.scope, node))
                    && let Expression::StaticMemberExpression(m) = u.argument.without_parentheses()
                    && let Ty::Class(cls) = self.node_ty(m.object.node_id()).inner().clone()
                    && self.a.classes.get(&cls).is_some_and(|ci| ci.methods.contains_key(m.property.name.as_str()))
                {
                    let (rv, t, r) = self.expr(&m.object)?;
                    let o = self.materialise(rv, t, r);
                    let has = self.method_present(&cls, m.property.name.as_str(), o)?;
                    return Ok(self.function_or_undefined(has, typeof_ty));
                }
                // An optional method of a view: whether the value behind it
                // has one is the table's to answer, with nothing to read.
                if let Expression::StaticMemberExpression(m) = u.argument.without_parentheses()
                    && !m.optional
                    && let Ty::Iface(view) = self.node_ty(m.object.node_id()).inner().clone()
                    && self.a.shapes[view as usize].field(m.property.name.as_str()).is_some_and(|(_, f)| f.ty.is_opt() && matches!(f.ty.inner(), Ty::Fn(_)))
                {
                    let (rv, t, r) = self.expr(&m.object)?;
                    let o = self.materialise(rv, t, r);
                    let has = self.view_member_present(o, view, m.property.name.as_str());
                    return Ok(self.function_or_undefined(has, typeof_ty));
                }
                if self.a.native_method_tests.contains(&(self.scope, node)) {
                    let word = self.intern("function");
                    return Ok((RValue::Use(Operand::Const(Const::Str(word))), typeof_ty, Repr::F64));
                }
                // An unshadowed builtin global constructor (`typeof MessageChannel`,
                // `typeof SharedArrayBuffer`, etc.) answers `"function"` directly.
                if let Expression::Identifier(id) = u.argument.without_parentheses()
                    && self.sym_of_ref(id).is_none()
                    && !self.a.ext_globals.contains_key(id.name.as_str())
                    && crate::api::globalthis::NODE_GLOBALS.contains(&id.name.as_str())
                    && (crate::ty::builtin_named(id.name.as_str()).is_some()
                        || matches!(
                            id.name.as_str(),
                            "BigInt"
                                | "Symbol"
                                | "Function"
                                | "Object"
                                | "Array"
                                | "String"
                                | "Number"
                                | "Boolean"
                                | "Proxy"
                        ))
                {
                    let word = self.intern("function");
                    return Ok((RValue::Use(Operand::Const(Const::Str(word))), typeof_ty, Repr::F64));
                }
                // A name that binds nothing and is no global here, which
                // the analysis read as the `undefined` it is: there is no
                // variable to load.
                if let Expression::Identifier(id) = u.argument.without_parentheses()
                    && self.sym_of_ref(id).is_none()
                    && self.node_ty_opt(id.node_id()) == Some(Ty::Undef)
                {
                    let word = self.intern("undefined");
                    return Ok((RValue::Use(Operand::Const(Const::Str(word))), typeof_ty, Repr::F64));
                }
                let (rv, t, r) = self.expr(&u.argument)?;
                let (rv, got_ty, r) = self.type_of(rv, t, r)?;
                return Ok(self.convert(rv, got_ty, r, &typeof_ty, Repr::F64));
            }
            // `void e` evaluates `e` for its effects and is `undefined`. The
            // value lands in a temporary nothing reads, which is what tells the
            // release pass to let it go here.
            UnaryOperator::Void => {
                let (rv, t, r) = self.expr(&u.argument)?;
                let _ = self.materialise(rv, t, r);
                return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
            }
            // The checker has already established that the property admits
            // `undefined`, so this is the store that says so. `delete` answers
            // true for a property it removed, and every one that reaches here
            // is one.
            UnaryOperator::Delete => {
                // `delete (proto as any).name`: the checker took the name
                // off what the local is read as, and the layout keeps its
                // slot, so there is nothing to do here.
                if let Expression::StaticMemberExpression(m) = &u.argument
                    && matches!(m.object.without_parentheses(), Expression::TSAsExpression(_))
                {
                    return Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int));
                }
                // A chain that stops before the property deletes nothing and
                // answers `true`, as node's does.
                if let Expression::ChainExpression(c) = &u.argument {
                    let out = self.temp(Ty::Bool, Repr::Int);
                    let (bail, join) = (self.fresh(), self.fresh());
                    let deleted = match &c.expression {
                        ChainElement::ComputedMemberExpression(m) => {
                            let base = self.chain_base(&m.object, m.optional, bail)?;
                            self.delete_computed(base, m)?
                        }
                        ChainElement::StaticMemberExpression(m) => {
                            let (o, ot, _) = self.chain_base(&m.object, m.optional, bail)?;
                            self.delete_named(o, &ot, m.property.name.as_str(), m.span)?;
                            Operand::Const(Const::Bool(true))
                        }
                        _ => return err(self.file, u.span, "`delete` is only defined on a declared property here"),
                    };
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(deleted)));
                    self.terminate(Term::Goto(join));
                    self.start(bail);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return Ok(self.convert(RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int, &ty, repr));
                }
                if let Expression::ComputedMemberExpression(m) = &u.argument {
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let o = self.materialise(orv, ot.clone(), or_);
                    let deleted = self.delete_computed((o, ot, or_), m)?;
                    return Ok(self.convert(RValue::Use(deleted), Ty::Bool, Repr::Int, &ty, repr));
                }
                let Expression::StaticMemberExpression(m) = &u.argument else {
                    return err(self.file, u.span, "`delete` is only defined on a declared property here");
                };
                if let Some((place, fty, frepr)) = self.named_member_place(m)? {
                    self.clear_property(place, &fty, frepr);
                } else {
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let o = self.materialise(orv, ot.clone(), or_);
                    self.delete_named(o, &ot, m.property.name.as_str(), m.span)?;
                }
                return Ok(self.convert(
                    RValue::Use(Operand::Const(Const::Bool(true))),
                    Ty::Bool,
                    Repr::Int,
                    &ty,
                    repr,
                ));
            }
        };
        let (rv, t, r) = if matches!(op, UnOp::Not) {
            self.expr_for_truthy(&u.argument)?
        } else {
            self.expr(&u.argument)?
        };
        let v = self.materialise(rv, t.clone(), r);
        if matches!(op, UnOp::BitNot) {
            // Complement performs the same numeric conversion before its
            // 32-bit wrapping, including for strings and nullish values.
            let (rv, nt, nr) = self.to_number_op(v, &t, r, Repr::F64, u.argument.span())?;
            let number = self.materialise(rv, nt, nr);
            let i = self.to_wrapped_int(number);
            let w = self.into_temp(RValue::Unary(UnOp::Trunc32, i), Ty::Num, Repr::Int);
            let n = self.into_temp(RValue::Unary(UnOp::BitNot, w), Ty::Num, Repr::Int);
            return Ok(self.convert(
                RValue::Unary(UnOp::Trunc32, n),
                Ty::Num,
                Repr::Int,
                &ty,
                repr,
            ));
        }
        // `!x` is the negation of what `x` is worth as a condition, not of
        // its bits: a number, a string and a reference are each falsy in their
        // own way. Complementing the operand directly emitted an `xor i1` over
        // a double, which the verifier rejects.
        if matches!(op, UnOp::Not) {
            let b = self.truthy(v, &t);
            return Ok(self.convert(RValue::Unary(UnOp::Not, b), Ty::Bool, Repr::Int, &ty, repr));
        }
        // Negation keeps the operand's representation, so the operand has to be
        // brought to the one the result is held in first.
        let v = if matches!(op, UnOp::Neg) { self.coerce(v, t, r, repr) } else { v };
        Ok((RValue::Unary(op, v), ty, repr))
    }

    /// What `typeof` answers.
    ///
    /// The static type decides it, so the usual case is a constant and the
    /// operand is evaluated only for its effects. A nullish type is the one
    /// case with two answers: `undefined` is its own word, and `null` reports
    /// `object` as it does in JavaScript.
    fn function_or_undefined(&mut self, has: Operand, ty: Ty) -> (RValue, Ty, Repr) {
        let (function, undefined) = (self.intern("function"), self.intern("undefined"));
        let out = self.temp(ty.clone(), Repr::F64);
        let (yes, no, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has, then: yes, else_: no });
        for (block, word) in [(yes, function), (no, undefined)] {
            self.start(block);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(word)))));
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        (RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64)
    }

    pub(in crate::build) fn type_of(&mut self, rv: RValue, t: Ty, r: Repr) -> R<(RValue, Ty, Repr)> {
        if matches!(t.inner(), Ty::Iface(_)) {
            let (rv, t, r) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
            return self.type_of(rv, t, r);
        }
        let base = type_of_name(t.inner());
        let n = t.nullish();
        let test_undef = n.is_some_and(|n| n.undef) && base != "undefined";
        let test_null = n.is_some_and(|n| n.null) && base != "object";

        let v = self.materialise(rv, t.clone(), r);
        if matches!(t.inner(), Ty::Null | Ty::Undef) {
            return Ok((RValue::Use(self.nullish_word(v, "object")), Ty::Str, Repr::F64));
        }
        if self.a.string_objects && base == "string" {
            let out = self.temp(Ty::Str, Repr::F64);
            let join = self.fresh();
            if test_undef {
                let gone = self.is_undefined(v.clone(), &t);
                let (yes, no) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: gone, then: yes, else_: no });
                self.start(yes);
                let i = self.intern("undefined");
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(i)))));
                self.terminate(Term::Goto(join));
                self.start(no);
            }
            let word = self.string_type_word(v);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(word)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64));
        }
        // A sum is the one type whose answer is not decidable here: which
        // member is in the cell is what the tag says, so this is a switch over
        // the members rather than a constant. Members that answer the same
        // word share an arm, so `string | "--help"` is one test and not two.
        if matches!(t.inner(), Ty::Sum(_) | Ty::Unknown) {
            let of = t.inner().clone();
            return self.type_of_sum(&of, v, test_undef || test_null || of == Ty::Unknown);
        }
        if !test_undef && !test_null {
            let i = self.intern(base);
            return Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::F64));
        }
        let out = self.temp(Ty::Str, Repr::F64);
        let join = self.fresh();
        for (probe, answer) in [(Const::Undef, "undefined"), (Const::Null, "object")] {
            let wanted = match probe {
                Const::Undef => test_undef,
                _ => test_null,
            };
            if !wanted {
                continue;
            }
            let cond = self.into_temp(
                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(probe)),
                Ty::Bool,
                Repr::Int,
            );
            let yes = self.fresh();
            let no = self.fresh();
            self.terminate(Term::If { cond, then: yes, else_: no });
            self.start(yes);
            let i = self.intern(answer);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Str(i))),
            ));
            self.terminate(Term::Goto(join));
            self.start(no);
        }
        let i = self.intern(base);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Str(i))),
        ));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64))
    }

    /// `typeof x === "word"` where `x` is tagged, as a test on the tag.
    ///
    /// The members answering that word are a set of tags, so the whole test is
    /// a compare per tag and an `or` between them, and usually there is one.
    /// `undefined` is the null pointer, which is why the null case is a branch
    /// rather than another tag: reading a tag out of it would fault.
    /// `x instanceof ArrayBuffer`, where the right names a builtin type
    /// rather than a class.
    ///
    /// The same shape `typeof_tag_test` has and for the same reason: which
    /// member a tagged value holds is its tag, so the question is a comparison
    /// against the tags whose member is the named type. What differs is the
    /// predicate, `typeof` having answered "object" for every one of them.
    /// Whether one member of a tagged type is an instance of what the test
    /// named. A class target asks the hierarchy; everything else asks the
    /// builtin table, which is what this used to do for all of them.
    fn member_is(a: &Analysis, m: &Ty, named: &Ty) -> bool {
        match (m, named) {
            (Ty::Class(c), Ty::Class(to)) => {
                c == to || crate::infer::Infer::derives_from(a, c, to)
            }
            // A class over a runtime value is an instance of what that value is.
            (Ty::Class(c), _) if let Some(n) = crate::infer::Infer::native_of(a, c) => {
                n == *named || crate::ty::is_builtin_instance(&n, named)
            }
            _ => crate::ty::is_builtin_instance(m, named),
        }
    }

    /// Whether a value already read is an instance of one class, which
    /// `instanceof` asks once per class it names.
    /// ES2022 `#x in obj` private brand check.
    ///
    /// In ECMAScript, `#x in rhs` throws a `TypeError` when `rhs` is not an
    /// object, and otherwise answers whether `rhs` carries the private brand of
    /// the enclosing class that declared `#x`.
    fn private_in(&mut self, p: &'a PrivateInExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(target) = self.a.private_in_targets.get(&(self.scope, p.node_id())).cloned() else {
            return err(self.file, p.span, format!("private name `#{}` is not declared in an enclosing class", p.left.name));
        };
        let (targets, is_static) = match target {
            crate::infer::PrivateInTarget::Class { name, is_static } => (vec![name], is_static),
            crate::infer::PrivateInTarget::Generic { file, decl, is_static } => {
                let mut all: Vec<String> = self
                    .a
                    .class_declarations
                    .iter()
                    .filter(|(_, (f, n, _))| *f == file && *n == decl)
                    .map(|(k, _)| k.clone())
                    .collect();
                all.sort();
                (all, is_static)
            }
        };
        if is_static && let Some(rhs_cls) = self.class_value(&p.right) {
            let hit = targets.iter().any(|t| t == &rhs_cls);
            return Ok((RValue::Use(Operand::Const(Const::Bool(hit))), Ty::Bool, Repr::Int));
        }
        let raw = matches!(&p.right, Expression::Identifier(_));
        let (rrv, rt, rr) = if raw {
            let prev = std::mem::replace(&mut self.no_narrow, true);
            let read = self.expr(&p.right);
            self.no_narrow = prev;
            read?
        } else {
            self.expr(&p.right)?
        };
        let v = self.materialise(rrv, rt.clone(), rr);
        let msg = format!("Cannot use 'in' operator to search for '#{}' in non-object", p.left.name);
        let is_primitive = |t: &Ty| {
            matches!(
                t,
                Ty::Null
                    | Ty::Undef
                    | Ty::Void
                    | Ty::Bool
                    | Ty::BoolLit(_)
                    | Ty::Num
                    | Ty::NumSet(_)
                    | Ty::Str
                    | Ty::StrLit(_)
                    | Ty::StrSet(_)
                    | Ty::BigInt
                    | Ty::Symbol
            )
        };
        if is_primitive(rt.inner()) {
            let msg_op = Operand::Const(Const::Str(self.intern(&msg)));
            let call = self.rt_call("ts_type_error", vec![msg_op], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            let dead = self.fresh();
            self.start(dead);
            return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
        }
        if let Some(members) = self.a.tagged_members(rt.inner()) {
            let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
            let mut bad_cond = if rt.inner() == &Ty::Unknown || rt.is_opt() {
                self.into_temp(
                    RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                )
            } else {
                Operand::Const(Const::Bool(false))
            };
            for m in &members {
                if !is_primitive(m) {
                    continue;
                }
                if let Some((_, t)) = self.a.slot_of(rt.inner(), m) {
                    let hit = self.into_temp(
                        RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(t)))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    bad_cond = self.into_temp(RValue::Binary(BinOp::BitOr, bad_cond, hit), Ty::Bool, Repr::Int);
                }
            }
            if !matches!(bad_cond, Operand::Const(Const::Bool(false))) {
                let (bad, ok) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: bad_cond, then: bad, else_: ok });
                self.start(bad);
                let msg_op = Operand::Const(Const::Str(self.intern(&msg)));
                let call = self.rt_call("ts_type_error", vec![msg_op], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Unreachable);
                self.start(ok);
            }
        } else if rt.is_opt() {
            let absent = self.is_nullish(v.clone(), &rt);
            let (bad, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: absent, then: bad, else_: ok });
            self.start(bad);
            let msg_op = Operand::Const(Const::Str(self.intern(&msg)));
            let call = self.rt_call("ts_type_error", vec![msg_op], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            self.start(ok);
        }
        if is_static {
            // An instance or plain object never carries a static private brand.
            return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
        }
        if let [target] = targets.as_slice() {
            return self.class_instance_test(v, rt, rr, target.clone());
        }
        let out = self.temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
        let join = self.fresh();
        for target in targets {
            let (rv, ty, repr) = self.class_instance_test(v.clone(), rt.clone(), rr, target)?;
            let hit = self.into_temp(rv, ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(hit.clone())));
            let next = self.fresh();
            self.terminate(Term::If { cond: hit, then: join, else_: next });
            self.start(next);
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int))
    }

    pub(in crate::build) fn class_instance_test(&mut self, v: Operand, lt: Ty, lr: Repr, target: String) -> R<(RValue, Ty, Repr)> {
        // An `unknown` answers from the id its described box carries.
        // Every other member answers false, which the emitted test says by
        // checking the tag before it reads anything.
        if matches!(lt.inner(), Ty::Unknown | Ty::Iface(_)) {
            let (rv, ty, repr) = self.convert(RValue::Use(v), lt, lr, &Ty::Unknown, Repr::F64);
            let v = self.materialise(rv, ty, repr);
            let tag = self.desc_tag(&Ty::Unknown);
            return Ok((
                RValue::DescIs { value: v, ask: crate::mir::DescAsk::Class(target), tag },
                Ty::Bool,
                Repr::Int,
            ));
        }
        // A sum of classes is decided by the tag it already carries, the
        // same machinery a builtin target uses. Reading it as a class
        // pointer walked the tag bits and segfaulted.
        if matches!(lt.inner(), Ty::Sum(_)) {
            return self.instance_value_test(v, &lt, &Ty::Class(target));
        }
        // A runtime value asked whether it is a program's class over it,
        // which the block of fields it may carry answers: a value the
        // runtime made has none. Asked through the class at the root, the
        // one whose layout every class under it begins with.
        let native_root = crate::infer::Infer::native_of(self.a, &target)
            .filter(|n| *n == *lt.inner())
            .and_then(|_| crate::infer::Infer::native_root(self.a, &target));
        let Some(Ty::Class(base)) = native_root.clone().map(Ty::Class).or_else(|| Some(lt.inner().clone())) else {
            return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
        };
        let settled = if native_root.is_some() {
            None
        } else if crate::infer::Infer::derives_from(self.a, &base, &target) {
            Some(true)
        } else if !crate::infer::Infer::derives_from(self.a, &target, &base) {
            Some(false)
        } else {
            None
        };
        // Null is not an instance of anything, so a type that admits it
        // keeps a test even where the hierarchy settled the rest.
        let nullish = self.is_nullish(v.clone(), &lt);
        if let Some(answer) = settled {
            if !answer || !lt.is_opt() {
                return Ok((
                    RValue::Use(Operand::Const(Const::Bool(answer))),
                    Ty::Bool,
                    Repr::Int,
                ));
            }
            return Ok((RValue::Unary(UnOp::Not, nullish), Ty::Bool, Repr::Int));
        }
        let test = RValue::IsInstance { value: v, base, class: target };
        if !lt.is_opt() {
            return Ok((test, Ty::Bool, Repr::Int));
        }
        // A null pointer has no vtable to read, so the test only runs on
        // the branch where there is an object.
        let out = self.temp(Ty::Bool, Repr::Int);
        let empty = self.fresh();
        let probe = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: nullish, then: empty, else_: probe });
        self.start(empty);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Bool(false))),
        ));
        self.terminate(Term::Goto(join));
        self.start(probe);
        self.emit(StmtKind::Assign(Place::Local(out), test));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((
            RValue::Use(Operand::Copy(Place::Local(out))),
            Ty::Bool,
            Repr::Int,
        ))
    }

    fn instance_tag_test(
        &mut self,
        arg: &'a Expression<'a>,
        named: &Ty,
    ) -> R<(RValue, Ty, Repr)> {
        // At the declared type, for the reason the class arm reads there: the
        // narrowed name would have re-tagged the value into the member this
        // test is about to decide.
        let raw = matches!(arg, Expression::Identifier(_));
        let (rv, t, r) = if raw {
            let prev = std::mem::replace(&mut self.no_narrow, true);
            let read = self.expr(arg);
            self.no_narrow = prev;
            read?
        } else {
            self.expr(arg)?
        };
        let v = self.materialise(rv, t.clone(), r);
        self.instance_value_test(v, &t, named)
    }

    /// Test a value that has already been evaluated, sharing instanceof's
    /// tagged and described-value dispatch with builtin argument coercions.
    pub(in crate::build) fn instance_value_test(
        &mut self, v: Operand, t: &Ty, named: &Ty,
    ) -> R<(RValue, Ty, Repr)> {
        if matches!(t.inner(), Ty::Iface(_)) {
            let (rv, ty, repr) = self.convert(RValue::Use(v), t.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let value = self.materialise(rv, ty.clone(), repr);
            return self.instance_value_test(value, &ty, named);
        }
        let of = t.inner().clone();
        let members = self.a.tagged_members(&of);
        let Some(members) = members else {
            // One `TsEvent` under five surfaces, so which one a value declared
            // `Event` is, is a field on it rather than its type. This is the
            // one builtin whose `instanceof` is a call.
            if of == Ty::Event
                && let Some(helper) = crate::ty::event_subtype_test(named)
            {
                let rv = self.rt_call(helper, vec![v], Ty::Bool, Repr::Int);
                return Ok((rv, Ty::Bool, Repr::Int));
            }
            // A class asked about one under it: the object's header says.
            if let (Ty::Class(base), Ty::Class(target)) = (&of, named)
                && base != target
                && crate::infer::Infer::derives_from(self.a, target, base)
            {
                let test = RValue::IsInstance { value: v.clone(), base: base.clone(), class: target.clone() };
                if !t.is_opt() {
                    return Ok((test, Ty::Bool, Repr::Int));
                }
                let out = self.temp(Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                let nullish = self.is_nullish(v, t);
                let (probe, join) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: nullish, then: join, else_: probe });
                self.start(probe);
                self.emit(StmtKind::Assign(Place::Local(out), test));
                self.terminate(Term::Goto(join));
                self.start(join);
                return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int));
            }
            // Nothing tagged, so the declared type settles it. The value is
            // still read, because the left of an `instanceof` may be a call.
            let yes = Self::member_is(self.a, &of, named);
            if !yes || !t.is_opt() {
                return Ok((
                    RValue::Use(Operand::Const(Const::Bool(yes))),
                    Ty::Bool,
                    Repr::Int,
                ));
            }
            // Null is not an instance of anything, so a type that admits it
            // keeps a test where the rest of the answer is settled.
            let nullish = self.is_nullish(v, t);
            return Ok((RValue::Unary(UnOp::Not, nullish), Ty::Bool, Repr::Int));
        };
        if members.iter().any(|member| matches!(member, Ty::Iface(_))) {
            let original = v.clone();
            let described_tag = self.desc_tag(&of);
            return self.dispatch_members(v, &of, Ty::Bool, Repr::Int, self.span, |b, value, member| {
                if member == Ty::Described {
                    let ask = match named {
                        Ty::Class(class) => crate::mir::DescAsk::Class(class.clone()),
                        other => crate::mir::DescAsk::builtin(other.clone()),
                    };
                    return Ok((RValue::DescIs { value: original.clone(), ask, tag: described_tag }, Ty::Bool, Repr::Int));
                }
                b.instance_value_test(value, &member, named)
            });
        }
        let tags: Vec<i64> = members
            .iter()
            .filter(|m| **m != Ty::Described && Self::member_is(self.a, m, named))
            .filter_map(|m| self.a.slot_of(&of, m).map(|(_, t)| i64::from(t)))
            .collect();
        // One tag stands for every type outside the six, so whether it is this
        // one is the box's own question rather than the tag's. `describes`
        // checks the tag before it reads the id, so it is safe to ask of a
        // value that turns out to be a string.
        let described = members.contains(&Ty::Described);

        let out = self.temp(Ty::Bool, Repr::Int);
        let join = self.fresh();
        // `undefined` is the null pointer here and is an instance of nothing,
        // so the test only runs on the branch where there is a value.
        let nullable = t.nullish().is_some_and(|n| n.undef) || of == Ty::Unknown;
        if nullable {
            let isnull = self.into_temp(
                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let yes = self.fresh();
            let no = self.fresh();
            self.terminate(Term::If { cond: isnull, then: yes, else_: no });
            self.start(yes);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Bool(false))),
            ));
            self.terminate(Term::Goto(join));
            self.start(no);
        }

        let mut acc: Option<Operand> = None;
        if described {
            acc = Some(self.into_temp(
                RValue::DescIs {
                    value: v.clone(),
                    ask: match named {
                        Ty::Class(c) => crate::mir::DescAsk::Class(c.clone()),
                        other => crate::mir::DescAsk::builtin(other.clone()),
                    },
                    tag: self.desc_tag(&of),
                },
                Ty::Bool,
                Repr::Int,
            ));
        }
        if !tags.is_empty() {
            let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
            for t in tags {
                let one = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(t))),
                    Ty::Bool,
                    Repr::Int,
                );
                acc = Some(match acc {
                    None => one,
                    Some(prev) => self.into_temp(
                        RValue::Binary(BinOp::BitOr, prev, one),
                        Ty::Bool,
                        Repr::Int,
                    ),
                });
            }
        }
        // No member is that type, so nothing this value can hold answers the
        // question whatever its tag turns out to be.
        let hit = acc.unwrap_or(Operand::Const(Const::Bool(false)));
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(hit)));
        // A member that is a class above the one asked about holds an object
        // whose header says whether it is one.
        if let Ty::Class(target) = named {
            let above: Vec<(Ty, u8)> = members.iter()
                .filter(|m| matches!(m, Ty::Class(c) if c != target && crate::infer::Infer::derives_from(self.a, target, c)))
                .filter_map(|m| self.a.slot_of(&of, m).map(|(_, tag)| (m.clone(), tag)))
                .collect();
            if !above.is_empty() {
                let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
                for (member, t) in above {
                    let Ty::Class(base) = &member else { continue };
                    let is = self.into_temp(RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(t)))), Ty::Bool, Repr::Int);
                    let (probe, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is, then: probe, else_: next });
                    self.start(probe);
                    let held = self.tagged_member_read(&of, &member, v.clone(), Repr::F64);
                    let test = RValue::IsInstance { value: held, base: base.clone(), class: target.clone() };
                    self.emit(StmtKind::Assign(Place::Local(out), test));
                    self.terminate(Term::Goto(next));
                    self.start(next);
                }
            }
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((
            RValue::Use(Operand::Copy(Place::Local(out))),
            Ty::Bool,
            Repr::Int,
        ))
    }

    fn typeof_tag_test(
        &mut self,
        arg: &'a Expression<'a>,
        at: &Ty,
        word: &str,
        eq: bool,
    ) -> R<(RValue, Ty, Repr)> {
        // Tags belong to a sum rather than to the program, so reading `x` at the
        // type flow analysis narrowed it to re-tags it into that sum's
        // numbering. The only thing done with the value here is to read its tag
        // straight back, and a re-tag is a bijection on the members, so the
        // same question asked of what the variable holds is the same answer
        // against a different constant. Asking it there costs neither the
        // re-tag nor the reference the narrowed name would have taken.
        //
        // Only a bare variable, because that is the only read `no_narrow`
        // describes; anything else is lowered exactly as before.
        let raw = matches!(arg, Expression::Identifier(_));
        let (rv, t, r) = if raw {
            let prev = std::mem::replace(&mut self.no_narrow, true);
            let read = self.expr(arg);
            self.no_narrow = prev;
            read?
        } else {
            self.expr(arg)?
        };

        let (rv, t, r) = if matches!(t.inner(), Ty::Iface(_)) {
            self.convert(rv, t, r, &Ty::Unknown, Repr::F64)
        } else { (rv, t, r) };

        // Whatever the read produced is what carries the tags, which is the
        // declared type when the narrowing was skipped and the narrowed one
        // otherwise. A read that is not tagged at all cannot answer by tag.
        let at =
            if matches!(t.inner(), Ty::Sum(_) | Ty::Unknown) { t.clone() } else { at.clone() };
        let of = at.inner().clone();
        let members = self.a.tagged_members(&of).unwrap_or_default();
        let tags: Vec<i64> = members
            .iter()
            .filter(|m| **m != Ty::Described && crate::ty::type_of_name(m) == word)
            .filter_map(|m| self.a.slot_of(&of, m).map(|(_, t)| i64::from(t)))
            .collect();
        // One tag stands for every type outside the other six, so the word it
        // answers is the box's own question rather than the tag's. `describes`
        // checks the tag before it reads the id, so it is safe to ask of a
        // value that turns out to be a string.
        let described = members.contains(&Ty::Described).then(|| interned_word(word)).flatten();

        let (rv, t, r) = self.convert(rv, t, r, &at, r);
        let v = self.materialise(rv, t, r);

        let out = self.temp(Ty::Bool, Repr::Int);
        let join = self.fresh();
        let nullable = at.nullish().is_some_and(|n| n.undef) || of == Ty::Unknown;
        if nullable {
            let isnull = self.into_temp(
                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let yes = self.fresh();
            let no = self.fresh();
            self.terminate(Term::If { cond: isnull, then: yes, else_: no });
            self.start(yes);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Bool((word == "undefined") == eq))),
            ));
            self.terminate(Term::Goto(join));
            self.start(no);
        }

        let mut acc: Option<Operand> = None;
        if let Some(w) = described {
            acc = Some(self.into_temp(
                RValue::DescIs {
                    value: v.clone(),
                    ask: crate::mir::DescAsk::Word(w),
                    tag: self.desc_tag(&of),
                },
                Ty::Bool,
                Repr::Int,
            ));
        }
        if !tags.is_empty() {
            let tag = self.into_temp(RValue::SumTag(v), Ty::Num, Repr::Int);
            for t in tags {
                let one = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(t))),
                    Ty::Bool,
                    Repr::Int,
                );
                acc = Some(match acc {
                    None => one,
                    Some(prev) => self.into_temp(
                        RValue::Binary(BinOp::BitOr, prev, one),
                        Ty::Bool,
                        Repr::Int,
                    ),
                });
            }
        }
        // No member answers that word, so the test is settled: nothing this
        // value can hold is a `function`, whatever the tag turns out to be.
        let hit = acc.unwrap_or(Operand::Const(Const::Bool(false)));
        let rv = if eq {
            RValue::Use(hit)
        } else {
            RValue::Unary(UnOp::Not, hit)
        };
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((
            RValue::Use(Operand::Copy(Place::Local(out))),
            Ty::Bool,
            Repr::Int,
        ))
    }

    /// `typeof` over a sum, as a switch on the tag its cell carries.    /// `typeof` over a sum, as a switch on the tag its cell carries.
    ///
    /// The null case comes first when the type admits one, because reading a
    /// tag out of the null pointer is a fault rather than an answer, and
    /// JavaScript says `typeof null` is `"object"` anyway.
    fn type_of_sum(
        &mut self,
        of: &Ty,
        v: Operand,
        nullish: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let out = self.temp(Ty::Str, Repr::F64);
        let join = self.fresh();
        let members = self.a.tagged_members(of).unwrap_or_default();

        if nullish {
            let cond = self.into_temp(
                RValue::Binary(BinOp::Eq, v.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let yes = self.fresh();
            let no = self.fresh();
            self.terminate(Term::If { cond, then: yes, else_: no });
            self.start(yes);
            let i = self.intern("undefined");
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Str(i))),
            ));
            self.terminate(Term::Goto(join));
            self.start(no);
        }

        let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut blocks: Vec<(BlockId, &'static str)> = Vec::new();
        // One tag stands for every type outside the other six, so its word is
        // read out of the box rather than written here.
        let mut described: Option<BlockId> = None;
        // A string where the program makes `String` objects, whose word its
        // header decides.
        let mut wrapped: Option<BlockId> = None;
        for m in &members {
            let Some((_, t)) = self.a.slot_of(of, m) else { continue };
            let b = self.fresh();
            arms.push((Const::Int(i64::from(t)), b));
            if *m == Ty::Described {
                described = Some(b);
            } else if *m == Ty::Str && self.a.string_objects {
                wrapped = Some(b);
            } else {
                blocks.push((b, type_of_name(m)));
            }
        }
        // Every tag in the cell was written by a widening into this sum, so
        // the default is unreachable; it answers `"object"` rather than
        // trapping, which is what an unreachable arm has to do to stay well
        // formed.
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: tag, arms, default });
        for (b, word) in blocks {
            self.start(b);
            let i = self.intern(word);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Str(i))),
            ));
            self.terminate(Term::Goto(join));
        }
        if let Some(b) = wrapped {
            self.start(b);
            let s = self.sum_get(of, &Ty::Str, v.clone());
            let s = self.into_temp(s, Ty::Str, Repr::F64);
            let word = self.string_type_word(s);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(word)));
            self.terminate(Term::Goto(join));
        }
        if let Some(b) = described {
            self.start(b);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::DescWord(v)));
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        let i = self.intern("object");
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Str(i))),
        ));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64))
    }

    /// `&&`, `||` and `??` short-circuit, so each side lands in its own block
    /// and the result is a local both sides write.
    ///
    /// `??` is not `||`. It tests only for null and undefined, so `0 ?? 7` is
    /// 0 and `"" ?? "x"` is the empty string. That also means the left operand
    /// has to be evaluated at its own type rather than at the result type: the
    /// whole point of the test is that the left is the wider one.
    fn logical(&mut self, l: &'a LogicalExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // The side a runtime check cannot reach is not built, because the
        // loader never read what it imports and the checker never typed it.
        // All three ask `Graph::fold_bool`, so a side cannot be alive for one
        // of them and dead for another.
        if let Some(decided) = self.graph.fold_bool(self.file, &l.left) {
            match l.operator {
                LogicalOperator::And if decided => return self.expr(&l.right),
                LogicalOperator::Or if !decided => return self.expr(&l.right),
                LogicalOperator::Coalesce => {}
                // The left is the answer, and where the analysis read it
                // as a value it is that value: `globalThis.process || { env }`
                // is the module, `process.platform || ""` the string.
                _ if self.node_ty_opt(node_id_of_logical(l)).is_some_and(|ty| !ty.is_bool()) => {
                    return self.expr(&l.left);
                }
                _ => {
                    return Ok((
                        RValue::Use(Operand::Const(Const::Bool(decided))),
                        Ty::Bool,
                        Repr::Int,
                    ))
                }
            }
        }
        let node = node_id_of_logical(l);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        if l.operator == LogicalOperator::And
            && self.a.folded_tests.get(&(self.scope, l.left.node_id())) == Some(&false)
        {
            let (lrv, lt, lr) = self.expr(&l.left)?;
            let lv = self.materialise(lrv, lt.clone(), lr);
            return Ok(self.convert(RValue::Use(lv), lt, lr, &ty, repr));
        }
        if l.operator == LogicalOperator::Coalesce
            && let Some(result) = self.lookup_or(&l.left, &l.right, &ty, repr)?
        {
            return Ok(result);
        }
        let out = self.temp(ty.clone(), repr);

        let rhs = self.fresh();
        let take_left = self.fresh();
        let join = self.fresh();

        if l.operator == LogicalOperator::Coalesce {
            let (lrv, lt, lr) = self.expr(&l.left)?;
            let lv = self.materialise(lrv, lt.clone(), lr);
            let cond = self.is_nullish(lv.clone(), &lt);
            self.terminate(Term::If { cond, then: rhs, else_: take_left });

            self.start(take_left);
            // The left is the wider type, so keeping it means narrowing out of
            // the option, which for a number reads the box. A representation
            // change alone would store the pointer.
            let (kept, _, _) = self.convert(RValue::Use(lv), lt, lr, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), kept));
            self.terminate(Term::Goto(join));
        } else {
            // The left is tested as what it is and converted only on the
            // branch that keeps it. Converting first tests the conversion: an
            // empty string widened into a union is a cell, and a cell is
            // truthy, so `s && ...` took the wrong branch for `""`.
            let (lrv, lt, lr) = self.expr(&l.left)?;
            let lv = self.materialise(lrv, lt.clone(), lr);
            let cond = self.truthy(lv.clone(), &lt);
            match l.operator {
                LogicalOperator::And => {
                    self.terminate(Term::If { cond, then: rhs, else_: take_left })
                }
                _ => self.terminate(Term::If { cond, then: take_left, else_: rhs }),
            }
            self.start(take_left);
            // A left whose type rules out the half this branch keeps, `t &&
            // "y"` under `t: true`, left the result type without it, so the
            // branch is one no run takes and there is nothing to convert.
            let checked = self.node_ty_opt(node_id_of(&l.left)).unwrap_or_else(|| lt.clone());
            // An object is never falsy, so the left `&&` keeps when it may be
            // absent is the absence and is converted as one: `o && o.k` with
            // a number on the right answers `undefined` as a number's word,
            // which converting the object's type had no rule for.
            let falsy = match &lt {
                Ty::Opt(held, n)
                    if l.operator == LogicalOperator::And
                        && is_always_truthy(self.a, held.inner()) =>
                {
                    Some(if n.null { Ty::Null.opt_with(*n) } else { Ty::Undef })
                }
                _ => None,
            };
            // A primitive result of another kind than a primitive left is one
            // infer built without the left, having proved the branch that
            // keeps it never runs: `"" || 5` is a number. An object may still
            // be read at another object's type, so only primitives say so.
            let excluded = matches!(
                (crate::ty::value_kind(&ty), crate::ty::value_kind(lt.inner())),
                (Some(r), Some(l)) if r != l && r <= 5 && l <= 5
            );
            // A `false` the result has no place for: `(full && m.get(k)) ||
            // other` is typed by what `||` keeps of it, which is never the
            // `false`, so the branch answers the absence the result does have
            // and the `||` around it goes on to its right as it would have.
            let dropped = l.operator == LogicalOperator::And
                && lt.is_bool()
                && !lt.is_opt()
                && !matches!(ty.inner(), Ty::Bool | Ty::BoolLit(_) | Ty::Sum(_) | Ty::Unknown);
            let kept = if let Some(absent) = falsy {
                self.convert(RValue::Use(lv), absent, lr, &ty, repr).0
            } else if dropped {
                RValue::Use(zero_of(&ty, repr))
            } else if !excluded && literal_can_be(&checked, l.operator != LogicalOperator::And) {
                self.convert(RValue::Use(lv), lt, lr, &ty, repr).0
            } else {
                RValue::Use(zero_of(&ty, repr))
            };
            self.emit(StmtKind::Assign(Place::Local(out), kept));
            self.terminate(Term::Goto(join));
        }

        self.start(rhs);
        let (rrv, _, _) = self.expr_as(&l.right, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), rrv));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// A read of a binding a downcast made, which `Analysis::deferred_bindings`
    /// names: a field the base declares is read off whatever the value is, as
    /// node reads it, and anything else is where the assertion is tested.
    fn deferred_cast_read(&mut self, node: NodeId, rv: RValue, ty: Ty, repr: Repr, base: &str, class: &str) -> R<(RValue, Ty, Repr)> {
        let value = self.materialise(rv, ty.clone(), repr);
        let base_field = match self.read_after(node) {
            Some(ReadAfter::Name(name)) => {
                let mut cur = Some(base.to_string());
                let mut found = false;
                while let Some(k) = cur {
                    let Some(info) = self.a.classes.get(&k) else { break };
                    if info.fields.iter().any(|f| f.name == name) {
                        found = true;
                        break;
                    }
                    cur = info.base.clone();
                }
                found && !self.written_through(node)
            }
            _ => false,
        };
        if !base_field {
            let held = self.into_temp(
                RValue::IsInstance { value: value.clone(), base: base.to_string(), class: class.to_string() },
                Ty::Bool,
                Repr::Int,
            );
            let (good, bad) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: held, then: good, else_: bad });
            self.start(bad);
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(good);
        }
        Ok((RValue::Use(value), ty, repr))
    }

    /// `x!`, or a read the check stage proves present through a value held as
    /// one that may be absent (`Analysis::implied_present`): the value is
    /// looked at where node would throw.
    fn asserted_present(&mut self, node: NodeId, want: Ty, rv: RValue, ty: Ty, repr: Repr) -> R<(RValue, Ty, Repr)> {
        let wr = self.node_repr(node);
        // The assertion is where the value is looked at. Nothing here
        // can prove it, and erasing it left the null to be read as a
        // value: `cache["missing"]!.length` answered `0` where node
        // throws a `TypeError`, and a pointer payload walked it.
        //
        // A payload that is not a pointer is tested only where a read
        // follows, which is where node throws: `n!.toFixed()` on an
        // absent number is the read's `TypeError`, and `n! + 1` is
        // `NaN`, which is what the absent number converts to.
        // An optional number is boxed in a double whatever the repr the
        // present one would have had.
        let repr = if ty.is_opt() && !ty.inner().is_ptr() { Repr::F64 } else { repr };
        let read = self.read_after(node);
        if ty.is_opt() && !want.is_opt() && (ty.inner().is_ptr() || read.is_some()) {
            let o = self.materialise(rv, ty.clone(), repr);
            self.assert_present_reading(o.clone(), &ty, read)?;
            // A pointer is its own payload once it is known to be
            // there, and so is a number, whose box is the double
            // itself; anything else is read out of its box by `convert`.
            let from = if ty.inner().is_ptr() || ty.inner().is_num() { ty.inner().clone() } else { ty.clone() };
            return Ok(self.convert(RValue::Use(o), from, repr, &want, wr));
        }
        Ok(self.convert(rv, ty, repr, &want, wr))
    }

    /// True when a value is null or undefined. `undefined` is the null pointer
    /// and `null` is a distinct singleton address, so a type that can be either
    /// has to be tested against both.
    pub(in crate::build) fn is_nullish(&mut self, o: Operand, ty: &Ty) -> Operand {
        self.is_absent(o, ty, crate::ty::Nullish { null: true, undef: true })
    }

    pub(in crate::build) fn is_undefined(&mut self, o: Operand, ty: &Ty) -> Operand {
        self.is_absent(o, ty, crate::ty::Nullish::UNDEF)
    }

    fn is_absent(&mut self, o: Operand, ty: &Ty, requested: crate::ty::Nullish) -> Operand {
        let js = self.graph.unit(self.file).program.source_type.is_javascript();
        let nullish = match ty {
            Ty::Any | Ty::Unknown | Ty::Null | Ty::Undef | Ty::Void => Some(crate::ty::Nullish { null: true, undef: true }),
            Ty::Sum(_) => self.a.tagged_members(ty).map(|members| crate::ty::Nullish {
                null: js || members.contains(&Ty::Null),
                undef: true,
            }),
            _ => ty.nullish(),
        };
        let Some(mut n) = nullish else {
            // A pointer-typed value may be `undefined` or `null` at runtime
            // even when declared non-optional (`declare` / `!` class fields
            // read before initialisation such as `FiberImpl.setContext`'s
            // `this.cache?.scheduler` / `previous !== undefined`, unchecked
            // array reads, or `.mjs` paired with `strictNullChecks: false`).
            if ty.is_ptr() && !matches!(ty, Ty::Module(_)) {
                return self.nullish_test(o, requested);
            }
            // Nothing about this type can be nullish, so the test is constant.
            return Operand::Const(Const::Bool(false));
        };
        // A pointer that may be `null` may still be `undefined` where the
        // type says it cannot: a record read at a key it has not got answers
        // it, `matchers[method] || matchers[ALL]` over a record of
        // `Matcher | null` being the shape. A test of both asks for both.
        if requested.null && requested.undef && matches!(ty, Ty::Opt(inner, _) if inner.is_ptr() || crate::ty::opt_boxed(inner)) {
            if n.null || js {
                n.undef = true;
            }
            if js {
                n.null = true;
            }
        }
        // Similarly, in JS units a pointer typed `T | undefined` may still hold
        // `null` at runtime (or vice versa).
        if js && matches!(ty, Ty::Opt(inner, _) if inner.is_ptr()) {
            n.null = true;
            n.undef = true;
        }
        let test = self.nullish_test(o.clone(), crate::ty::Nullish { null: n.null && requested.null, undef: n.undef && requested.undef });
        if requested.undef
            && matches!(ty.inner(), Ty::Sum(_))
            && let Some((_, t)) = self.a.slot_of(ty.inner(), &Ty::Undef)
            && t != 0
        {
            let tag = self.into_temp(RValue::SumTag(o), Ty::Num, Repr::Int);
            let is_undef_tag = self.into_temp(
                RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(t)))),
                Ty::Bool,
                Repr::Int,
            );
            return self.into_temp(RValue::Binary(BinOp::BitOr, test, is_undef_tag), Ty::Bool, Repr::Int);
        }
        test
    }

    /// The check behind `x!`, where the assertion is written. Both `null`
    /// and `undefined` fail it, each with node's message for reading
    /// through it.
    pub(in crate::build) fn assert_present(&mut self, o: Operand, ty: &Ty) {
        // Nothing reads through this one, so there is no key to evaluate and
        // no error to answer.
        let _ = self.assert_present_reading(o, ty, None);
    }

    /// The assertion, and where a read follows it the property node's
    /// `TypeError` names. A computed key is evaluated on the failing path
    /// only, before the throw, as node evaluates it; the path that goes on
    /// evaluates it in the read, so either way it runs once.
    pub(in crate::build) fn assert_present_reading(
        &mut self,
        o: Operand,
        ty: &Ty,
        read: Option<ReadAfter<'a>>,
    ) -> R<()> {
        let missing = self.is_nullish(o.clone(), ty);
        let ok = self.fresh();
        let gone = self.fresh();
        self.terminate(Term::If { cond: missing, then: gone, else_: ok });
        self.start(gone);
        let is_null = self.into_temp(
            RValue::Binary(BinOp::Eq, o, Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        let key = match read {
            None => None,
            Some(ReadAfter::Name(name)) => {
                let s = self.intern(&name);
                Some(Operand::Const(Const::Str(s)))
            }
            Some(ReadAfter::Key(key)) => {
                let (rv, kt, kr) = self.expr(key)?;
                let k = self.materialise(rv, kt.clone(), kr);
                Some(self.to_string_op(k, &kt, kr, key.span())?)
            }
        };
        let call = match key {
            Some(k) => self.rt_call("ts_null_read", vec![is_null, k], Ty::Void, Repr::Int),
            None => self.rt_call("ts_null_assert", vec![is_null], Ty::Void, Repr::Int),
        };
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
        self.start(ok);
        Ok(())
    }

    /// `this` in a method called with no receiver, which is `undefined`: a
    /// read or a write through it throws node's `TypeError` naming the
    /// property, and the code after it is never reached.
    fn detached_this(&mut self, t: &'a ThisExpression) -> R<(RValue, Ty, Repr)> {
        let node = t.node_id();
        let Some(read) = self.read_after(node) else {
            let call = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            let after = self.fresh();
            self.start(after);
            let Some(l) = self.this_local else {
                return err(self.file, t.span, "`this` outside a method");
            };
            let ty = self.body.ty_of(l).clone();
            return Ok((RValue::Use(Operand::Copy(Place::Local(l))), ty, Repr::F64));
        };
        let writing = self.written_through(node);
        let key = match read {
            ReadAfter::Name(name) => Operand::Const(Const::Str(self.intern(&name))),
            ReadAfter::Key(key) => {
                let (rv, kt, kr) = self.expr(key)?;
                let k = self.materialise(rv, kt.clone(), kr);
                self.to_string_op(k, &kt, kr, key.span())?
            }
        };
        let helper = if writing { "ts_null_write" } else { "ts_null_read" };
        let call = self.rt_call(helper, vec![Operand::Const(Const::Int(0)), key], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
        let after = self.fresh();
        self.start(after);
        // What follows is never reached, and is built over the receiver's
        // local so a write through it still has a place to name.
        let Some(l) = self.this_local else {
            return err(self.file, t.span, "`this` outside a method");
        };
        let ty = self.body.ty_of(l).clone();
        Ok((RValue::Use(Operand::Copy(Place::Local(l))), ty, Repr::F64))
    }

    /// What a method read as a value is refused for, where its body does
    /// something with `this` its `.detached` variant cannot reproduce.
    pub(in crate::build) fn detached_refusal(file: FileId, span: Span, what: &str) -> Error {
        Error::new(
            file,
            span,
            format!(
                "a method read as a value whose body uses {what} is not built: called with no \
                 receiver, `this` there is `undefined`"
            ),
        )
    }

    /// `this.x = v` in a method called with no receiver. node evaluates the
    /// key and the value before the write finds nothing to write to, so both
    /// run and then the `TypeError` is thrown naming what was being set.
    pub(in crate::build) fn detached_write(&mut self, a: &'a AssignmentExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        if !self.detached || a.operator != AssignmentOperator::Assign {
            return Ok(None);
        }
        let (object, target) = match &a.left {
            AssignmentTarget::StaticMemberExpression(m) => (&m.object, ReadAfter::Name(m.property.name.to_string())),
            AssignmentTarget::PrivateFieldExpression(m) => (&m.object, ReadAfter::Name(format!("#{}", m.field.name))),
            AssignmentTarget::ComputedMemberExpression(m) => (&m.object, match &m.expression {
                Expression::StringLiteral(s) => ReadAfter::Name(s.value.to_string()),
                key => ReadAfter::Key(key),
            }),
            _ => return Ok(None),
        };
        if !matches!(object.without_parentheses(), Expression::ThisExpression(_)) {
            return Ok(None);
        }
        let key = match target {
            ReadAfter::Name(name) => Operand::Const(Const::Str(self.intern(&name))),
            ReadAfter::Key(key) => {
                let (rv, kt, kr) = self.expr(key)?;
                let k = self.materialise(rv, kt.clone(), kr);
                self.to_string_op(k, &kt, kr, key.span())?
            }
        };
        let (rv, t, r) = self.expr(&a.right)?;
        self.into_temp(rv, t, r);
        let call = self.rt_call("ts_null_write", vec![Operand::Const(Const::Int(0)), key], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
        let after = self.fresh();
        self.start(after);
        Ok(Some((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)))
    }

    /// `"k" in x` where `x` holds a described box: true for a class or layout
    /// it may hold that declares `k`, asked of the id the box carries, and for
    /// a property attached to an error only where something set it.
    /// Outlined into `ts.desc.has_field.<N>` and deferred until proven live.
    fn described_has_field(&mut self, subject: &Operand, of: &Ty, name: &str, out: LocalId, _span: Span) -> R<()> {
        let key = (name.to_string(), of.clone());
        let helper = if let Some(existing) = self.desc_has_field_helpers.get(&key) {
            existing.clone()
        } else {
            let helper = format!("ts.desc.has_field.{}", self.desc_has_field_helpers.len());
            self.desc_has_field_helpers.insert(key, helper.clone());
            if self.defer_witnesses {
                self.defer_helper(DeferredHelper::DescHasField {
                    name: helper.clone(),
                    prop: name.to_string(),
                    of: of.clone(),
                });
            } else {
                let body = self.build_desc_has_field_body(&helper, name, of)?;
                self.extra.push(body);
            }
            helper
        };
        let call = self.user_call(helper, vec![subject.clone()], Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), call));
        Ok(())
    }

    pub(in crate::build) fn build_desc_has_field_body(
        &mut self,
        helper_name: &str,
        prop: &str,
        of: &Ty,
    ) -> R<Body> {
        let saved = self.swap_out();
        self.body = Body::new(helper_name.to_string(), (Ty::Bool, Repr::Int));
        self.body.small = true;
        let subject_l = self.body.new_local(of.clone(), Repr::F64, None);
        self.body.params.push(subject_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let subject = Operand::Copy(Place::Local(subject_l));
            let out = self.temp(Ty::Bool, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
            let join = self.fresh();
            self.desc_switch(
                &subject,
                None,
                join,
                |b, t| match t {
                    Ty::Shape(i) => {
                        b.a.member_has_field(t, prop)
                            || crate::infer::shape_rest_slot(b.a, *i).is_some()
                    }
                    Ty::Class(c) => {
                        b.a.member_has_field(t, prop)
                            || b.class_proto_member(c, prop)
                            || b.a.error_stack(c, prop)
                            || crate::infer::class_rest_slot(b.a, c).is_some()
                            || b.a.classes.get(c.as_str()).is_some_and(|ci| ci.instance_proto.is_some())
                    }
                    _ => false,
                },
                |b, object, holder| {
                    let found = if b.a.member_has_field(holder, prop)
                        || matches!(
                            holder,
                            Ty::Class(c) if b.class_proto_member(c, prop) || b.a.error_stack(c, prop)
                        )
                    {
                        if matches!(holder, Ty::Class(c) if b.a.attached_error_property(c, prop)) {
                            let Some((rv, t, r)) = b.named_field_value(&object, holder, prop, Span::default())? else {
                                return err(b.file, Span::default(), "an error's attached property has no slot");
                            };
                            let (boxed, bt, br) = b.convert(rv, t, r, &Ty::Unknown, Repr::F64);
                            let boxed = b.materialise(boxed, bt, br);
                            b.into_temp(
                                RValue::Binary(BinOp::Ne, boxed, Operand::Const(Const::Undef)),
                                Ty::Bool,
                                Repr::Int,
                            )
                        } else {
                            Operand::Const(Const::Bool(true))
                        }
                    } else {
                        let key = Operand::Const(Const::Str(b.intern(prop)));
                        match holder {
                            Ty::Shape(shape) => b.rest_entry(&object, *shape, key)?,
                            Ty::Class(class) => b.class_dynamic_has(&object, class, key)?,
                            _ => Operand::Const(Const::Bool(false)),
                        }
                    };
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(found)));
                    Ok(())
                },
            )?;
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Whether the member read at `node`'s parent is the target of a plain
    /// `=`, which node reports as setting rather than reading.
    fn written_through(&self, node: NodeId) -> bool {
        let base = self.graph.unit(self.file).node_base;
        let local = |id: NodeId| NodeId::from_usize(id.index() - base);
        let nodes = self.sem().nodes();
        let mut above = nodes.ancestor_kinds(local(node))
            .skip_while(|kind| matches!(kind, oxc_ast::AstKind::ParenthesizedExpression(_)));
        let (Some(parent), Some(above)) = (above.next(), above.next()) else { return false };
        let member = parent.span();
        matches!(above, oxc_ast::AstKind::AssignmentExpression(a)
            if a.operator == oxc_syntax::operator::AssignmentOperator::Assign && a.left.span() == member)
    }

    /// Whether `import.meta.url` at `node` is the base a file is named
    /// against, `new URL("./w.ts", import.meta.url)`: a file the program
    /// names that way is one it ships with, which the loader resolved against
    /// the source, so the base is the source's even in the entry.
    pub(in crate::build) fn resolves_beside(&self, node: NodeId) -> bool {
        let base = self.graph.unit(self.file).node_base;
        let local = |id: NodeId| NodeId::from_usize(id.index() - base);
        let nodes = self.sem().nodes();
        let mut child = node;
        let mut parent = nodes.parent_node(local(node));
        while let oxc_ast::AstKind::ParenthesizedExpression(p) = parent.kind() {
            child = p.node_id();
            parent = nodes.parent_node(local(child));
        }
        let oxc_ast::AstKind::NewExpression(n) = parent.kind() else { return false };
        matches!(&n.callee, Expression::Identifier(id) if id.name == "URL")
            && n.arguments.get(1).and_then(|a| a.as_expression()).is_some_and(|e| e.node_id() == child)
            && n.arguments.first().and_then(|a| a.as_expression())
                .is_some_and(|e| matches!(e.without_parentheses(), Expression::StringLiteral(_) | Expression::TemplateLiteral(_)))
    }

    /// What reads through the `!` at `node`: `x!.p`, `x!["p"]`, `x![k]` or
    /// `x!.#p`, found from the tree above it, parentheses passed over.
    fn read_after(&self, node: NodeId) -> Option<ReadAfter<'a>> {
        let base = self.graph.unit(self.file).node_base;
        let local = |id: NodeId| NodeId::from_usize(id.index() - base);
        let nodes = self.sem().nodes();
        let mut child = node;
        let mut parent = nodes.parent_node(local(node));
        while let oxc_ast::AstKind::ParenthesizedExpression(p) = parent.kind() {
            child = p.node_id();
            parent = nodes.parent_node(local(child));
        }
        let object_is = |object: &Expression<'_>| object.without_parentheses().node_id() == node || object.node_id() == child;
        match parent.kind() {
            oxc_ast::AstKind::StaticMemberExpression(m) if object_is(&m.object) => Some(ReadAfter::Name(m.property.name.to_string())),
            oxc_ast::AstKind::PrivateFieldExpression(m) if object_is(&m.object) => Some(ReadAfter::Name(format!("#{}", m.field.name))),
            oxc_ast::AstKind::ComputedMemberExpression(m) if object_is(&m.object) => Some(match &m.expression {
                Expression::StringLiteral(s) => ReadAfter::Name(s.value.to_string()),
                key => ReadAfter::Key(key),
            }),
            _ => None,
        }
    }

    /// Test the requested runtime sentinels without interpreting a placeholder
    /// MIR type as proof that the value is absent.
    pub(in crate::build) fn nullish_test(&mut self, o: Operand, n: crate::ty::Nullish) -> Operand {
        let undef = if n.undef {
            Some(self.into_temp(
                RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            ))
        } else {
            None
        };
        let null = if n.null {
            Some(self.into_temp(
                RValue::Binary(BinOp::Eq, o, Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            ))
        } else {
            None
        };
        match (undef, null) {
            (Some(u), Some(nl)) => {
                self.into_temp(RValue::Binary(BinOp::BitOr, u, nl), Ty::Bool, Repr::Int)
            }
            (Some(u), None) => u,
            (None, Some(nl)) => nl,
            (None, None) => Operand::Const(Const::Bool(false)),
        }
    }

    /// `delete o[k]`: an entry out of a record, or whichever of a few declared
    /// properties a key naming them names.
    fn delete_computed(&mut self, (o, ot, or_): (Operand, Ty, Repr), m: &'a ComputedMemberExpression<'a>) -> R<Operand> {
        if matches!(ot.inner(), Ty::Dict(_)) {
            let k = self.dict_key_of(&m.expression)?;
            let rv = self.dict_del_key(o, k, m.span)?;
            return Ok(self.into_temp(rv, Ty::Bool, Repr::Int));
        }
        if matches!(ot.inner(), Ty::Any | Ty::Unknown | Ty::Described)
            || (matches!(ot.inner(), Ty::Sum(_))
                && self.a.tagged_members(ot.inner()).is_some_and(|ms| crate::api::object::open_object(&ms)))
        {
            let (urv, ut, ur) = self.convert(RValue::Use(o), ot, or_, &Ty::Unknown, Repr::F64);
            let boxed = self.materialise(urv, ut, ur);
            let boxed = self.snapshot(
                boxed,
                &Ty::Unknown,
                Repr::F64,
                self.rest_impure(std::iter::once(Some(&m.expression))),
            );
            let k = self.dict_key_of(&m.expression)?;
            return self.unknown_delete_key(boxed, k, m.span);
        }
        if let Ty::Indexed { object, .. } = ot.peel_opt() {
            match object.inner().clone() {
                Ty::Iface(view) => {
                    let (krv, kt, kr) = self.expr(&m.expression)?;
                    let key_raw = self.materialise(krv, kt.clone(), kr);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    let rv = self.view_index_delete(o, view, key);
                    return Ok(self.into_temp(rv, Ty::Bool, Repr::Int));
                }
                Ty::Class(cname) if crate::infer::class_rest_slot(self.a, &cname).is_some() => {
                    let (krv, kt, kr) = self.expr(&m.expression)?;
                    let key_raw = self.materialise(krv, kt.clone(), kr);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    self.class_rest_delete(&o, &cname, key)?;
                    return Ok(Operand::Const(Const::Bool(true)));
                }
                Ty::Shape(si) if crate::infer::shape_rest_slot(self.a, si).is_some() => {
                    let (krv, kt, kr) = self.expr(&m.expression)?;
                    let key_raw = self.materialise(krv, kt.clone(), kr);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    self.rest_delete(&o, si, key)?;
                    return Ok(Operand::Const(Const::Bool(true)));
                }
                _ => {}
            }
        }
        if let Ty::Class(cname) = ot.inner().clone()
            && crate::infer::class_rest_slot(self.a, &cname).is_some()
        {
            let (krv, kt, kr) = self.expr(&m.expression)?;
            let key_raw = self.materialise(krv, kt.clone(), kr);
            let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
            self.class_rest_delete(&o, &cname, key)?;
            return Ok(Operand::Const(Const::Bool(true)));
        }
        if let Some(crate::infer::IndexKey::Set(names)) = self.a.index_plan(self.scope, m.expression.node_id()).cloned()
            && let Some(base) = o.local()
        {
            let (krv, kt, kr) = self.expr(&m.expression)?;
            let key = self.materialise(krv, kt.clone(), kr);
            let key = if kt.is_str() { key } else { self.to_string_op(key, &kt, kr, m.expression.span())? };
            let span = m.span;
            self.keyed_switch(&key, &names, &mut |b, name| {
                b.delete_named(Operand::Copy(Place::Local(base)), &ot, name, span)
            })?;
            return Ok(Operand::Const(Const::Bool(true)));
        }
        err(self.file, m.span, "`delete` is only defined on a declared property here")
    }

    /// `delete o.name` on a value: through its table where it is a view or
    /// a record, and the field itself where the layout is the value's own.
    fn delete_named(&mut self, o: Operand, ot: &Ty, name: &str, span: Span) -> R<()> {
        if matches!(ot.inner(), Ty::Iface(_) | Ty::Dict(_)) {
            return self.member_delete(o, ot, name);
        }
        if let Ty::Class(cname) = ot.inner()
            && self.a.classes.get(cname).is_some_and(|c| c.field(name).is_none())
            && crate::infer::class_rest_slot(self.a, cname).is_some()
        {
            let key = Operand::Const(Const::Str(self.intern(name)));
            return self.class_rest_delete(&o, cname, key);
        }
        let Some(local) = o.local() else {
            return err(self.file, span, "this `delete` target is not supported yet in the MIR builder");
        };
        let (place, fty, frepr) = self.field_place(local, ot, name, span)?;
        self.clear_property(place, &fty, frepr);
        Ok(())
    }

    /// A declared property deleted: `undefined` stored, which is what reading
    /// it answers afterwards, and its presence bit cleared, which is what
    /// makes `Object.keys` and the printer agree with node that it is gone
    /// rather than empty.
    pub(in crate::build) fn clear_property(&mut self, place: Place, fty: &Ty, frepr: Repr) {
        let cleared = place.clone();
        // A member its own layout says is always there has no `undefined`
        // to hold: the bit is what says it is gone, and what it held stays
        // until the value is released or the member is written again.
        if matches!(fty, Ty::Unknown | Ty::Any | Ty::Undef) || fty.nullish().is_some_and(|n| n.undef) {
            let undef = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, fty, frepr);
            self.emit(StmtKind::Assign(place, undef.0));
        }
        let Place::Field { base, index, owner } = &cleared else { return };
        let index = *index;
        let clear = |b: &mut Self, base: LocalId, owner: &FieldOwner| {
            let Some(first) = b.presence_of(owner) else { return };
            let at = first + index / 32;
            let bits = b.into_temp(
                RValue::Load(Place::Field { base, index: at, owner: owner.clone() }),
                Ty::Num,
                Repr::Int,
            );
            let mask = !(1i64 << (index % 32));
            let gone = b.into_temp(
                RValue::Binary(BinOp::BitAnd, bits, Operand::Const(Const::Int(mask))),
                Ty::Num,
                Repr::Int,
            );
            b.emit(StmtKind::Assign(Place::Field { base, index: at, owner: owner.clone() }, RValue::Use(gone)));
        };
        // The bit is where the layout the value was made at keeps it, which
        // for a wider one held in this slot is not where this layout does.
        match owner {
            FieldOwner::Shape(shape) => {
                let held = Operand::Copy(Place::Local(*base));
                let walked = self.each_widened(&held, *shape, |b, at, layout| {
                    if let Some(local) = at.local() {
                        clear(b, local, &FieldOwner::Shape(layout));
                    }
                    Ok(())
                });
                if let Err(error) = walked {
                    self.record(error);
                }
            }
            other => clear(self, *base, other),
        }
    }

    /// A tagged value holding a promise among its members, as a promise of
    /// `promise`'s value: the promise member through its value view and each
    /// other member as a promise already settled with it.
    fn promise_of_members(&mut self, value: Operand, source: &Ty, promise: &Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let promise = promise.clone();
        self.dispatch_members(value, source, promise.clone(), Repr::F64, span, |b, member_value, member| {
            if matches!(member, Ty::Promise(_)) {
                return Ok((RValue::Use(member_value), member, Repr::F64));
            }
            let rv = b.resolved_promise(member_value, member, Repr::F64, promise.clone(), Repr::F64);
            Ok((rv, promise.clone(), Repr::F64))
        })
    }

    pub(in crate::build) fn truthy(&mut self, o: Operand, ty: &Ty) -> Operand {
        if ty.is_bool() {
            return o;
        }
        // Neither is ever truthy, and neither can be tested for it: `null` is
        // a singleton whose address is not the null pointer, so comparing it
        // against `undefined` answered that it was there.
        if matches!(ty.inner(), Ty::Null | Ty::Undef | Ty::Void | Ty::Never) {
            return Operand::Const(Const::Bool(false));
        }
        // An empty string is falsy even though its pointer is not null, so the
        // test is on the length rather than on the reference. A string that
        // may be absent is the same test: `ts_str_u16_len` answers zero for
        // one that is not there, and absent and empty are both falsy.
        if matches!(ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            let len = self.rt_call("ts_str_u16_len", vec![o], Ty::Num, Repr::Int);
            let len = self.materialise(len, Ty::Num, Repr::Int);
            return self.into_temp(
                RValue::Binary(BinOp::Ne, len, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
        }
        // A module is an object, and the word that holds one is empty.
        if let Ty::Module(_) = ty {
            return Operand::Const(Const::Bool(true));
        }
        // A tagged value is whichever member the tag says, and each is asked
        // its own question. Comparing the word against the null pointer
        // instead made `false`, `0` and `""` truthy inside a union, which is
        // the answer JavaScript gives for none of them.
        if matches!(ty.inner(), Ty::Sum(_) | Ty::Unknown) {
            return self.tagged_truthy(o, ty);
        }
        // An absence that is boxed is an allocation rather than the value, so
        // the same comparison would answer for the box: a `boolean | undefined`
        // holding `false` is a pointer that is not null, and every one of them
        // was true.
        if ty.is_opt() && crate::ty::opt_boxed(ty.inner()) {
            let held = ty.inner().clone();
            let out = self.temp(Ty::Bool, Repr::Int);
            let join = self.fresh();
            let absent = self.is_nullish(o.clone(), ty);
            let gone = self.fresh();
            let here = self.fresh();
            self.terminate(Term::If { cond: absent, then: gone, else_: here });
            self.start(gone);
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Bool(false))),
            ));
            self.terminate(Term::Goto(join));
            self.start(here);
            let hr = if held.is_bool() { Repr::Int } else { Repr::F64 };
            let inner = self.into_temp(RValue::Unbox(o, held.clone()), held.clone(), hr);
            let t = self.truthy(inner, &held);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(t)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Operand::Copy(Place::Local(out));
        }
        // A `number` that may be absent is a double with two spare NaN
        // payloads standing for the absence rather than a box, so it is asked
        // exactly what a `number` is asked and nothing more: both payloads are
        // NaNs, NaN is falsy, and so absent, zero and NaN come out false
        // together. Comparing it against the absent payload the way a pointer
        // is compared against null made `0` and `NaN` truthy, which is the
        // answer JavaScript gives for neither, and `if (a[i])` over a number
        // array is the shape that finds it.
        // A `number | undefined` is a double whatever representation a plain
        // `number` was given, the two payloads being NaNs, so the width comes
        // from the type here rather than from what was selected for the local.
        // A pointer that may be absent is absent under either sentinel its
        // type admits. `null` is a singleton with an address of its own, so
        // the comparison against `undefined` below made a `T[] | null`
        // holding `null` truthy.
        if let Ty::Opt(held, _) = ty
            && !held.is_num()
        {
            let check_ty = if held.is_ptr() {
                held.as_ref().clone().opt_with(crate::ty::Nullish::BOTH)
            } else {
                ty.clone()
            };
            let absent = self.is_nullish(o, &check_ty);
            return self.into_temp(RValue::Unary(UnOp::Not, absent), Ty::Bool, Repr::Int);
        }
        let opt_num = ty.is_opt() && ty.inner().is_num();
        let num = ty.is_num() || opt_num;
        if ty.is_ptr() && !num {
            let absent = self.is_nullish(o, &ty.clone().opt_with(crate::ty::Nullish::BOTH));
            return self.into_temp(RValue::Unary(UnOp::Not, absent), Ty::Bool, Repr::Int);
        }
        let doubles = opt_num || self.operand_repr(&o) == Repr::F64;
        // Everything else compares against its own zero, which for a pointer is
        // null and for a number is the zero of whichever representation it is
        // held in.
        let zero = if (ty.is_ptr() || ty.is_opt()) && !num {
            Const::Undef
        } else if !doubles {
            Const::Int(0)
        } else {
            Const::F64(0)
        };
        let ne = self.into_temp(
            RValue::Binary(BinOp::Ne, o.clone(), Operand::Const(zero)),
            Ty::Bool,
            Repr::Int,
        );
        // `NaN` is falsy, and it is not equal to zero: an unordered compare
        // answers that it is there. Only a double can be one, and `x == x` is
        // the ordered test that rules it out. LLVM folds the pair back into
        // one `fcmp one`.
        if num && doubles {
            let ordered = self.into_temp(
                RValue::Binary(BinOp::Eq, o.clone(), o),
                Ty::Bool,
                Repr::Int,
            );
            return self.into_temp(
                RValue::Binary(BinOp::BitAnd, ne, ordered),
                Ty::Bool,
                Repr::Int,
            );
        }
        ne
    }

    /// Whether a tagged value is truthy, as the switch its release and
    /// `typeof` already are.
    ///
    /// Tag zero is `undefined` and `null` and neither is truthy, which is what
    /// the default arm answers; every other member is asked the question its
    /// own type asks. A member held as a pointer is an object and every object
    /// is truthy, so those arms need no read at all, which is what keeps this
    /// off the payload of a container that could not answer for one.
    fn tagged_truthy(&mut self, o: Operand, ty: &Ty) -> Operand {
        let of = ty.inner().clone();
        let members = self.a.tagged_members(&of).unwrap_or_default();
        let out = self.temp(Ty::Bool, Repr::Int);
        let done = self.fresh();
        let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
        for m in &members {
            let Some((slot, t)) = self.a.slot_of(&of, m) else { continue };
            if slot == crate::ty::SumSlot::Null || *m == Ty::Undef {
                continue;
            }
            let b = self.fresh();
            arms.push((Const::Int(i64::from(t)), b));
            plan.push((b, m.clone()));
        }
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: tag, arms, default });
        for (b, m) in plan {
            self.start(b);
            let v = if matches!(
                m,
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_)
            ) {
                // The cell holds all sixty-four bits whatever representation a
                // `number` has elsewhere in the program.
                let rv = self.sum_get(&of, &m, o.clone());
                let inner = self.into_temp(rv, m.clone(), Repr::F64);
                self.truthy(inner, &m)
            } else {
                Operand::Const(Const::Bool(true))
            };
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
            self.terminate(Term::Goto(done));
        }
        self.start(default);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Bool(false))),
        ));
        self.terminate(Term::Goto(done));
        self.start(done);
        Operand::Copy(Place::Local(out))
    }

    fn conditional(&mut self, c: &'a ConditionalExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // The arm a runtime check cannot reach is not built. All three of the
        // loader, the checker and this ask `Graph::fold_bool`, so an arm
        // cannot be alive for one of them and dead for another.
        if let Some(live) = self.graph.fold_bool(self.file, &c.test) {
            return self.expr(if live { &c.consequent } else { &c.alternate });
        }
        let node = node_id_of_cond(c);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);

        // The arms are a replacer's answer where the whole is; the test is not.
        let answering = std::mem::replace(&mut self.json_answering, false);
        let (trv, tt, tr) = self.expr_for_truthy(&c.test)?;
        let tv = self.materialise(trv, tt.clone(), tr);
        if let Some(&live) = self.a.folded_tests.get(&(self.scope, c.test.node_id())) {
            self.json_answering = answering;
            let live_arm = if live { &c.consequent } else { &c.alternate };
            return self.expr_as(live_arm, &ty, repr);
        }
        let out = self.temp(ty.clone(), repr);
        let cond = self.truthy(tv, &tt);
        let a = self.fresh();
        let b = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: a, else_: b });

        self.start(a);
        self.json_answering = answering;
        let (arv, _, _) = self.expr_as(&c.consequent, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), arv));
        self.terminate(Term::Goto(join));

        self.start(b);
        self.json_answering = answering;
        let (brv, _, _) = self.expr_as(&c.alternate, &ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), brv));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// Where a name written on the left of an assignment lives.
    ///
    /// A module-level binding is a global rather than a local of the function
    /// touching it, so the global table has to be asked first; a function's own
    /// binding is a local, and one a lambda captured is a cell. `n++` used to
    /// ask only about locals and answered "`n` is not in scope" for a
    /// module-level `let` that `n = n + 1` assigned to perfectly well. The two
    /// paths share this now, which is what stops them disagreeing again.
    pub(in crate::build) fn ident_place(&mut self, id: &IdentifierReference<'a>) -> R<(Place, Ty, Repr)> {
        let Some(sym) = self.sym_of_ref(id) else {
            // The bare half of a global the program declared, which is the same
            // slot `globalThis.x` names, only when no lexical binding shadows it.
            if let Some(g) = self.a.ext_globals.get(id.name.as_str()).cloned() {
                return Ok((Place::Global(g.slot), g.ty, g.repr));
            }
            return err(self.file, id.span, format!("`{}` is not a value", id.name));
        };
        if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
            return Ok((Place::Global(name), ty, repr));
        }
        let Some(&l) = self.vars.get(&sym) else {
            return err(
                self.file,
                id.span,
                format!("`{}` is not supported yet in the MIR builder", id.name),
            );
        };
        let ty = self.body.ty_of(l).clone();
        let repr = self.body.repr_of(l);
        let place =
            if self.body.locals[l as usize].boxed { Place::Cell(l) } else { Place::Local(l) };
        Ok((place, ty, repr))
    }

    /// `x++` and `--x`. The prefix form yields the new value and the postfix
    /// form the old, so the old one is kept in a temporary when it is wanted.
    fn update(&mut self, u: &'a UpdateExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // `o.n++` / `--o.n` on a `Ty::Sum` (e.g. `this._renderer.tick++` where
        // `_renderer` is `WebGLRenderer | WebGPURenderer | CanvasRenderer`).
        if let Upd::Member(m) = update_target(&u.argument)
            && let Some(Ty::Sum(_)) = self.node_ty_opt(m.object.node_id()).as_ref().map(Ty::inner)
        {
            let prop = m.property.name.as_str();
            let (orv, ot, or_) = self.expr(&m.object)?;
            let recv = self.materialise(orv, ot.clone(), or_);
            let want = self.node_ty(u.node_id());
            let wr = self.node_repr(u.node_id());
            let span = m.span;
            return self.dispatch_members(recv, ot.inner(), want.clone(), wr, span, |b, member_val, member| {
                let Some(base) = member_val.local() else {
                    return Ok((RValue::Use(zero_of(&want, wr)), want.clone(), wr));
                };
                if let Ok((place, fty, frepr)) = b.field_place(base, &member, prop, span) {
                    let old = b.into_temp(RValue::Load(place.clone()), fty.clone(), frepr);
                    let (old_v, next_v) = b.update_number(u, old, &fty, frepr, wr)?;
                    let (stored, _, _) = b.convert(RValue::Use(next_v.clone()), Ty::Num, wr, &fty, frepr);
                    b.store_into(&place, stored, &fty, frepr);
                    let res = if u.prefix { next_v } else { old_v };
                    return Ok(b.convert(RValue::Use(res), Ty::Num, wr, &want, wr));
                }
                Ok((RValue::Use(zero_of(&want, wr)), want.clone(), wr))
            });
        }
        // A field is a place the same way a name is, so `o.n++` is the same
        // three statements with the field's slot in front of them.
        // A data member of a witness has no place: it is read through the
        // getter and written through the setter, which is the same three
        // steps `this.n += 1` takes through them.
        let prop_target = match update_target(&u.argument) {
            Upd::Member(m) => Some((&m.object, m.span, Some(m.property.name.as_str()), None)),
            Upd::Index(m) => Some((&m.object, m.span, None, Some(&m.expression))),
            _ => None,
        };
        if let Some((object, span, static_prop, key_expr)) = prop_target
            && let Some(Ty::Iface(idx)) = self.node_ty_opt(object.node_id()).as_ref().map(Ty::inner)
        {
            let idx = *idx;
            let shape = self.a.shapes[idx as usize].clone();
            let (orv, ot, or_) = self.expr(object)?;
            let recv = self.materialise(orv, ot.clone(), or_);
            let impure = key_expr.is_some_and(|key| self.rest_impure(std::iter::once(Some(key))));
            let recv = self.snapshot(recv, &ot, or_, impure);
            let prop = match (static_prop, key_expr) {
                (Some(name), _) => name.to_string(),
                (_, Some(key)) => {
                    if let Some(name) = self.evaluated_index_key(key)? {
                        name
                    } else if let Some(name) = self.static_update_index_key(key) {
                        let (krv, kt, kr) = self.expr(key)?;
                        self.materialise(krv, kt, kr);
                        name
                    } else {
                        let set_names = match self.a.index_plan(self.scope, key.node_id()).cloned() {
                            Some(
                                crate::infer::IndexKey::Set(names)
                                | crate::infer::IndexKey::Fields(names),
                            ) => Some(names),
                            _ => match self.node_ty_opt(key.node_id()).as_ref().map(Ty::inner) {
                                Some(Ty::StrSet(names)) => Some(names.clone()),
                                _ => None,
                            },
                        };
                        if let Some(names) = set_names {
                            let (krv, kt, kr) = self.expr(key)?;
                            let key_op = self.materialise(krv, kt.clone(), kr);
                            let key_op = if kt.is_str() {
                                key_op
                            } else {
                                self.to_string_op(key_op, &kt, kr, key.span())?
                            };
                            let node = u.node_id();
                            let want = self.node_ty(node);
                            let wr = self.node_repr(node);
                            let result = self.temp(want.clone(), wr);
                            self.keyed_switch(&key_op, &names, &mut |b, name| {
                                let Some(index) = shape.fields.iter().position(|f| f.name == name) else {
                                    return err(b.file, span, format!("this object has no field `{name}`"));
                                };
                                let (rv, _, _) = b.update_iface_field(u, recv.clone(), idx, &shape, index)?;
                                b.emit(StmtKind::Assign(Place::Local(result), rv));
                                Ok(())
                            })?;
                            return Ok((RValue::Use(Operand::Copy(Place::Local(result))), want, wr));
                        }
                        return err(self.file, span, "this property operation needs a known key");
                    }
                }
                _ => unreachable!("a member has a written or computed name"),
            };
            let Some(index) = shape.fields.iter().position(|f| f.name == prop) else {
                return err(self.file, span, format!("this object has no field `{prop}`"));
            };
            return self.update_iface_field(u, recv, idx, &shape, index);
        }
        // A function's own property is in the store on the function, read
        // and written through it as `f.n += 1` is.
        if let Some((object, _, static_prop, key_expr)) = prop_target
            && let Some(Ty::Fn(sig)) = self.node_ty_opt(object.node_id()).map(|t| t.inner().clone())
            && crate::infer::class_constructed(&sig).is_none()
            && let Some(prop) = static_prop
                .map(str::to_string)
                .or_else(|| key_expr.and_then(|key| self.static_update_index_key(key)))
            && let Some(field) = sig.properties.and_then(|p| {
                self.a.shapes[p as usize].field(&prop).map(|(_, f)| f.clone())
            })
        {
            let (orv, ot, or_) = self.expr(object)?;
            let recv = self.materialise(orv, ot.clone(), or_);
            let impure = key_expr.is_some_and(|key| self.rest_impure(std::iter::once(Some(key))));
            let recv = self.snapshot(recv, &ot, or_, impure);
            if let Some(key) = key_expr {
                let (krv, kt, kr) = self.expr(key)?;
                self.materialise(krv, kt, kr);
            }
            let (rv, t, r) = self.function_property_get(recv.clone(), &prop, &field.ty, Repr::F64);
            let old = self.materialise(rv, t, r);
            let wr = self.node_repr(u.node_id());
            let (old, next) = self.update_number(u, old, &field.ty, r, wr)?;
            self.function_property_set(recv, &prop, RValue::Use(next.clone()), Ty::Num, wr);
            let result = if u.prefix { next } else { old };
            let node = u.node_id();
            let want = self.node_ty(node);
            return Ok(self.convert(RValue::Use(result), Ty::Num, wr, &want, wr));
        }
        // Through a setter, `c.n++` reads through the getter and hands the
        // setter what `c.n += 1` would.
        if let Upd::Member(m) = update_target(&u.argument)
            && let Some((result, wr)) = self.update_through_setter(u, m)?
        {
            return Ok((RValue::Use(result), Ty::Num, wr));
        }
        // `a.length++` truncates or extends the array as `a.length += 1` does.
        if let Upd::Member(m) = update_target(&u.argument)
            && m.property.name == "length"
            && matches!(self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone()), Some(Ty::Array(_)))
        {
            let (orv, ot, or_) = self.expr(&m.object)?;
            let array = self.materialise(orv, ot, or_);
            let len = self.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
            let wr = self.node_repr(u.node_id());
            let (old, next) = self.update_number(u, len, &Ty::Num, Repr::Int, wr)?;
            let (drv, dt, dr) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &Ty::Num, Repr::F64);
            let length = self.materialise(drv, dt, dr);
            let call = self.rt_call("ts_array_set_length", vec![array, length], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            let result = if u.prefix { next } else { old };
            return Ok((RValue::Use(result), Ty::Num, wr));
        }
        // `o[k]++` where `k` is one of a set of names: the same three steps in
        // a branch a name, as `o[k] += 1` takes them.
        if let Upd::Index(m) = update_target(&u.argument)
            && let Some(crate::infer::IndexKey::Set(names)) = self.a.index_plan(self.scope, m.expression.node_id()).cloned()
            && matches!(self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone()), Some(Ty::Shape(_) | Ty::Class(_)))
        {
            let (orv, ot, or_) = self.expr(&m.object)?;
            let recv = self.materialise(orv, ot.clone(), or_);
            let Some(base) = recv.local() else {
                return err(self.file, m.span, "this update target is not supported yet in the MIR builder");
            };
            let (krv, kt, kr) = self.expr(&m.expression)?;
            let key = self.materialise(krv, kt.clone(), kr);
            let key = if kt.is_str() { key } else { self.to_string_op(key, &kt, kr, m.expression.span())? };
            let wr = self.node_repr(u.node_id());
            let result = self.temp(Ty::Num, wr);
            let span = m.span;
            self.keyed_switch(&key, &names, &mut |b, name| {
                let (place, ty, repr) = b.field_place(base, &ot, name, span)?;
                let old = b.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                let (old, next) = b.update_number(u, old, &ty, repr, wr)?;
                let (stored, _, _) = b.convert(RValue::Use(next.clone()), Ty::Num, wr, &ty, repr);
                b.emit(StmtKind::Assign(place, stored));
                b.emit(StmtKind::Assign(Place::Local(result), RValue::Use(if u.prefix { next } else { old })));
                Ok(())
            })?;
            return Ok((RValue::Use(Operand::Copy(Place::Local(result))), Ty::Num, wr));
        }
        // Dynamic `any.prop++` or `any[k]++`: read through `property_getter`,
        // increment/decrement as number, write back through `unknown_member_write`.
        if let Upd::Member(m) = update_target(&u.argument)
            && self.a.any_writes.contains(&m.node_id())
        {
            let (orv, ot, or_) = self.expr(&m.object)?;
            let (orv, ot, or_) = self.convert(orv, ot, or_, &Ty::Unknown, Repr::F64);
            let recv = self.materialise(orv, ot, or_);
            let key = Operand::Const(Const::Str(self.intern(m.property.name.as_str())));
            let getter = self.property_getter(&Ty::Unknown)?;
            let old_rv = self.user_call(getter, vec![recv.clone(), key.clone(), Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
            let old_val = self.into_temp(old_rv, Ty::Unknown, Repr::F64);
            let wr = self.node_repr(u.node_id());
            let (old, next) = self.update_number(u, old_val, &Ty::Unknown, Repr::F64, wr)?;
            let (srv, st, sr) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &Ty::Unknown, Repr::F64);
            let stored = self.materialise(srv, st, sr);
            self.unknown_member_write(&recv, key, stored, u.span)?;
            let result = if u.prefix { next } else { old };
            return Ok((RValue::Use(result), Ty::Num, wr));
        }
        if let Upd::Index(m) = update_target(&u.argument)
            && self.a.any_writes.contains(&m.node_id())
        {
            let (orv, ot, or_) = self.expr(&m.object)?;
            let (orv, ot, or_) = self.convert(orv, ot, or_, &Ty::Unknown, Repr::F64);
            let recv = self.materialise(orv, ot, or_);
            let (krv, kt, kr) = self.expr(&m.expression)?;
            let key_raw = self.materialise(krv, kt.clone(), kr);
            let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
            let getter = self.property_getter(&Ty::Unknown)?;
            let old_rv = self.user_call(getter, vec![recv.clone(), key.clone(), Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
            let old_val = self.into_temp(old_rv, Ty::Unknown, Repr::F64);
            let wr = self.node_repr(u.node_id());
            let (old, next) = self.update_number(u, old_val, &Ty::Unknown, Repr::F64, wr)?;
            let (srv, st, sr) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &Ty::Unknown, Repr::F64);
            let stored = self.materialise(srv, st, sr);
            self.unknown_member_write(&recv, key, stored, u.span)?;
            let result = if u.prefix { next } else { old };
            return Ok((RValue::Use(result), Ty::Num, wr));
        }
        let (place, ty, repr) = match update_target(&u.argument) {
            Upd::Ident(id) => self.ident_place(id)?,
            Upd::Member(m) => self.member_place(m)?,
            // The same two places `x = v` and `x += v` write. They were missing
            // here and nowhere else, so `this.#n += 1` compiled and
            // `this.#n++` did not, which is one operator apart.
            Upd::Private(p) => self.private_place(p)?,
            Upd::Index(m) => {
                // A typed array is not a place the same way an array is: the
                // store is bounds-checked and dropped outside, and the read is
                // `undefined` there, so `b[9]++` is NaN and changes nothing.
                // That is the same three steps `b[9] += 1` takes.
                let obj = self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone());
                if let Some(Ty::TypedArray(prim)) = obj {
                    let op = if u.operator == oxc_syntax::operator::UpdateOperator::Increment {
                        BinOp::Add
                    } else {
                        BinOp::Sub
                    };
                    let (rv, t, r) = self.typed_index_rmw(m, prim, Some(op), None, !u.prefix)?;
                    let node = u.node_id();
                    let want = self.node_ty(node);
                    let wr = self.node_repr(node);
                    return Ok(self.convert(rv, t, r, &want, wr));
                }
                if let Some(Ty::Sum(sum_id)) = obj
                    && crate::ty::typed_array_union_elem(&self.a.sums[sum_id as usize].members) == Some(Ty::Num)
                {
                    let op = if u.operator == oxc_syntax::operator::UpdateOperator::Increment {
                        BinOp::Add
                    } else {
                        BinOp::Sub
                    };
                    let (rv, t, r) = self.typed_union_index_rmw(m, sum_id, Some(op), None, !u.prefix)?;
                    let node = u.node_id();
                    let want = self.node_ty(node);
                    let wr = self.node_repr(node);
                    return Ok(self.convert(rv, t, r, &want, wr));
                }
                if let Some(Ty::Dict(vty)) = obj {
                    let vty = (*vty).clone();
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let o = self.materialise(orv, ot, or_);
                    let (krv, kt, kr) = self.expr(&m.expression)?;
                    let key = self.materialise(krv, kt.clone(), kr);
                    let key = if kt.is_str() {
                        key
                    } else {
                        self.to_string_op(key, &kt, kr, m.expression.span())?
                    };
                    let read_ty = vty.clone().opt();
                    let old_rv = self.dict_get(o.clone(), key.clone(), &vty, read_ty.clone(), Repr::F64);
                    let old_val = self.into_temp(old_rv, read_ty.clone(), Repr::F64);
                    let wr = self.node_repr(u.node_id());
                    let (old, next) = self.update_number(u, old_val, &read_ty, Repr::F64, wr)?;
                    let (stored, _, _) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &vty, Repr::F64);
                    let val = self.materialise(stored, vty.clone(), Repr::F64);
                    self.dict_set_at(o, key, val, &vty);
                    let result = if u.prefix { next } else { old };
                    return Ok((RValue::Use(result), Ty::Num, wr));
                }
                self.index_place(m, m.node_id())?
            }
            Upd::Other => {
                return err(
                    self.file,
                    u.span,
                    "this update target is not supported yet in the MIR builder",
                )
            }
        };

        let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
        let wr = self.node_repr(u.node_id());
        let (old, next) = self.update_number(u, old, &ty, repr, wr)?;
        let (stored, _, _) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &ty, repr);
        self.emit(StmtKind::Assign(place, stored));
        let result = if u.prefix { next } else { old };
        Ok((RValue::Use(result), Ty::Num, wr))
    }

    /// `++` and `--` on a property a setter writes: the getter's answer, one
    /// more or less, handed to the setter. `None` where the property is a
    /// field, which the place-based path below writes.
    fn update_through_setter(
        &mut self,
        u: &'a UpdateExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
    ) -> R<Option<(Operand, Repr)>> {
        let prop = m.property.name.as_str();
        let wr = self.node_repr(u.node_id());
        if matches!(&m.object, Expression::Super(_)) {
            let (getter, setter) = self.super_accessors(m)?;
            let Some(g) = getter else {
                return err(self.file, u.span, format!("`super.{prop}` has no getter for this to read"));
            };
            let this = self.super_receiver(m)?;
            let rv = self.user_call(g.ll_name.clone(), vec![this.clone()], g.ret.clone(), g.ret_repr);
            let old = self.materialise(rv, g.ret.clone(), g.ret_repr);
            let (old, next) = self.update_number(u, old, &g.ret, g.ret_repr, wr)?;
            let want = setter.params.first().cloned().unwrap_or(Ty::Num);
            let pr = setter.param_repr.first().copied().unwrap_or(Repr::F64);
            let (srv, stt, sr) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &want, pr);
            let stored = self.materialise(srv, stt, sr);
            let rv = self.user_call(setter.ll_name, vec![this, stored], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(Some((if u.prefix { next } else { old }, wr)));
        }
        // A static that is not one place: a setter, or a field a class
        // below declares again.
        if let Some((c, exact)) = self.statics_class(&m.object)
            && !self.static_is_place(&c, prop, exact)
            && let Some((want, pr)) = self.static_store_type(&c, prop, exact)
            && self.a.static_target(&c, prop, false).is_some()
            && let Some(of) = self.statics_of(&m.object)?
            && let Some((rv, gt, gr)) = self.static_get(&of, prop, None, m.span)?
        {
            let old = self.materialise(rv, gt.clone(), gr);
            let (old, next) = self.update_number(u, old, &gt, gr, wr)?;
            let (srv, stt, sr) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &want, pr);
            let stored = self.materialise(srv, stt, sr);
            self.static_put(&of, prop, stored, (want, pr), m.span)?;
            return Ok(Some((if u.prefix { next } else { old }, wr)));
        }
        let Some(Ty::Class(cname)) = self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone()) else {
            return Ok(None);
        };
        let Some(st) = self.a.classes.get(&cname).and_then(|c| c.setters.get(prop)).cloned() else {
            return Ok(None);
        };
        let (orv, ot, or_) = self.expr(&m.object)?;
        let recv = self.materialise(orv, ot.clone(), or_);
        let (rv, gt, gr) = self.member_on((recv.clone(), ot, or_), prop, m.node_id(), m.span)?;
        let old = self.materialise(rv, gt.clone(), gr);
        let (old, next) = self.update_number(u, old, &gt, gr, wr)?;
        let want = st.params.first().cloned().unwrap_or(Ty::Num);
        let pr = st.param_repr.first().copied().unwrap_or(Repr::F64);
        let (srv, stt, sr) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &want, pr);
        let stored = self.materialise(srv, stt, sr);
        let member = crate::infer::VSlot::Set(prop.to_string());
        let rv = match self.virtual_slot(&cname, &member) {
            Some(slot) => self.call_with(
                Callee::Virtual { recv: recv.clone(), class: cname.clone(), slot },
                vec![recv, stored],
                Ty::Void,
                Repr::Int,
            ),
            None => {
                let sym = self.exact_impl(&cname, &member).unwrap_or_else(|| st.ll_name.clone());
                self.user_call(sym, vec![recv, stored], Ty::Void, Repr::Int)
            }
        };
        self.emit(StmtKind::Eval(rv));
        Ok(Some((if u.prefix { next } else { old }, wr)))
    }

    /// Updates operate on the numeric value, independently of how the target
    /// stores it. Keep both numeric results so prefix and postfix never expose
    /// a nullable storage box as a number.
    fn update_number(
        &mut self, u: &UpdateExpression<'a>, old: Operand, ty: &Ty,
        repr: Repr, want: Repr,
    ) -> R<(Operand, Operand)> {
        let (rv, nt, nr) = self.to_number_op(old, ty, repr, want, u.span)?;
        let old = self.materialise(rv, nt, nr);
        let one = match want {
            Repr::Int => Const::Int(1),
            Repr::F64 => Const::F64(1.0f64.to_bits()),
        };
        let op = if u.operator == oxc_syntax::operator::UpdateOperator::Increment {
            BinOp::Add
        } else {
            BinOp::Sub
        };
        let next = self.into_temp(
            RValue::Binary(op, old.clone(), Operand::Const(one)), Ty::Num, want,
        );
        Ok((old, next))
    }

    /// Resolve a statically known property name for a computed update target
    /// (`o[k]++`) without evaluating `key`.
    ///
    /// Consults `Analysis::index_plan` and `Analysis::key_name` first, then
    /// falls back to the key's inferred literal/unique-symbol type or literal
    /// syntax when `tc_simple_target` did not record an `IndexKey` (for example
    /// on `Ty::Iface` or `Ty::Fn`).
    fn static_update_index_key(&self, key: &'a Expression<'a>) -> Option<String> {
        if let Some(crate::infer::IndexKey::Named(name)) =
            self.a.index_plan(self.scope, key.node_id())
        {
            return Some(name.clone());
        }
        if let Some(name) = self.a.key_name(self.scope, key.node_id()) {
            return Some(name.to_string());
        }
        if let Some(ty) = self.node_ty_opt(key.node_id()) {
            match ty.inner() {
                Ty::StrLit(s) | Ty::UniqueSym(s) => return Some(s.clone()),
                Ty::NumSet(values) if values.len() == 1 => return Some(values[0].to_string()),
                _ => {}
            }
        }
        let inner = key.without_parentheses();
        if let Some(sym) = crate::infer::well_known_symbol_of(inner) {
            return Some(sym.to_string());
        }
        match inner {
            Expression::StringLiteral(s) => Some(s.value.as_str().to_string()),
            Expression::NumericLiteral(n) => Some(n.value.to_string()),
            Expression::CallExpression(c) => crate::infer::symbol_for_key(c),
            Expression::Identifier(id) => self
                .sym_of_ref(id)
                .filter(|s| self.a.var_mut.get(s) != Some(&true))
                .and_then(|s| self.a.const_str.get(&s).cloned()),
            _ => None,
        }
    }

    /// Read a witness data field through its getter, apply `++`/`--`, write
    /// the updated value through its setter, and return the prefix or postfix
    /// result converted to the update expression's type and representation.
    fn update_iface_field(
        &mut self,
        u: &UpdateExpression<'a>,
        recv: Operand,
        idx: u32,
        shape: &crate::infer::Shape,
        index: usize,
    ) -> R<(RValue, Ty, Repr)> {
        let field = &shape.fields[index];
        let rv = self.closure_call(
            Callee::Bound { witness: recv.clone(), view: idx, slot: shape.witness_get_slot(index) },
            Vec::new(),
            0,
            field.ty.clone(),
            Repr::F64,
        );
        let old = self.materialise(rv, field.ty.clone(), Repr::F64);
        let node = u.node_id();
        let wr = self.node_repr(node);
        let (old, next) = self.update_number(u, old, &field.ty, Repr::F64, wr)?;
        let (stored, st, sr) = self.convert(RValue::Use(next.clone()), Ty::Num, wr, &field.ty, Repr::F64);
        let stored = self.materialise(stored, st, sr);
        let store = self.closure_call(
            Callee::Bound { witness: recv, view: idx, slot: shape.witness_set_slot(index) },
            vec![stored],
            1,
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(store));
        let result = if u.prefix { next } else { old };
        let want = self.node_ty(node);
        Ok(self.convert(RValue::Use(result), Ty::Num, wr, &want, wr))
    }

    /// Element type yielded by a structural `Iterable<T>` or `Iterator<T>`
    /// (shape, interface, or class).
    pub(in crate::build) fn sync_iterable_elem_of(&self, t: &Ty) -> Option<Ty> {
        let pick = |yielded: Vec<Ty>| -> Option<Ty> {
            let first = yielded.first()?.clone();
            if yielded.iter().all(|y| *y == first) {
                Some(first)
            } else {
                Some(Ty::Unknown)
            }
        };
        if let Some(iter) = self.a.iterator_of(t) {
            match iter.inner() {
                Ty::Gen(e, ..) | Ty::Iter(e) => return Some((**e).clone()),
                _ => {
                    if let Some((yielded, _)) = crate::relation::iterator_step_types(self.a, &iter) {
                        return pick(yielded).or(Some(Ty::Unknown));
                    }
                }
            }
        }
        if let Some((yielded, _)) = crate::relation::iterator_step_types(self.a, t) {
            return pick(yielded).or(Some(Ty::Unknown));
        }
        None
    }

    /// Look up a property or accessor on a function value's `properties` shape
    /// or along its constructed class's `class_base_signatures` chain.
    fn fn_property_ty(&self, fn_sig: &crate::ty::FnTy, name: &str) -> Option<(Ty, Repr)> {
        let lookup = |props: u32| -> Option<(Ty, Repr)> {
            let sh = self.a.shapes.get(props as usize)?;
            if let Some((_, f)) = sh.field(name) {
                return Some((f.ty.clone(), f.repr));
            }
            sh.accessed(name).map(|t| (t, Repr::F64))
        };
        if let Some(s) = fn_sig.properties
            && let Some(found) = lookup(s)
        {
            return Some(found);
        }
        if let Some(class) = crate::infer::class_constructed(fn_sig) {
            let mut cur = Some(class);
            while let Some(k) = cur {
                if let Some(base_sig) = self.a.class_base_signatures.get(&k)
                    && let Some(s) = base_sig.properties
                    && let Some(found) = lookup(s)
                {
                    return Some(found);
                }
                cur = self.a.classes.get(&k).and_then(|ci| ci.base.clone());
            }
        }
        None
    }

    /// `recv.name(...values)` on a class, view, layout, or callable value
    /// already in hand.
    pub(in crate::build) fn call_protocol_member(
        &mut self,
        recv: Operand,
        recv_ty: &Ty,
        name: &str,
        values: Vec<(Operand, Ty, Repr)>,
        span: Span,
    ) -> R<(Operand, Ty, Repr)> {
        match recv_ty.inner() {
            Ty::Class(c) => {
                let c = c.clone();
                let Some(sig) = self.a.classes.get(&c).and_then(|ci| ci.methods.get(name)).cloned() else {
                    return err(self.file, span, format!("`{c}` has no method `{name}`"));
                };
                let member = crate::infer::VSlot::Method(name.to_string());
                let out = sig.call_result();
                let repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
                let func = match self.virtual_slot(&c, &member) {
                    Some(slot) => Callee::Virtual { recv: recv.clone(), class: c.clone(), slot },
                    None => Callee::Static(self.exact_impl(&c, &member).unwrap_or_else(|| sig.ll_name.clone())),
                };
                let packed = self.pack_operands(values, span, &sig.params, &sig.param_repr, sig.rest)?;
                let mut args = self.named_arguments(packed, &sig);
                args.insert(0, recv);
                let rv = self.call_with(func, args, out.clone(), repr);
                Ok((self.materialise(rv, out.clone(), repr), out, repr))
            }
            Ty::Iface(i) | Ty::Shape(i) => {
                let i = *i;
                let Some((slot, field)) = self
                    .a
                    .shapes
                    .get(i as usize)
                    .and_then(|sh| sh.field(name))
                    .map(|(k, f)| (k as u32, f.clone()))
                else {
                    return err(self.file, span, format!("`{recv_ty}` has no method `{name}`"));
                };
                let Ty::Fn(sig) = field.ty.inner().clone() else {
                    return err(self.file, span, format!("`{name}` on `{recv_ty}` is not a method"));
                };
                let reprs = vec![Repr::F64; sig.params.len()];
                let packed = self.pack_operands(values, span, &sig.params, &reprs, sig.rest)?;
                let mut args = packed.values;
                self.pad_closure_args(&mut args, &sig.params);
                let func = if matches!(recv_ty.inner(), Ty::Iface(_)) {
                    // A view's entry is bound to its value already.
                    Callee::Bound { witness: recv, view: i, slot }
                } else {
                    let Some(base) = recv.local() else {
                        return err(self.file, span, "a method call needs its receiver in a local");
                    };
                    let held = RValue::Load(Place::Field { base, index: slot, owner: FieldOwner::Shape(i) });
                    let f = self.into_temp(held, field.ty.clone(), field.repr);
                    if sig.this_param.is_some() {
                        args.insert(0, Operand::Const(Const::Undef));
                        self.with_receiver(&mut args, &sig, recv, recv_ty);
                    }
                    Callee::Closure(f)
                };
                let rv = self.closure_call_n(func, args, packed.count, sig.ret.clone(), Repr::F64);
                Ok((self.materialise(rv, sig.ret.clone(), Repr::F64), sig.ret.clone(), Repr::F64))
            }
            Ty::Fn(fn_sig) => {
                let fn_sig = Arc::clone(fn_sig);
                if let Some(class) = crate::infer::class_constructed(&fn_sig)
                    && self.a.static_member(&class, name).is_some()
                {
                    let arms = self.a.static_arms(&class, name, false, false);
                    let mut method_sigs: Vec<(Vec<String>, FnSig)> = Vec::new();
                    let mut all_methods = !arms.is_empty();
                    for arm in &arms {
                        if let crate::infer::StaticTarget::Method(key) = &arm.target
                            && let Some(sig) = self.a.fns.get(key).cloned()
                        {
                            method_sigs.push((arm.classes.clone(), sig));
                        } else {
                            all_methods = false;
                            break;
                        }
                    }
                    if all_methods {
                        let call_static_sig = |b: &mut Self, sig: &FnSig, recv: Operand, values: Vec<(Operand, Ty, Repr)>| -> R<(RValue, Ty, Repr)> {
                            let packed = b.pack_operands(values, span, &sig.params, &sig.param_repr, sig.rest)?;
                            let mut args = b.named_arguments(packed, sig);
                            if let Some(want_this) = &sig.receiver {
                                let (rv, t, r) = b.convert(RValue::Use(recv), recv_ty.clone(), Repr::F64, want_this, Repr::F64);
                                args.insert(0, b.materialise(rv, t, r));
                            }
                            let out = sig.call_result();
                            let repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
                            let rv = b.call_with(Callee::Static(sig.ll_name.clone()), args, out.clone(), repr);
                            Ok((rv, out, repr))
                        };
                        if let [(_, only)] = &method_sigs[..] {
                            let (rv, out, repr) = call_static_sig(self, only, recv, values)?;
                            return Ok((self.materialise(rv, out.clone(), repr), out, repr));
                        }
                        if let Some(declared) = self.a.static_method(&class, name) {
                            let ret = declared.call_result();
                            let ret_repr = if declared.is_async || declared.is_generator { Repr::F64 } else { declared.ret_repr };
                            let out = (ret != Ty::Void && ret != Ty::Never).then(|| self.temp(ret.clone(), ret_repr));
                            let mut last = 0;
                            for (idx, (classes, _)) in method_sigs.iter().enumerate() {
                                if classes.len() > method_sigs[last].0.len() {
                                    last = idx;
                                }
                            }
                            let join = self.fresh();
                            for (idx, (classes, sig)) in method_sigs.iter().enumerate() {
                                if idx == last {
                                    continue;
                                }
                                let hit = self.fresh();
                                for sub in classes {
                                    let entry = self.constructor_entry_of(sub);
                                    let is = self.rt_call(
                                        "ts_class_is",
                                        vec![recv.clone(), Operand::Const(Const::FnRef(entry))],
                                        Ty::Bool,
                                        Repr::Int,
                                    );
                                    let is = self.into_temp(is, Ty::Bool, Repr::Int);
                                    let next = self.fresh();
                                    self.terminate(Term::If { cond: is, then: hit, else_: next });
                                    self.start(next);
                                }
                                let rest = self.fresh();
                                self.terminate(Term::Goto(rest));
                                self.start(hit);
                                let (rv, t, r) = call_static_sig(self, sig, recv.clone(), values.clone())?;
                                match out {
                                    Some(out) => {
                                        let (rv, _, _) = self.convert(rv, t, r, &ret, ret_repr);
                                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                                    }
                                    None => self.emit(StmtKind::Eval(rv)),
                                }
                                self.terminate(Term::Goto(join));
                                self.start(rest);
                            }
                            let (rv, t, r) = call_static_sig(self, &method_sigs[last].1, recv, values)?;
                            match out {
                                Some(out) => {
                                    let (rv, _, _) = self.convert(rv, t, r, &ret, ret_repr);
                                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                                }
                                None => self.emit(StmtKind::Eval(rv)),
                            }
                            self.terminate(Term::Goto(join));
                            self.start(join);
                            let res = out.map_or(Operand::Const(Const::Undef), |l| Operand::Copy(Place::Local(l)));
                            return Ok((res, ret, ret_repr));
                        }
                    }
                    let of = super::statics::Statics::Value(recv.clone(), class);
                    if let Some((rv, fty, frepr)) = self.static_get(&of, name, None, span)? {
                        let Ty::Fn(sig) = fty.inner().clone() else {
                            return err(self.file, span, format!("`{name}` on `{recv_ty}` is not a method"));
                        };
                        let f = self.materialise(rv, fty, frepr);
                        return self.call_protocol_closure(f, &sig, (recv, recv_ty), values, span);
                    }
                }
                let Some((field_ty, field_repr)) = self.fn_property_ty(&fn_sig, name) else {
                    return err(self.file, span, format!("`{recv_ty}` has no method `{name}`"));
                };
                let Ty::Fn(sig) = field_ty.inner().clone() else {
                    return err(self.file, span, format!("`{name}` on `{recv_ty}` is not a method"));
                };
                let (rv, fty, frepr) =
                    self.function_property_read_inner(recv.clone(), name, &field_ty, field_repr, true)?;
                let f = self.materialise(rv, fty, frepr);
                self.call_protocol_closure(f, &sig, (recv, recv_ty), values, span)
            }
            other => err(self.file, span, format!("calling `{name}` on `{other}` is not supported yet in the MIR builder")),
        }
    }

    fn call_protocol_closure(
        &mut self,
        callee: Operand,
        sig: &crate::ty::FnTy,
        (recv, recv_ty): (Operand, &Ty),
        values: Vec<(Operand, Ty, Repr)>,
        span: Span,
    ) -> R<(Operand, Ty, Repr)> {
        let reprs = vec![Repr::F64; sig.params.len()];
        let packed = self.pack_operands(values, span, &sig.params, &reprs, sig.rest)?;
        let mut args = packed.values;
        self.pad_closure_args(&mut args, &sig.params);
        if sig.this_param.is_some() {
            args.insert(0, Operand::Const(Const::Undef));
            self.with_receiver(&mut args, sig, recv, recv_ty);
        }
        let rv = self.closure_call_n(Callee::Closure(callee), args, packed.count, sig.ret.clone(), Repr::F64);
        Ok((self.materialise(rv, sig.ret.clone(), Repr::F64), sig.ret.clone(), Repr::F64))
    }

    /// Reads `name` off one `IteratorResult` variant, returning `undefined`
    /// where the variant omits the field (`done?: false` or `{ done: true }`).
    pub(in crate::build) fn iter_step_field(&mut self, member: (Operand, Ty), name: &str, span: Span) -> R<(RValue, Ty, Repr)> {
        let (value, ty) = member;
        match self.named_field_value(&value, &ty, name, span)? {
            Some(read) => Ok(read),
            None => Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)),
        }
    }

    /// Dispatches an operation over each variant of an `IteratorResult` step,
    /// passing `Some(true/false)` when `done` is a boolean literal and `None`
    /// when `done` must be read at run time.
    pub(in crate::build) fn dispatch_iter_steps(
        &mut self,
        step: Operand,
        step_ty: &Ty,
        result: Ty,
        repr: Repr,
        span: Span,
        mut op: impl FnMut(&mut Self, (Operand, Ty), Option<bool>) -> R<(RValue, Ty, Repr)>,
    ) -> R<(RValue, Ty, Repr)> {
        let finished = |b: &Self, member: &Ty| -> Option<bool> {
            let done_ty = match member.inner() {
                Ty::Shape(i) | Ty::Iface(i) => b
                    .a
                    .shapes
                    .get(*i as usize)
                    .and_then(|sh| sh.field("done"))
                    .map(|(_, f)| f.ty.clone()),
                Ty::Class(c) => b
                    .a
                    .member_fields(&FieldOwner::Class(c.clone()))
                    .iter()
                    .find(|f| f.name == "done")
                    .map(|f| f.ty.clone()),
                _ => return None,
            };
            match done_ty {
                None => Some(false),
                Some(t) => match t.inner() {
                    Ty::BoolLit(true) => Some(true),
                    Ty::BoolLit(false) | Ty::Undef => Some(false),
                    _ => None,
                },
            }
        };
        if matches!(step_ty.inner(), Ty::Union(_) | Ty::Sum(_)) {
            return self.dispatch_members(step, step_ty.inner(), result, repr, span, |b, value, member| {
                let f = finished(b, &member);
                op(b, (value, member), f)
            });
        }
        let f = finished(self, step_ty.inner());
        let (rv, t, r) = op(self, (step, step_ty.inner().clone()), f)?;
        Ok(self.convert(rv, t, r, &result, repr))
    }

    /// Emits a lazy sync generator thunk wrapping a custom structural
    /// `Iterable<T>` (`has_iter = true`) or `Iterator<T>` (`has_iter = false`).
    pub(in crate::build) fn sync_protocol_generator(
        &mut self,
        source_ty: &Ty,
        want: &Ty,
        has_iter: bool,
        span: Span,
    ) -> R<String> {
        let Ty::Gen(y, r, sent) = want.inner() else {
            return err(self.file, span, format!("expected generator target, found `{want}`"));
        };
        let src_inner = source_ty.inner().clone();
        let key = (format!("sync:{has_iter}:{src_inner}"), want.clone());
        if let Some(name) = self.protocol_generators.get(&key) {
            return Ok(name.clone());
        }
        let name = format!("ts.gen.over.{}", self.protocol_generators.len());
        let ll = format!("@{name}");
        self.protocol_generators.insert(key, ll.clone());
        let ret_ty = (**r).clone();
        let ret_repr = if matches!(ret_ty, Ty::Void) { Repr::Int } else { Repr::F64 };
        let sig = FnSig {
            function_kind: crate::ty::FunctionKind::Generator,
            ll_name: ll.clone(),
            reads_arguments: false,
            arguments_length_only: false,
            min_args: 1,
            rest: false,
            is_async: false,
            is_generator: true,
            yields: (**y).clone(),
            sent: (**sent).clone(),
            params: vec![src_inner.clone()],
            ret: ret_ty,
            param_repr: vec![Repr::F64],
            ret_repr,
            predicate: None,
            properties: None,
            receiver: None,
        };
        let saved = self.swap_out();
        let built = self.sync_protocol_generator_body(&sig, &name, &src_inner, has_iter, span);
        let started = match built {
            Ok(body) => {
                self.extra.push(body);
                self.spawner_for(&sig, None, None)
            }
            Err(e) => Err(e),
        };
        self.swap_in(saved);
        if let Some(body) = started? {
            self.extra.push(body);
        }
        Ok(ll)
    }

    fn sync_protocol_generator_body(
        &mut self,
        sig: &FnSig,
        name: &str,
        source_ty: &Ty,
        has_iter: bool,
        span: Span,
    ) -> R<Body> {
        let frame = self.frames.len() as u32;
        let param_lls = vec![source_ty.ll_repr(Repr::F64)];
        self.frames.push(vec![crate::mir::FrameSlot {
            ll: source_ty.ll_held(Repr::F64),
            ty: source_ty.clone(),
            cell: false,
            env: None,
        }]);
        self.frame_of.insert(name.to_string(), frame);
        self.body = Body::new(format!("{name}.body"), (sig.ret.clone(), sig.ret_repr));
        self.body.is_async = false;
        self.body.is_generator = true;
        self.body.yields = Some(sig.yields.clone());
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();
        self.arguments_local = None;
        self.lazy_arguments = None;
        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let read = RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) });
        let source = self.into_temp(read, source_ty.clone(), Repr::F64);
        let (iterator, iter_ty) = if has_iter {
            let (it, it_ty, _) =
                self.call_protocol_member(source, source_ty, crate::infer::ITERATOR, Vec::new(), span)?;
            (it, it_ty)
        } else {
            (source, source_ty.clone())
        };

        let elem = sig.yields.clone();
        if matches!(iter_ty.inner(), Ty::Gen(..) | Ty::Iter(_)) {
            let (inner_elem, kind, inner_ret) = match iter_ty.inner() {
                Ty::Gen(e, ret, _) => ((**e).clone(), SyncIterator::Generator, Some((**ret).clone())),
                Ty::Iter(e) => ((**e).clone(), SyncIterator::Iterator, None),
                _ => unreachable!(),
            };
            let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::Goto(head));
            self.start(head);
            let raw = self.sync_iteration_step(iterator.clone(), &inner_elem, kind, body_b, exit)?;
            let (rv, yt, yr) = self.convert(RValue::Use(raw), inner_elem, Repr::F64, &elem, Repr::F64);
            let val = self.materialise(rv, yt.clone(), yr);
            let handed = self.coerce(val, yt, yr, Repr::F64);
            self.suspend_yield(handed)?;
            if matches!(kind, SyncIterator::Generator) {
                let fwd = self.rt_call("ts_gen_forward_sent", vec![iterator.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(fwd));
            }
            self.terminate(Term::Goto(head));
            self.start(exit);
            if matches!(sig.ret, Ty::Void) {
                self.terminate(Term::Return(None));
            } else if let Some(ir) = inner_ret {
                let rv = self.generator_result(iterator, &ir, &sig.ret, Repr::F64)?;
                self.terminate(Term::Return(Some(rv)));
            } else {
                let rv = self.undefined_as(&sig.ret, Repr::F64)?;
                self.terminate(Term::Return(Some(rv)));
            }
            return Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
        }

        let takes = match iter_ty.inner() {
            Ty::Class(c) => self.a.classes.get(c).and_then(|ci| ci.methods.get("next")).and_then(|s| {
                match (s.rest, s.params.first()) {
                    (true, Some(Ty::Array(e))) => Some((**e).clone()),
                    (false, Some(t)) => Some(t.clone()),
                    _ => None,
                }
            }),
            Ty::Shape(i) | Ty::Iface(i) => self.a.shapes.get(*i as usize).and_then(|sh| sh.field("next")).and_then(|(_, f)| {
                let Ty::Fn(s) = f.ty.inner() else { return None };
                match (s.rest, s.params.first()) {
                    (true, Some(Ty::Array(e))) => Some((**e).clone()),
                    (false, Some(t)) => Some(t.clone()),
                    _ => None,
                }
            }),
            _ => None,
        };
        let first_args = match &takes {
            Some(t) => vec![(self.undefined_as(t, Repr::F64)?, t.clone(), Repr::F64)],
            None => Vec::new(),
        };
        let (first, step_ty, first_repr) =
            self.call_protocol_member(iterator.clone(), &iter_ty, "next", first_args, span)?;
        let step_local = self.temp(step_ty.clone(), first_repr);
        self.emit(StmtKind::Assign(Place::Local(step_local), RValue::Use(first)));
        let (test, going, ended) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(test));
        let step = Operand::Copy(Place::Local(step_local));

        self.start(test);
        let (done, _, _) = self.dispatch_iter_steps(
            step.clone(),
            &step_ty,
            Ty::Bool,
            Repr::Int,
            span,
            |b, member, finished| {
                Ok(match finished {
                    Some(f) => (RValue::Use(Operand::Const(Const::Bool(f))), Ty::Bool, Repr::Int),
                    None => {
                        let (rv, t, r) = b.iter_step_field(member, "done", span)?;
                        let held = b.materialise(rv, t.clone(), r);
                        (RValue::Use(b.truthy(held, &t)), Ty::Bool, Repr::Int)
                    }
                })
            },
        )?;
        let done = self.into_temp(done, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: done, then: ended, else_: going });

        self.start(going);
        let (value, _, _) = self.dispatch_iter_steps(
            step.clone(),
            &step_ty,
            elem.clone(),
            Repr::F64,
            span,
            |b, member, finished| {
                if finished == Some(true) {
                    return Ok((RValue::Use(zero_of(&elem, Repr::F64)), elem.clone(), Repr::F64));
                }
                b.iter_step_field(member, "value", span)
            },
        )?;
        let value = self.materialise(value, elem.clone(), Repr::F64);
        let handed = self.coerce(value, elem, Repr::F64, Repr::F64);
        self.suspend_yield(handed)?;
        let next_args = match &takes {
            Some(t) => vec![(self.take_sent(t, Repr::F64)?, t.clone(), Repr::F64)],
            None => Vec::new(),
        };
        let (next, next_ty, next_repr) =
            self.call_protocol_member(iterator, &iter_ty, "next", next_args, span)?;
        let (rv, _, _) = self.convert(RValue::Use(next), next_ty, next_repr, &step_ty, first_repr);
        self.emit(StmtKind::Assign(Place::Local(step_local), rv));
        self.terminate(Term::Goto(test));

        self.start(ended);
        if matches!(sig.ret, Ty::Void) {
            self.terminate(Term::Return(None));
        } else {
            let ret_ty = sig.ret.clone();
            let (value, _, _) = self.dispatch_iter_steps(
                step,
                &step_ty,
                ret_ty.clone(),
                Repr::F64,
                span,
                |b, member, finished| {
                    if finished == Some(false) {
                        return Ok((RValue::Use(zero_of(&ret_ty, Repr::F64)), ret_ty.clone(), Repr::F64));
                    }
                    b.iter_step_field(member, "value", span)
                },
            )?;
            let rv = self.materialise(value, ret_ty, Repr::F64);
            self.terminate(Term::Return(Some(rv)));
        }
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// Emits a lazy async generator thunk wrapping a custom structural
    /// `AsyncIterable<T>` (`has_async_iter = true`) or `AsyncIterator<T>`
    /// (`has_async_iter = false`).
    pub(in crate::build) fn async_protocol_generator(
        &mut self,
        source_ty: &Ty,
        want: &Ty,
        has_async_iter: bool,
        span: Span,
    ) -> R<String> {
        let Ty::AsyncGen(y) = want.inner() else {
            return err(self.file, span, format!("expected async generator target, found `{want}`"));
        };
        let src_inner = source_ty.inner().clone();
        let key = (format!("async:{has_async_iter}:{src_inner}"), want.clone());
        if let Some(name) = self.protocol_generators.get(&key) {
            return Ok(name.clone());
        }
        let name = format!("ts.agen.over.{}", self.protocol_generators.len());
        let ll = format!("@{name}");
        self.protocol_generators.insert(key, ll.clone());
        let elem = (**y).clone();
        let sig = FnSig {
            function_kind: crate::ty::FunctionKind::Generator,
            ll_name: ll.clone(),
            reads_arguments: false,
            arguments_length_only: false,
            min_args: 1,
            rest: false,
            is_async: true,
            is_generator: true,
            yields: elem.clone(),
            sent: Ty::Unknown,
            params: vec![src_inner.clone()],
            ret: Ty::Void,
            param_repr: vec![Repr::F64],
            ret_repr: Repr::Int,
            predicate: None,
            properties: None,
            receiver: None,
        };
        let saved = self.swap_out();
        let built = self.async_protocol_generator_body(&sig, &name, &src_inner, &elem, has_async_iter, span);
        let started = match built {
            Ok(body) => {
                self.extra.push(body);
                self.spawner_for(&sig, None, None)
            }
            Err(e) => Err(e),
        };
        self.swap_in(saved);
        if let Some(body) = started? {
            self.extra.push(body);
        }
        Ok(ll)
    }

    fn async_protocol_generator_body(
        &mut self,
        sig: &FnSig,
        name: &str,
        source_ty: &Ty,
        elem: &Ty,
        has_async_iter: bool,
        span: Span,
    ) -> R<Body> {
        let frame = self.frames.len() as u32;
        let param_lls = vec![source_ty.ll_repr(Repr::F64)];
        self.frames.push(vec![crate::mir::FrameSlot {
            ll: source_ty.ll_held(Repr::F64),
            ty: source_ty.clone(),
            cell: false,
            env: None,
        }]);
        self.frame_of.insert(name.to_string(), frame);
        self.body = Body::new(format!("{name}.body"), (sig.ret.clone(), sig.ret_repr));
        self.body.is_async = true;
        self.body.is_generator = true;
        self.body.yields = Some(elem.clone());
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();
        self.arguments_local = None;
        self.lazy_arguments = None;
        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let read = RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) });
        let source = self.into_temp(read, source_ty.clone(), Repr::F64);
        let (iterator, iter_ty) = if has_async_iter {
            let (it, it_ty, _) =
                self.call_protocol_member(source, source_ty, crate::infer::ASYNC_ITERATOR, Vec::new(), span)?;
            (it, it_ty)
        } else {
            (source, source_ty.clone())
        };

        if let Ty::AsyncGen(inner_elem) = iter_ty.inner().clone() {
            let inner_elem = (*inner_elem).clone();
            let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::Goto(head));
            self.start(head);
            let (p, bits) = self.agen_step(iterator.clone(), &inner_elem, span, "ts_agen_step")?;
            self.used_rt.insert("ts_await");
            let done_rv = self.rt_call("ts_agen_step_done", vec![p.clone()], Ty::Bool, Repr::Int);
            let done = self.into_temp(done_rv, Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: done, then: exit, else_: body_b });
            self.start(body_b);
            let raw = self.unpack_promise_value(p, bits, &inner_elem, Repr::F64)?;
            let (rv, yt, yr) = self.convert(RValue::Use(raw), inner_elem, Repr::F64, elem, Repr::F64);
            let val = self.materialise(rv, yt.clone(), yr);
            let handed = self.coerce(val, yt, yr, Repr::F64);
            self.suspend_async_protocol_yield(handed, |b| {
                let pty = Ty::Promise(Arc::new(Ty::Undef));
                let args = vec![
                    iterator.clone(),
                    Operand::Const(Const::Int(1)),
                    Operand::Const(Const::Int(0)),
                    Operand::Const(Const::ValueOps(Ty::Undef)),
                ];
                let rv = b.rt_call("ts_agen_resume", args, pty.clone(), Repr::F64);
                let p = b.into_temp(rv, pty, Repr::F64);
                let (rv, t, r) = b.await_value(p, Ty::Void, Repr::Int)?;
                let _ = b.into_temp(rv, t, r);
                Ok(())
            })?;
            self.terminate(Term::Goto(head));
            self.start(exit);
            self.terminate(Term::Return(None));
            return Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
        }

        if matches!(iter_ty.inner(), Ty::Gen(..) | Ty::Iter(_)) {
            let (inner_elem, kind) = match iter_ty.inner() {
                Ty::Gen(e, _, _) => ((**e).clone(), SyncIterator::Generator),
                Ty::Iter(e) => ((**e).clone(), SyncIterator::Iterator),
                _ => unreachable!(),
            };
            let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::Goto(head));
            self.start(head);
            let raw = self.sync_iteration_step(iterator.clone(), &inner_elem, kind, body_b, exit)?;
            let (raw, raw_ty) = if let Ty::Promise(settled) = inner_elem.inner().clone() {
                let (rv, _, _) = self.await_value(raw, (*settled).clone(), Repr::F64)?;
                (self.materialise(rv, (*settled).clone(), Repr::F64), (*settled).clone())
            } else {
                (raw, inner_elem)
            };
            let (rv, yt, yr) = self.convert(RValue::Use(raw), raw_ty, Repr::F64, elem, Repr::F64);
            let val = self.materialise(rv, yt.clone(), yr);
            let handed = self.coerce(val, yt, yr, Repr::F64);
            self.suspend_async_protocol_yield(handed, |b| {
                if matches!(kind, SyncIterator::Generator) {
                    let call = b.rt_call("ts_gen_close", vec![iterator.clone()], Ty::Void, Repr::Int);
                    b.emit(StmtKind::Eval(call));
                }
                Ok(())
            })?;
            self.terminate(Term::Goto(head));
            self.start(exit);
            self.terminate(Term::Return(None));
            return Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
        }

        let (head, body_b, end) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let (raw_step, raw_step_ty, _) =
            self.call_protocol_member(iterator.clone(), &iter_ty, "next", Vec::new(), span)?;
        let (step, step_ty) = match raw_step_ty.inner().clone() {
            Ty::Promise(settled) => {
                let (rv, _, _) = self.await_value(raw_step, (*settled).clone(), Repr::F64)?;
                (self.materialise(rv, (*settled).clone(), Repr::F64), (*settled).clone())
            }
            _ => (raw_step, raw_step_ty),
        };
        let (done, _, _) = self.dispatch_iter_steps(
            step.clone(),
            &step_ty,
            Ty::Bool,
            Repr::Int,
            span,
            |b, member, finished| {
                Ok(match finished {
                    Some(f) => (RValue::Use(Operand::Const(Const::Bool(f))), Ty::Bool, Repr::Int),
                    None => {
                        let (rv, t, r) = b.iter_step_field(member, "done", span)?;
                        let held = b.materialise(rv, t.clone(), r);
                        (RValue::Use(b.truthy(held, &t)), Ty::Bool, Repr::Int)
                    }
                })
            },
        )?;
        let done = self.into_temp(done, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: done, then: end, else_: body_b });

        self.start(body_b);
        let (value, _, _) = self.dispatch_iter_steps(
            step,
            &step_ty,
            elem.clone(),
            Repr::F64,
            span,
            |b, member, finished| {
                if finished == Some(true) {
                    return Ok((RValue::Use(zero_of(elem, Repr::F64)), elem.clone(), Repr::F64));
                }
                b.iter_step_field(member, "value", span)
            },
        )?;
        let value = self.materialise(value, elem.clone(), Repr::F64);
        let handed = self.coerce(value, elem.clone(), Repr::F64, Repr::F64);
        self.suspend_async_protocol_yield(handed, |b| b.call_protocol_return(iterator.clone(), &iter_ty, span))?;
        self.terminate(Term::Goto(head));

        self.start(end);
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// Yields `value` from a synthetic async protocol generator, running
    /// `on_close` if the consumer closes the generator early (`return()`).
    fn suspend_async_protocol_yield(
        &mut self,
        value: Operand,
        on_close: impl FnOnce(&mut Self) -> R<()>,
    ) -> R<()> {
        let next = self.fresh();
        self.terminate(Term::Yield { value, ret: next });
        self.start(next);
        let call = self.rt_call("ts_agen_take_close", vec![], Ty::Bool, Repr::Int);
        let closing = self.into_temp(call, Ty::Bool, Repr::Int);
        let (close, resume) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: closing, then: close, else_: resume });
        self.start(close);
        on_close(self)?;
        self.terminate(Term::Return(None));
        self.start(resume);
        let call = self.rt_call("ts_agen_throwing", vec![], Ty::Bool, Repr::Int);
        let throwing = self.into_temp(call, Ty::Bool, Repr::Int);
        let (throw, resumed) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: throwing, then: throw, else_: resumed });
        self.start(throw);
        let call = self.rt_call("ts_agen_throw_pending", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
        self.start(resumed);
        Ok(())
    }

    /// Calls `return()` on a custom structural or class iterator during early
    /// async generator close, awaiting the returned promise if any.
    fn call_protocol_return(&mut self, iterator: Operand, iter_ty: &Ty, span: Span) -> R<()> {
        let await_ret = |b: &mut Self, ret_val: Operand, ret_ty: Ty| -> R<()> {
            if let Ty::Promise(settled) = ret_ty.inner().clone() {
                let repr = b.elem_r(&settled);
                let (rv, t, r) = b.await_value(ret_val, (*settled).clone(), repr)?;
                let _ = b.into_temp(rv, t, r);
            } else {
                b.emit(StmtKind::Eval(RValue::Use(ret_val)));
            }
            Ok(())
        };
        match iter_ty.inner() {
            Ty::Class(c) => {
                if self.a.classes.get(c).and_then(|ci| ci.methods.get("return")).is_some() {
                    let (ret_val, ret_ty, _) =
                        self.call_protocol_member(iterator, iter_ty, "return", Vec::new(), span)?;
                    await_ret(self, ret_val, ret_ty)?;
                }
            }
            Ty::Iface(i) => {
                let i = *i;
                if let Some((_, field)) = self
                    .a
                    .shapes
                    .get(i as usize)
                    .and_then(|sh| sh.field("return"))
                    .map(|(k, f)| (k, f.clone()))
                    && matches!(field.ty.inner(), Ty::Fn(_))
                {
                    if field.optional || field.ty.is_opt() {
                        let here = self.view_member_present(iterator.clone(), i, "return");
                        let (present, done) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: here, then: present, else_: done });
                        self.start(present);
                        let (ret_val, ret_ty, _) =
                            self.call_protocol_member(iterator, iter_ty, "return", Vec::new(), span)?;
                        await_ret(self, ret_val, ret_ty)?;
                        self.terminate(Term::Goto(done));
                        self.start(done);
                    } else {
                        let (ret_val, ret_ty, _) =
                            self.call_protocol_member(iterator, iter_ty, "return", Vec::new(), span)?;
                        await_ret(self, ret_val, ret_ty)?;
                    }
                }
            }
            Ty::Shape(i) => {
                let i = *i;
                if let Some((slot, field)) = self
                    .a
                    .shapes
                    .get(i as usize)
                    .and_then(|sh| sh.field("return"))
                    .map(|(k, f)| (k as u32, f.clone()))
                    && let Ty::Fn(sig) = field.ty.inner().clone()
                {
                    if field.optional || field.ty.is_opt() {
                        if let Some(base) = iterator.local() {
                            let held =
                                RValue::Load(Place::Field { base, index: slot, owner: FieldOwner::Shape(i) });
                            let f = self.into_temp(held, field.ty.clone(), field.repr);
                            let absent = self.is_nullish(f.clone(), &field.ty);
                            let (present, done) = (self.fresh(), self.fresh());
                            self.terminate(Term::If { cond: absent, then: done, else_: present });
                            self.start(present);
                            let (ret_val, ret_ty, _) =
                                self.call_protocol_closure(f, &sig, (iterator, iter_ty), Vec::new(), span)?;
                            await_ret(self, ret_val, ret_ty)?;
                            self.terminate(Term::Goto(done));
                            self.start(done);
                        }
                    } else {
                        let (ret_val, ret_ty, _) =
                            self.call_protocol_member(iterator, iter_ty, "return", Vec::new(), span)?;
                        await_ret(self, ret_val, ret_ty)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Delegates `yield*` over one concrete arm of a `Ty::Union` or `Ty::Sum`.
    fn delegate_union_member(
        &mut self,
        subject: Operand,
        ity: Ty,
        span: Span,
        result: Option<(Ty, Repr)>,
    ) -> R<(RValue, Ty, Repr)> {
        let (out_ty, out_repr) = result.clone().unwrap_or((Ty::Void, Repr::Int));
        match ity.inner().clone() {
            Ty::Never => Ok((RValue::Use(zero_of(&out_ty, out_repr)), out_ty, out_repr)),
            Ty::Union(_) | Ty::Sum(_) => self.dispatch_members(
                subject,
                ity.inner(),
                out_ty,
                out_repr,
                span,
                |b, held, member| b.delegate_union_member(held, member, span, result.clone()),
            ),
            Ty::Gen(e, returned, _) => {
                let elem = Arc::unwrap_or_clone(e);
                let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::Goto(head));
                self.start(head);
                let v = self.sync_iteration_step(subject.clone(), &elem, SyncIterator::Generator, body_b, exit)?;
                let (v, vt, vr) = match self.body.yields.clone() {
                    Some(w) => {
                        let (rv, t, r) = self.convert(RValue::Use(v), elem.clone(), Repr::F64, &w, Repr::F64);
                        let o = self.materialise(rv, t.clone(), r);
                        (o, t, r)
                    }
                    None => (v, elem.clone(), Repr::F64),
                };
                let handed = self.coerce(v, vt, vr, Repr::F64);
                self.suspend_yield(handed)?;
                if !self.body.is_async {
                    let call = self.rt_call("ts_gen_forward_sent", vec![subject.clone()], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                self.terminate(Term::Goto(head));
                self.start(exit);
                match result {
                    Some((t, r)) => {
                        let val = self.generator_result(subject, &returned, &t, r)?;
                        Ok((RValue::Use(val), t, r))
                    }
                    None => Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
                }
            }
            Ty::Iter(e) => {
                let elem = Arc::unwrap_or_clone(e);
                let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::Goto(head));
                self.start(head);
                let v = self.sync_iteration_step(subject, &elem, SyncIterator::Iterator, body_b, exit)?;
                let (v, vt, vr) = match self.body.yields.clone() {
                    Some(w) => {
                        let (rv, t, r) = self.convert(RValue::Use(v), elem.clone(), Repr::F64, &w, Repr::F64);
                        let o = self.materialise(rv, t.clone(), r);
                        (o, t, r)
                    }
                    None => (v, elem.clone(), Repr::F64),
                };
                let handed = self.coerce(v, vt, vr, Repr::F64);
                self.suspend_yield(handed)?;
                self.terminate(Term::Goto(head));
                self.start(exit);
                match result {
                    Some((t, r)) => Ok((RValue::Use(self.undefined_as(&t, r)?), t, r)),
                    None => Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)),
                }
            }
            Ty::Class(_) | Ty::Iface(_) | Ty::Shape(_) | Ty::Fn(_) if self.a.iterator_of(&ity).is_some() => {
                let (iterator, ity_iter, _) =
                    self.call_protocol_member(subject, &ity, crate::infer::ITERATOR, Vec::new(), span)?;
                if matches!(ity_iter.inner(), Ty::Gen(..) | Ty::Iter(_)) {
                    return self.delegate_union_member(iterator, ity_iter, span, result);
                }
                let takes = match ity_iter.inner() {
                    Ty::Class(c) => self.a.classes.get(c).and_then(|ci| ci.methods.get("next")).and_then(|s| {
                        match (s.rest, s.params.first()) {
                            (true, Some(Ty::Array(e))) => Some((**e).clone()),
                            (false, Some(t)) => Some(t.clone()),
                            _ => None,
                        }
                    }),
                    Ty::Shape(i) | Ty::Iface(i) => self.a.shapes.get(*i as usize).and_then(|sh| sh.field("next")).and_then(|(_, f)| {
                        let Ty::Fn(s) = f.ty.inner() else { return None };
                        match (s.rest, s.params.first()) {
                            (true, Some(Ty::Array(e))) => Some((**e).clone()),
                            (false, Some(t)) => Some(t.clone()),
                            _ => None,
                        }
                    }),
                    Ty::Fn(fn_sig) => self.fn_property_ty(fn_sig, "next").and_then(|(ft, _)| {
                        let Ty::Fn(s) = ft.inner() else { return None };
                        match (s.rest, s.params.first()) {
                            (true, Some(Ty::Array(e))) => Some((**e).clone()),
                            (false, Some(t)) => Some(t.clone()),
                            _ => None,
                        }
                    }),
                    _ => None,
                };
                let elem = self.body.yields.clone().unwrap_or(Ty::Unknown);
                let first_args = match &takes {
                    Some(t) => vec![(self.undefined_as(t, Repr::F64)?, t.clone(), Repr::F64)],
                    None => Vec::new(),
                };
                let (first, step_ty, first_repr) =
                    self.call_protocol_member(iterator.clone(), &ity_iter, "next", first_args, span)?;
                let step_local = self.temp(step_ty.clone(), first_repr);
                self.emit(StmtKind::Assign(Place::Local(step_local), RValue::Use(first)));
                let (test, going, ended) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::Goto(test));
                let step = Operand::Copy(Place::Local(step_local));

                self.start(test);
                let (done, _, _) = self.dispatch_iter_steps(
                    step.clone(),
                    &step_ty,
                    Ty::Bool,
                    Repr::Int,
                    span,
                    |b, member, finished| {
                        Ok(match finished {
                            Some(f) => (RValue::Use(Operand::Const(Const::Bool(f))), Ty::Bool, Repr::Int),
                            None => {
                                let (rv, t, r) = b.iter_step_field(member, "done", span)?;
                                let held = b.materialise(rv, t.clone(), r);
                                (RValue::Use(b.truthy(held, &t)), Ty::Bool, Repr::Int)
                            }
                        })
                    },
                )?;
                let done = self.into_temp(done, Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: done, then: ended, else_: going });

                self.start(going);
                let (value, _, _) = self.dispatch_iter_steps(
                    step.clone(),
                    &step_ty,
                    elem.clone(),
                    Repr::F64,
                    span,
                    |b, member, finished| {
                        if finished == Some(true) {
                            return Ok((RValue::Use(zero_of(&elem, Repr::F64)), elem.clone(), Repr::F64));
                        }
                        b.iter_step_field(member, "value", span)
                    },
                )?;
                let value = self.materialise(value, elem.clone(), Repr::F64);
                let handed = self.coerce(value, elem, Repr::F64, Repr::F64);
                self.suspend_yield(handed)?;
                let next_args = match &takes {
                    Some(t) => vec![(self.take_sent(t, Repr::F64)?, t.clone(), Repr::F64)],
                    None => Vec::new(),
                };
                let (next, next_ty, next_repr) =
                    self.call_protocol_member(iterator, &ity_iter, "next", next_args, span)?;
                let (rv, _, _) = self.convert(RValue::Use(next), next_ty, next_repr, &step_ty, first_repr);
                self.emit(StmtKind::Assign(Place::Local(step_local), rv));
                self.terminate(Term::Goto(test));

                self.start(ended);
                if let Some((ty, repr)) = result {
                    let (value, _, _) = self.dispatch_iter_steps(
                        step,
                        &step_ty,
                        ty.clone(),
                        repr,
                        span,
                        |b, member, finished| {
                            if finished == Some(false) {
                                return Ok((RValue::Use(zero_of(&ty, repr)), ty.clone(), repr));
                            }
                            b.iter_step_field(member, "value", span)
                        },
                    )?;
                    Ok((value, ty, repr))
                } else {
                    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                }
            }
            Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::Set(_) | Ty::Map(..) | Ty::Str => {
                let y = self.body.yields.clone().unwrap_or(Ty::Unknown);
                let gen_ty = Ty::Gen(Arc::new(y), Arc::new(Ty::Undef), Arc::new(Ty::Unknown));
                let (rv, gt, gr) = self.convert(RValue::Use(subject), ity, Repr::F64, &gen_ty, Repr::F64);
                let generator = self.materialise(rv, gt.clone(), gr);
                self.delegate_union_member(generator, gt, span, result)
            }
            other => err(self.file, span, format!("`yield*` over union member `{other}` is not supported yet")),
        }
    }

    /// Function adapter when either side carries a `Ty::Sum` of tuple rest
    /// parameters (e.g. `dual` functions `(...args: [A] | [S, A]) => R`).
    fn fn_sum_rest_adapter(
        &mut self,
        rv: RValue,
        src: crate::ty::FnTy,
        dst: crate::ty::FnTy,
        want: &Ty,
        wr: Repr,
    ) -> (RValue, Ty, Repr) {
        let inner = self.materialise(rv, Ty::Fn(Arc::new(src.clone())), Repr::F64);
        let key = (
            src.clone(),
            dst.clone(),
            src.min_args,
            dst.min_args,
            src.this_param.as_deref().cloned(),
            dst.this_param.as_deref().cloned(),
        );
        let (func, env_shape) = match self.fn_adapters.get(&key) {
            Some(p) => p.clone(),
            None => {
                let env_shape = self.envs.len() as u32;
                self.envs.push(vec![crate::mir::EnvSlot {
                    ll: "ptr",
                    ty: Ty::Fn(Arc::new(src.clone())),
                    cell: false,
                }]);
                let func = format!("ts.fnadapt.{}", self.fn_adapters.len());
                self.fn_adapters.insert(key, (func.clone(), env_shape));
                let saved = self.swap_out();
                let built = self.fn_sum_rest_adapter_body(&func, &src, &dst, env_shape);
                self.swap_in(saved);
                self.extra.push(built);
                (func, env_shape)
            }
        };
        (
            RValue::Closure {
                func,
                env: vec![inner],
                env_shape,
                kind: ClosureKind::Adapter,
                function_kind: crate::ty::FunctionKind::NonConstructor,
            },
            want.clone(),
            wr,
        )
    }

    fn fn_sum_rest_adapter_body(
        &mut self,
        func: &str,
        src: &crate::ty::FnTy,
        dst: &crate::ty::FnTy,
        env_shape: u32,
    ) -> Body {
        let is_boxed_this = |t: &Ty| {
            matches!(t, Ty::Any)
                || matches!(t, Ty::Opt(inner, _) if matches!(**inner, Ty::Any))
                || matches!(t.inner(), Ty::Sum(_))
        };
        let this = dst.this_param.as_ref().map(|t| {
            if is_boxed_this(t)
                || (src.this_param.as_deref() == Some(&Ty::Any) && **t != Ty::Unknown)
            {
                (**t).clone()
            } else {
                Ty::Undef
            }
        });
        let (env, this_local, taken, count) =
            self.start_adapter_body_with(func, dst, Ty::Undef, Some(env_shape), this);
        let callee = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
            Ty::Fn(Arc::new(src.clone())),
            Repr::F64,
        );
        let this_arg = src.this_param.as_ref().map(|src_this| match this_local {
            Some(l) => {
                let raw = Operand::Copy(Place::Local(l));
                let dst_this = dst.this_param.as_deref();
                if let Some(dt) = dst_this
                    && is_boxed_this(dt)
                    && !is_boxed_this(src_this)
                    && **src_this != Ty::Unknown
                {
                    let from_ty = if matches!(dt, Ty::Any)
                        || matches!(dt, Ty::Opt(inner, _) if matches!(**inner, Ty::Any))
                    {
                        Ty::Unknown
                    } else {
                        dt.clone()
                    };
                    let absent = self.into_temp(
                        RValue::Binary(BinOp::Eq, raw.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (none, some, join) = (self.fresh(), self.fresh(), self.fresh());
                    let slot = self.body.new_local((**src_this).clone(), Repr::F64, Some("this_u".into()));
                    self.terminate(Term::If { cond: absent, then: none, else_: some });
                    self.start(none);
                    self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(zero_of(src_this, Repr::F64))));
                    self.terminate(Term::Goto(join));
                    self.start(some);
                    let (rv, _, _) = self.adapt_one(RValue::Use(raw), from_ty, src_this, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(slot), rv));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    Operand::Copy(Place::Local(slot))
                } else if **src_this == Ty::Any
                    && let Some(dt) = dst_this
                    && !matches!(dt.inner(), Ty::Any | Ty::Unknown)
                {
                    let (rv, t, r) = self.convert(RValue::Use(raw), dt.clone(), Repr::F64, &Ty::Any, Repr::F64);
                    self.materialise(rv, t, r)
                } else {
                    raw
                }
            }
            None => {
                if **src_this == Ty::Any {
                    let (rv, _, _) = self.convert(
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Undef,
                        Repr::F64,
                        src_this,
                        Repr::F64,
                    );
                    self.materialise(rv, (**src_this).clone(), Repr::F64)
                } else {
                    Operand::Const(Const::Undef)
                }
            }
        });
        let dst_sum = dst.rest && matches!(dst.params.last().map(Ty::inner), Some(Ty::Sum(_)));
        let rv = if dst_sum {
            let dst_fixed = dst.params.len() - 1;
            let dst_rest_ty = &dst.params[dst_fixed];
            let rest_val = Operand::Copy(Place::Local(taken[dst_fixed]));
            let ret = src.ret.clone();
            let span = self.span;
            match self.dispatch_members(rest_val, dst_rest_ty, ret.clone(), Repr::F64, span, |b, arm_val, member| {
                let Some(arm_local) = arm_val.local() else {
                    return Ok((RValue::Use(zero_of(&ret, Repr::F64)), ret.clone(), Repr::F64));
                };
                if !matches!(member, Ty::Tuple(_) | Ty::Array(_)) {
                    return Ok((RValue::Use(zero_of(&ret, Repr::F64)), ret.clone(), Repr::F64));
                }
                let mut dst_arm = dst.clone();
                dst_arm.params[dst_fixed] = member;
                let mut taken_arm = taken.clone();
                taken_arm[dst_fixed] = arm_local;
                let input = crate::build::lambda::AdapterInput { sig: &dst_arm, taken: &taken_arm, count };
                let call = b.sum_rest_call_src(&input, src, &callee, this_arg.clone(), count);
                Ok((call, ret.clone(), Repr::F64))
            }) {
                Ok((rv, _, _)) => rv,
                Err(e) => {
                    self.record(e);
                    RValue::Use(zero_of(&src.ret, Repr::F64))
                }
            }
        } else {
            let input = crate::build::lambda::AdapterInput { sig: dst, taken: &taken, count };
            self.sum_rest_call_src(&input, src, &callee, this_arg, count)
        };
        self.finish_adapter_body(rv, src.ret.clone(), Repr::F64, &dst.ret)
    }

    fn sum_rest_call_src(
        &mut self,
        input: &crate::build::lambda::AdapterInput<'_>,
        src: &crate::ty::FnTy,
        callee: &Operand,
        this_arg: Option<Operand>,
        count: LocalId,
    ) -> RValue {
        let src_sum = src.rest && matches!(src.params.last().map(Ty::inner), Some(Ty::Sum(_)));
        let mut given = if !src_sum {
            self.adapter_arguments(input, src, &[])
        } else {
            let src_fixed = src.params.len() - 1;
            let src_rest_ty = &src.params[src_fixed];
            let mut args = Vec::with_capacity(src.params.len());
            for (i, want) in src.params.iter().enumerate().take(src_fixed) {
                args.push(self.adapter_argument(
                    input,
                    i,
                    want,
                    i < src.min_args && !want.is_opt(),
                    Repr::F64,
                ));
            }
            let input_fixed = input.sig.params.len() - usize::from(input.sig.rest);
            let direct_arm = input.sig.rest
                && input_fixed == src_fixed
                && self
                    .a
                    .tagged_members(src_rest_ty)
                    .is_some_and(|ms| ms.contains(&input.sig.params[input_fixed]));
            let rest_arg = if direct_arm {
                let arm_ty = input.sig.params[input_fixed].clone();
                let arm_val = Operand::Copy(Place::Local(input.taken[input_fixed]));
                let (rv, t, r) = self.convert(RValue::Use(arm_val), arm_ty, Repr::F64, src_rest_ty, Repr::F64);
                self.materialise(rv, t, r)
            } else {
                let src_arms: Vec<crate::ty::TupleTy> = self
                    .a
                    .tagged_members(src_rest_ty)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|m| match m {
                        Ty::Tuple(parts) => Some(parts),
                        _ => None,
                    })
                    .collect();
                if src_arms.is_empty() {
                    zero_of(src_rest_ty, Repr::F64)
                } else {
                    let rest_count = if src_fixed == 0 {
                        Operand::Copy(Place::Local(input.count))
                    } else {
                        self.into_temp(
                            RValue::Binary(
                                BinOp::Sub,
                                Operand::Copy(Place::Local(input.count)),
                                Operand::Const(Const::Int(src_fixed as i64)),
                            ),
                            Ty::Num,
                            Repr::Int,
                        )
                    };
                    let rest_out = self.temp(src_rest_ty.clone(), Repr::F64);
                    let join = self.fresh();
                    for (idx, parts) in src_arms.iter().enumerate() {
                        let is_last = idx + 1 == src_arms.len();
                        let next = if !is_last {
                            let here = self.fresh();
                            let next = self.fresh();
                            let min_ok = self.into_temp(
                                RValue::Binary(
                                    BinOp::Ge,
                                    rest_count.clone(),
                                    Operand::Const(Const::Int(parts.required_count() as i64)),
                                ),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let max_ok = self.into_temp(
                                RValue::Binary(
                                    BinOp::Le,
                                    rest_count.clone(),
                                    Operand::Const(Const::Int(parts.len() as i64)),
                                ),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let cond = self.into_temp(
                                RValue::Binary(BinOp::BitAnd, min_ok, max_ok),
                                Ty::Bool,
                                Repr::Int,
                            );
                            self.terminate(Term::If { cond, then: here, else_: next });
                            self.start(here);
                            Some(next)
                        } else {
                            None
                        };
                        let packed = if let Some(&shape) = self.a.tuple_shape.get(parts.as_slice()) {
                            let items: Vec<Operand> = parts
                                .iter()
                                .enumerate()
                                .map(|(j, ty)| {
                                    self.adapter_argument(input, src_fixed + j, ty, !ty.is_opt(), Repr::F64)
                                })
                                .collect();
                            let length = self.bounded_tail_length(
                                Operand::Copy(Place::Local(input.count)),
                                src_fixed,
                                parts.len(),
                            );
                            let tup_ty = Ty::Tuple(parts.clone());
                            let tup = self.into_temp(
                                RValue::Tuple { shape, items, length, on_stack: false },
                                tup_ty.clone(),
                                Repr::F64,
                            );
                            let (tagged, _, _) =
                                self.convert(RValue::Use(tup), tup_ty, Repr::F64, src_rest_ty, Repr::F64);
                            tagged
                        } else {
                            RValue::Use(zero_of(src_rest_ty, Repr::F64))
                        };
                        self.emit(StmtKind::Assign(Place::Local(rest_out), packed));
                        self.terminate(Term::Goto(join));
                        if let Some(next) = next {
                            self.start(next);
                        }
                    }
                    self.start(join);
                    Operand::Copy(Place::Local(rest_out))
                }
            };
            args.push(rest_arg);
            args
        };
        if let Some(recv) = this_arg {
            given.insert(0, recv);
        }
        self.closure_call_n(
            Callee::Closure(callee.clone()),
            given,
            Operand::Copy(Place::Local(count)),
            src.ret.clone(),
            Repr::F64,
        )
    }
}

/// `typeof e` compared against a string literal, as the pair a tag test needs.
/// The word a `typeof` comparison names, as one of the seven JavaScript has.
///
/// `DescAsk::Word` holds a `&'static str` because the answer is a compile-time
/// fact and the emitted test switches on it; a word that is none of the seven
/// can never match, so the comparison is settled without one.
fn interned_word(word: &str) -> Option<&'static str> {
    [
        "string", "number", "boolean", "undefined", "object", "function", "bigint",
        "symbol",
    ]
    .into_iter()
    .find(|w| *w == word)
}

fn typeof_literal<'x>(
    a: &'x Expression<'x>,
    b: &'x Expression<'x>,
) -> Option<(&'x Expression<'x>, String)> {
    let Expression::UnaryExpression(u) = a else { return None };
    if u.operator != UnaryOperator::Typeof {
        return None;
    }
    let Expression::StringLiteral(sl) = b else { return None };
    Some((&u.argument, sl.value.as_str().to_string()))
}

/// Which runtime helper an operator on two `bigint`s is.
///
/// Shared by the binary form and by `x op= y`, which is the same operation
/// with the target read first: two tables would be two chances to disagree,
/// and the compound form having no table at all is what emitted a numeric
/// `add` over two pointers.
pub(in crate::build) fn bigint_helper(op: BinaryOperator) -> Option<&'static str> {
    use BinaryOperator as B;
    Some(match op {
        B::Addition => "ts_bigint_add",
        B::Subtraction => "ts_bigint_sub",
        B::Multiplication => "ts_bigint_mul",
        B::Division => "ts_bigint_div",
        B::Remainder => "ts_bigint_rem",
        B::Exponential => "ts_bigint_pow",
        B::BitwiseAnd => "ts_bigint_and",
        B::BitwiseOR => "ts_bigint_or",
        B::BitwiseXOR => "ts_bigint_xor",
        B::ShiftLeft => "ts_bigint_shl",
        B::ShiftRight => "ts_bigint_shr",
        _ => return None,
    })
}

/// What a `++` or `--` updates, with a `!` around it taken off.
///
/// `xs[0]!++` is the same update as `xs[0]++`: the assertion is a fact about
/// the type and nothing at run time, and it is what a program writes under
/// `noUncheckedIndexedAccess`. Four shapes rather than the target enum's,
/// because the assertion holds an `Expression` and every arm below wants the
/// node inside it.
enum Upd<'x, 'a> {
    Ident(&'x IdentifierReference<'a>),
    Member(&'x StaticMemberExpression<'a>),
    Private(&'x PrivateFieldExpression<'a>),
    Index(&'x ComputedMemberExpression<'a>),
    Other,
}

fn update_target<'x, 'a>(t: &'x SimpleAssignmentTarget<'a>) -> Upd<'x, 'a> {
    match t {
        SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Upd::Ident(id),
        SimpleAssignmentTarget::StaticMemberExpression(m) => Upd::Member(m),
        SimpleAssignmentTarget::PrivateFieldExpression(p) => Upd::Private(p),
        SimpleAssignmentTarget::ComputedMemberExpression(m) => Upd::Index(m),
        SimpleAssignmentTarget::TSNonNullExpression(n) => match &n.expression {
            Expression::Identifier(id) => Upd::Ident(id),
            Expression::StaticMemberExpression(m) => Upd::Member(m),
            Expression::PrivateFieldExpression(p) => Upd::Private(p),
            Expression::ComputedMemberExpression(m) => Upd::Index(m),
            _ => Upd::Other,
        },
        _ => Upd::Other,
    }
}

/// Whether a replacer's answer of this type has to be made plain as it leaves.
///
/// What a replacer answers is walked as a plain value, and a list or an object
/// widened into an `unknown` keeps its typed slots, which that walk cannot
/// read: `[...set]` and `Object.keys(o)` are what replacers answer with. The
/// type is in hand where the answer is written and gone by the walk, so that
/// is where the walk its type decides is run.
fn plain_answer(ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::Array(_) | Ty::Tuple(_) | Ty::OpenTuple(_) | Ty::Dict(_) | Ty::Shape(_) | Ty::Class(_) | Ty::Map(..) | Ty::Set(_) | Ty::Date
    )
}

/// The property a read through a `!` names, where the value turns out absent.
pub(in crate::build) enum ReadAfter<'a> {
    Name(String),
    Key(&'a Expression<'a>),
}

/// Whether a value of this type can be truthy, or falsy where `truthy` is
/// false, as far as its literal type says. Anything but a literal can be both.
fn literal_can_be(ty: &Ty, truthy: bool) -> bool {
    match ty {
        Ty::BoolLit(b) => *b == truthy,
        Ty::StrLit(s) => s.is_empty() != truthy,
        Ty::NumSet(values) => values.iter().any(|v| (*v != 0) == truthy),
        Ty::Null | Ty::Undef | Ty::Void => !truthy,
        _ => true,
    }
}

/// Whether every value of a non-optional type is truthy in JavaScript (all
/// objects, arrays, functions, typed arrays, and sums whose members are all
/// always-truthy).
fn is_always_truthy(a: &crate::infer::Analysis, ty: &Ty) -> bool {
    match ty {
        Ty::Array(_)
        | Ty::TypedArray(_)
        | Ty::Tuple(_)
        | Ty::OpenTuple(_)
        | Ty::Shape(_)
        | Ty::Iface(_)
        | Ty::Class(_)
        | Ty::Addon(_)
        | Ty::Union(_)
        | Ty::Dict(_)
        | Ty::Map(..)
        | Ty::Set(_)
        | Ty::Promise(_)
        | Ty::Iter(_)
        | Ty::AsyncGen(_)
        | Ty::Fn(_) => true,
        Ty::Sum(id) => a.sums.get(*id as usize).is_some_and(|s| s.members.iter().all(|m| is_always_truthy(a, m))),
        _ => crate::ty::builtin(ty).is_some() && !matches!(ty, Ty::BigInt),
    }
}
