//! `JSON.stringify`, written as a flat sequence of appends.
//!
//! The layout is known here, so there is no document to build first and no
//! dispatch per value: the walk is emitted where the call is.

use std::sync::Arc;
use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// `JSON.stringify(value, null, space)`, as the walk over the value's type.
    ///
    /// The writer is the only thing the runtime holds. Everything about what
    /// goes into it is decided here, where the layout is known, which is the
    /// whole of what the type information buys: a field name is a constant, an
    /// order is the layout's, and nothing at run time asks a value what it is.
    pub(in crate::build) fn json_stringify(
        &mut self,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, "`JSON.stringify` needs a value");
        };
        let replacer = c.arguments.get(1).and_then(|a| a.as_expression());
        let space = c.arguments.get(2).and_then(|a| a.as_expression());
        let answers_absent = self.node_ty(c.node_id()).is_opt();
        self.json_stringify_of(e, replacer, space, span, answers_absent)
    }

    /// The same for a value, a replacer and a spacing named apart, which is
    /// what a member that writes one argument of its own as JSON has:
    /// `Response.json(value, init)` takes an init where `JSON.stringify`
    /// takes a replacer.
    pub(in crate::build) fn json_stringify_of(
        &mut self,
        e: &'a Expression<'a>,
        replacer: Option<&'a Expression<'a>>,
        space: Option<&'a Expression<'a>>,
        span: Span,
        answers_absent: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, vty, vrepr) = self.expr(e)?;
        let v = self.materialise(rv, vty.clone(), vrepr);
        // Evaluate a non-literal-nullish replacer ONCE, in JS left-to-right
        // argument order (before `space`).
        let evaluated_replacer = match replacer {
            Some(r)
                if !matches!(r.without_parentheses(), Expression::NullLiteral(_))
                    && !matches!(
                        r.without_parentheses(),
                        Expression::Identifier(id)
                            if id.name == "undefined" && self.sym_of_ref(id).is_none()
                    ) =>
            {
                let (rrv, rty, rrepr) = self.expr(r)?;
                let rop = self.materialise(rrv, rty.clone(), rrepr);
                Some((rop, rty, rrepr))
            }
            _ => None,
        };
        // The spacing, which is a number, a string, `undefined`/`null`, or a
        // union of those, and goes over as both so the runtime needs no tag
        // for which it was.
        let (num, text) = match space {
            Some(sp) => {
                let (srv, sty, srepr) = self.expr(sp)?;
                let s = self.materialise(srv, sty.clone(), srepr);
                self.json_space_operands(s, sty, srepr)
            }
            None => (
                Operand::Const(Const::F64(0f64.to_bits())),
                Operand::Const(Const::Undef),
            ),
        };
        // Which of the two strategies the walk uses. Indentation is what makes
        // a separator depend on the run, so a call that cannot indent has one
        // the compiler can write down: see `ts_json_lit_key` in `json.c`. A
        // spacing argument the checker did not settle keeps the dynamic path.
        let compact = match space {
            None => true,
            Some(sp) => matches!(
                self.node_ty_opt(sp.node_id()),
                Some(Ty::Undef | Ty::Null)
            ) || matches!(sp, Expression::NumericLiteral(n) if n.value < 1.0),
        };
        let spacing = Spacing { num, text, compact };
        // A replacer decides the document a value at a time, so it has a walk
        // of its own; `null`, `undefined`, and non-callable non-array values
        // are no replacer at all.
        if let Some(rep) = evaluated_replacer {
            return self.json_stringify_with_replacer(
                (v, &vty, vrepr),
                rep,
                &spacing,
                span,
                answers_absent,
            );
        }
        self.json_stringify_plain(v, &vty, vrepr, &spacing, span, answers_absent)
    }

    /// Dispatch a `JSON.stringify` call with an already-evaluated replacer
    /// operand: static fast paths for nullish / function / allowlist, runtime
    /// nullish check for optionals, tag dispatch for sums, and runtime
    /// array/function checks for `unknown`/`any`.
    fn json_stringify_with_replacer(
        &mut self,
        (v, vty, vrepr): (Operand, &Ty, Repr),
        (r_op, r_ty, r_repr): (Operand, Ty, Repr),
        spacing: &Spacing,
        span: Span,
        answers_absent: bool,
    ) -> R<(RValue, Ty, Repr)> {
        if matches!(r_ty.inner(), Ty::Null | Ty::Undef | Ty::Void) {
            return self.json_stringify_plain(v, vty, vrepr, spacing, span, answers_absent);
        }
        let out_ty = if answers_absent || vty.nullish().is_some_and(|n| n.undef) {
            Ty::Str.opt()
        } else {
            Ty::Str
        };
        if r_ty.is_opt() {
            let slot = self.temp(out_ty.clone(), Repr::F64);
            let missing = self.is_nullish(r_op.clone(), &r_ty);
            let (absent, present, after) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: absent, else_: present });
            self.start(absent);
            let (rv, ty, r) = self.json_stringify_plain(v.clone(), vty, vrepr, spacing, span, answers_absent)?;
            let (rv, _, _) = self.convert(rv, ty, r, &out_ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(after));
            self.start(present);
            let inner = r_ty.peel_opt().clone();
            let ir = if inner.is_num() {
                Repr::F64
            } else if inner.is_bool() {
                Repr::Int
            } else {
                r_repr
            };
            let (urv, uty, ur) = self.convert(RValue::Use(r_op), r_ty, r_repr, &inner, ir);
            let unwrapped = self.materialise(urv, uty, ur);
            let (rv, ty, r) = self.json_stringify_with_replacer(
                (v, vty, vrepr),
                (unwrapped, inner, ur),
                spacing,
                span,
                answers_absent,
            )?;
            let (rv, _, _) = self.convert(rv, ty, r, &out_ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(after));
            self.start(after);
            return Ok((RValue::Use(Operand::Copy(Place::Local(slot))), out_ty, Repr::F64));
        }
        if matches!(r_ty.inner(), Ty::Fn(_)) {
            return self.json_stringify_replaced(spacing, answers_absent, |b, w| {
                b.json_replaced_fn(w, (v, vty, vrepr), (r_op, r_ty, r_repr), span)
            });
        }
        if matches!(r_ty.inner(), Ty::Array(_) | Ty::Tuple(_)) {
            return self.json_stringify_replaced(spacing, answers_absent, |b, w| {
                b.json_replaced_allowlist(w, (v, vty, vrepr), (r_op, r_ty, r_repr), span)
            });
        }
        match r_ty.inner() {
            Ty::Sum(_) => {
                let slot = self.temp(out_ty.clone(), Repr::F64);
                let missing = self.is_nullish(r_op.clone(), &r_ty);
                let (absent, tagged, after) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: missing, then: absent, else_: tagged });
                self.start(absent);
                let (rv, ty, r) = self.json_stringify_plain(v.clone(), vty, vrepr, spacing, span, answers_absent)?;
                let (rv, _, _) = self.convert(rv, ty, r, &out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(slot), rv));
                self.terminate(Term::Goto(after));
                self.start(tagged);
                let (rv, ty, r) = self.dispatch_members(
                    r_op,
                    &r_ty,
                    out_ty.clone(),
                    Repr::F64,
                    span,
                    |b, member_op, member_ty| {
                        b.json_stringify_with_replacer(
                            (v.clone(), vty, vrepr),
                            (member_op, member_ty, Repr::F64),
                            spacing,
                            span,
                            answers_absent,
                        )
                    },
                )?;
                let (rv, _, _) = self.convert(rv, ty, r, &out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(slot), rv));
                self.terminate(Term::Goto(after));
                self.start(after);
                Ok((RValue::Use(Operand::Copy(Place::Local(slot))), out_ty, Repr::F64))
            }
            Ty::Described => {
                if self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some() {
                    let (urv, uty, ur) = self.convert(RValue::Use(r_op), r_ty, r_repr, &Ty::Unknown, Repr::F64);
                    let unk = self.materialise(urv, uty, ur);
                    self.json_stringify_with_replacer(
                        (v, vty, vrepr),
                        (unk, Ty::Unknown, Repr::F64),
                        spacing,
                        span,
                        answers_absent,
                    )
                } else {
                    self.json_stringify_plain(v, vty, vrepr, spacing, span, answers_absent)
                }
            }
            Ty::Any | Ty::Unknown => {
                let slot = self.temp(out_ty.clone(), Repr::F64);
                let after = self.fresh();
                let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
                if let Some(is_arr) = self.narrow_test(&r_op, &Ty::Unknown, &arr_ty) {
                    let (as_arr, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_arr, then: as_arr, else_: next });
                    self.start(as_arr);
                    let list = self.narrowed_slot(RValue::Use(r_op.clone()), &arr_ty, Repr::F64)?;
                    let (rv, ty, r) = self.json_stringify_replaced(spacing, answers_absent, |b, w| {
                        b.json_replaced_allowlist(w, (v.clone(), vty, vrepr), (list, arr_ty, Repr::F64), span)
                    })?;
                    let (rv, _, _) = self.convert(rv, ty, r, &out_ty, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(slot), rv));
                    self.terminate(Term::Goto(after));
                    self.start(next);
                }
                let cb_ty = crate::api::json::holder_callback();
                if let Some(is_fn) = self.narrow_test(&r_op, &Ty::Unknown, &cb_ty) {
                    let (as_fn, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_fn, then: as_fn, else_: next });
                    self.start(as_fn);
                    let cb = self.narrowed_slot(RValue::Use(r_op), &cb_ty, Repr::F64)?;
                    let (rv, ty, r) = self.json_stringify_replaced(spacing, answers_absent, |b, w| {
                        b.json_replaced_fn(w, (v.clone(), vty, vrepr), (cb, cb_ty, Repr::F64), span)
                    })?;
                    let (rv, _, _) = self.convert(rv, ty, r, &out_ty, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(slot), rv));
                    self.terminate(Term::Goto(after));
                    self.start(next);
                }
                let (rv, ty, r) = self.json_stringify_plain(v, vty, vrepr, spacing, span, answers_absent)?;
                let (rv, _, _) = self.convert(rv, ty, r, &out_ty, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(slot), rv));
                self.terminate(Term::Goto(after));
                self.start(after);
                Ok((RValue::Use(Operand::Copy(Place::Local(slot))), out_ty, Repr::F64))
            }
            // Per ECMA-262 §25.5.2, a non-callable, non-array replacer is ignored.
            _ => self.json_stringify_plain(v, vty, vrepr, spacing, span, answers_absent),
        }
    }

    /// Run a replacer walk over a freshly opened JSON writer, always closing
    /// the writer via `ts_json_end`, and returning `undefined` or trapping via
    /// `ts_json_absent` when the root produced no document (`written == false`).
    fn json_stringify_replaced(
        &mut self,
        spacing: &Spacing,
        answers_absent: bool,
        run: impl FnOnce(&mut Self, &Operand) -> R<Operand>,
    ) -> R<(RValue, Ty, Repr)> {
        let Spacing { num, text, .. } = spacing.clone();
        let w = self.rt_call("ts_json_begin", vec![num, text], Ty::Undef, Repr::F64);
        let w = self.into_temp(w, Ty::Undef, Repr::F64);
        let outer = std::mem::replace(&mut self.json_compact, false);
        let written = run(self, &w);
        self.json_compact = outer;
        let written = written?;
        let doc = self.rt_call("ts_json_end", vec![w], Ty::Str, Repr::F64);
        let doc = self.into_temp(doc, Ty::Str, Repr::F64);
        if matches!(written, Operand::Const(Const::Bool(true))) {
            return Ok((RValue::Use(doc), Ty::Str, Repr::F64));
        }
        if answers_absent {
            let out = Ty::Str.opt();
            let slot = self.temp(out.clone(), Repr::F64);
            let (keep, gone, after) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: written, then: keep, else_: gone });
            self.start(keep);
            self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(doc)));
            self.terminate(Term::Goto(after));
            self.start(gone);
            self.emit(StmtKind::Assign(
                Place::Local(slot),
                RValue::Use(Operand::Const(Const::Undef)),
            ));
            self.terminate(Term::Goto(after));
            self.start(after);
            Ok((RValue::Use(Operand::Copy(Place::Local(slot))), out, Repr::F64))
        } else {
            let (keep, stop) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: written, then: keep, else_: stop });
            self.start(stop);
            let call = self.rt_call("ts_json_absent", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            self.start(keep);
            Ok((RValue::Use(doc), Ty::Str, Repr::F64))
        }
    }

    /// Write a JSON document with no replacer, respecting `answers_absent` for
    /// values that may have no JSON representation at the top level.
    fn json_stringify_plain(
        &mut self,
        v: Operand,
        vty: &Ty,
        vrepr: Repr,
        spacing: &Spacing,
        span: Span,
        answers_absent: bool,
    ) -> R<(RValue, Ty, Repr)> {
        // A value that may hold something with no document, where the call
        // is held as a `string`: `undefined` is what node answers, and a
        // string cannot be it, so that value stops.
        let open = matches!(vty.inner(), Ty::Unknown | Ty::Any)
            || matches!(vty.inner(), Ty::Sum(i) if self.a.sums[*i as usize].members.contains(&Ty::Described));
        if open && !answers_absent && !vty.nullish().is_some_and(|n| n.undef)
            && let Some(missing) = self.json_value_absent(&v, vty, vrepr, span)?
        {
            let (stop, write) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: stop, else_: write });
            self.start(stop);
            let call = self.rt_call("ts_json_absent", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            self.start(write);
        }
        let optional = vty.nullish().is_some_and(|n| n.undef) || (open && answers_absent);
        if optional {
            let out = Ty::Str.opt();
            let slot = self.temp(out.clone(), Repr::F64);
            let missing = match self.json_value_absent(&v, vty, vrepr, span)? {
                Some(missing) => missing,
                None => self.nullish_test(v.clone(), crate::ty::Nullish::UNDEF),
            };
            let (gone, here, after) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: gone, else_: here });
            self.start(gone);
            self.emit(StmtKind::Assign(
                Place::Local(slot),
                RValue::Use(Operand::Const(Const::Undef)),
            ));
            self.terminate(Term::Goto(after));
            self.start(here);
            let doc = self.json_document(v, vty, vrepr, spacing, span)?;
            self.emit(StmtKind::Assign(Place::Local(slot), doc));
            self.terminate(Term::Goto(after));
            self.start(after);
            return Ok((RValue::Use(Operand::Copy(Place::Local(slot))), out, Repr::F64));
        }
        let out = self.json_document(v, vty, vrepr, spacing, span)?;
        Ok((out, Ty::Str, Repr::F64))
    }

    /// The document one value writes, which is the whole of what
    /// `JSON.stringify` was before an absent one had to answer nothing.
    fn json_document(
        &mut self,
        v: Operand,
        vty: &Ty,
        vrepr: Repr,
        spacing: &Spacing,
        span: Span,
    ) -> R<RValue> {
        let Spacing { num, text, compact } = spacing.clone();
        let w = self.rt_call("ts_json_begin", vec![num, text], Ty::Undef, Repr::F64);
        let w = self.into_temp(w, Ty::Undef, Repr::F64);
        let outer = std::mem::replace(&mut self.json_compact, compact);
        let written = self.json_write(&w, v, vty, vrepr, span);
        self.json_compact = outer;
        written?;
        Ok(self.rt_call("ts_json_end", vec![w], Ty::Str, Repr::F64))
    }

    /// Split a `JSON.stringify` spacing operand (`number | string | undefined | null`,
    /// or a `Sum`/`Opt` thereof) into the `(double space, TsString *text)` pair
    /// `ts_json_begin` takes.
    fn json_space_operands(
        &mut self,
        s: Operand,
        sty: Ty,
        srepr: Repr,
    ) -> (Operand, Operand) {
        if matches!(sty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
            return (
                Operand::Const(Const::F64(0f64.to_bits())),
                Operand::Const(Const::Undef),
            );
        }
        if !sty.is_opt() {
            match sty.inner() {
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                    return (Operand::Const(Const::F64(0f64.to_bits())), s);
                }
                Ty::Num | Ty::NumSet(_) => {
                    let n = self.coerce(s, Ty::Num, srepr, Repr::F64);
                    return (n, Operand::Const(Const::Undef));
                }
                _ => {}
            }
        }
        let num_slot = self.temp(Ty::Num, Repr::F64);
        let text_slot = self.temp(Ty::Str.opt(), Repr::F64);
        self.emit(StmtKind::Assign(
            Place::Local(num_slot),
            RValue::Use(Operand::Const(Const::F64(0f64.to_bits()))),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(text_slot),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        let done = self.fresh();
        if sty.is_opt() {
            let absent = self.is_nullish(s.clone(), &sty);
            let present = self.fresh();
            self.terminate(Term::If { cond: absent, then: done, else_: present });
            self.start(present);
        }
        let inner = sty.inner().clone();
        match inner {
            Ty::Sum(_) => {
                let slots = self.a.tagged_slots(&inner).unwrap_or_default();
                if slots.is_empty() {
                    self.terminate(Term::Goto(done));
                } else {
                    let tag = self.into_temp(RValue::SumTag(s.clone()), Ty::Num, Repr::Int);
                    let bodies: Vec<_> = slots
                        .into_iter()
                        .map(|(m, slot, slot_tag)| (self.fresh(), m, slot, i64::from(slot_tag)))
                        .collect();
                    let arms = bodies.iter().map(|(bb, _, _, t)| (Const::Int(*t), *bb)).collect();
                    self.terminate(Term::Switch { scrutinee: tag, arms, default: done });
                    for (bb, member, slot, _) in bodies {
                        self.start(bb);
                        match member.inner() {
                            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                                let read = RValue::SumGet {
                                    value: s.clone(),
                                    ty: member.clone(),
                                    slot,
                                };
                                let (conv, _, _) =
                                    self.convert(read, member, Repr::F64, &Ty::Str.opt(), Repr::F64);
                                self.emit(StmtKind::Assign(Place::Local(text_slot), conv));
                            }
                            Ty::Num | Ty::NumSet(_) => {
                                let read = RValue::SumGet {
                                    value: s.clone(),
                                    ty: member.clone(),
                                    slot,
                                };
                                let (conv, _, _) =
                                    self.convert(read, member, Repr::F64, &Ty::Num, Repr::F64);
                                self.emit(StmtKind::Assign(Place::Local(num_slot), conv));
                            }
                            _ => {}
                        }
                        self.terminate(Term::Goto(done));
                    }
                }
            }
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let (conv, _, _) =
                    self.convert(RValue::Use(s), sty, srepr, &Ty::Str.opt(), Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(text_slot), conv));
                self.terminate(Term::Goto(done));
            }
            Ty::Num | Ty::NumSet(_) => {
                let (conv, _, _) =
                    self.convert(RValue::Use(s), sty, srepr, &Ty::Num, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(num_slot), conv));
                self.terminate(Term::Goto(done));
            }
            _ => {
                self.terminate(Term::Goto(done));
            }
        }
        self.start(done);
        (
            Operand::Copy(Place::Local(num_slot)),
            Operand::Copy(Place::Local(text_slot)),
        )
    }

    /// One value, in whatever shape its type says.
    pub(in crate::build) fn json_write(
        &mut self,
        w: &Operand,
        v: Operand,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<()> {
        // `[A, ...A[]]` and `[A, ...B[]]` are written as the array they wrap.
        if let Ty::ArrayMin(array, _) = ty {
            return self.json_write(w, v, &Arc::clone(array), repr, span);
        }
        if let Ty::OpenTuple(o) = ty {
            let array = o.array.clone();
            return self.json_write(w, v, &array, repr, span);
        }
        // Nullish is one answer whichever of the two it is: JSON writes `null`
        // for both in a value position, and the difference only matters for a
        // property, where `undefined` is what makes the name disappear.
        if let Ty::Opt(inner, _) = ty {
            let nullish = self.nullish_test(v.clone(), crate::ty::Nullish { null: true, undef: true });
            let (as_null, as_value, after) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: as_null, else_: as_value });
            self.start(as_null);
            let call = self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(after));
            self.start(as_value);
            let inner = (**inner).clone();
            // A number or a boolean under an option is a box rather than the
            // value, so the branch that has one reads through it.
            let held = if !crate::ty::opt_boxed(&inner) {
                v
            } else {
                self.into_temp(RValue::Unbox(v, inner.clone()), inner.clone(), Repr::F64)
            };
            self.json_write(w, held, &inner, Repr::F64, span)?;
            self.terminate(Term::Goto(after));
            self.start(after);
            return Ok(());
        }
        // A layout with a string index is held as the layout, whose
        // properties past its fields are its rest.
        if let Ty::Indexed { object, .. } = ty {
            return self.json_write(w, v, object, repr, span);
        }
        let call = match ty {
            Ty::Num | Ty::NumSet(_) => {
                let d = self.coerce(v, Ty::Num, repr, Repr::F64);
                self.rt_call("ts_json_num", vec![w.clone(), d], Ty::Void, Repr::Int)
            }
            // A `BigInt` is a `TypeError` under `JSON.stringify`.
            Ty::BigInt => {
                let call = self.rt_call("ts_json_bigint", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Unreachable);
                let dead = self.fresh();
                self.start(dead);
                return Ok(());
            }
            // A function and a symbol are `null` where a value has to be
            // written, which is an array's element; a property holding one is
            // never reached, `json_field` having left it out.
            Ty::Fn(_) | Ty::Symbol | Ty::UniqueSym(_) | Ty::Void => {
                self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int)
            }
            Ty::Bool | Ty::BoolLit(_) => {
                self.rt_call("ts_json_bool", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                self.rt_call("ts_json_str", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            // The text as it stands, which is the whole of what `rawJSON` is
            // for: a number too large for a double keeps its digits because
            // nothing here reads it as one.
            Ty::RawJson => {
                self.rt_call("ts_json_raw", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            Ty::Null | Ty::Undef => self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int),
            // Node reaches `Date.prototype.toJSON` for this, which answers the
            // ISO string, and `null` for an instant that is not one. Written
            // here for the reason the `Buffer` form below is: this is where the
            // type is known.
            Ty::Date => {
                self.rt_call("ts_json_date", vec![w.clone(), v], Ty::Void, Repr::Int)
            }
            // `URL.prototype.toJSON` returns `href`, which `JSON.stringify`
            // writes as a JSON string.
            Ty::Url => {
                let href = self.rt_call("ts_url_href", vec![v], Ty::Str, Repr::F64);
                let href = self.into_temp(href, Ty::Str, Repr::F64);
                self.rt_call("ts_json_str", vec![w.clone(), href], Ty::Void, Repr::Int)
            }
            // An array of scalars goes over whole: the runtime writes the
            // open, every element and the close with one reservation, which is
            // what knowing the element type is worth.
            Ty::Array(elem) => {
                let whole = match elem.as_ref() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some("ts_json_arr_str"),
                    Ty::Num | Ty::NumSet(_) => Some(if self.elem_r(elem) == Repr::Int {
                        "ts_json_arr_i64"
                    } else {
                        "ts_json_arr_f64"
                    }),
                    _ => None,
                };
                if let Some(helper) = whole {
                    let call =
                        self.rt_call(helper, vec![w.clone(), v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                    return Ok(());
                }
                return self.json_list(w, v, elem, false, span);
            }
            // A `Buffer` writes `{"type":"Buffer","data":[...]}`, which is
            // what node's `Buffer.prototype.toJSON` answers and what
            // `JSON.stringify` reaches through it. It is written here rather
            // than through that member because this is where the type is
            // known, which is where every other decision about a document is
            // made; the member itself needs a record this cannot spell, and
            // `src/api/buffer.rs` says why.
            Ty::TypedArray(crate::ty::Prim::U8B) => {
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                let key = Operand::Const(Const::Str(self.intern(&json_quoted("type"))));
                let val = Operand::Const(Const::Str(self.intern("Buffer")));
                let call = self.rt_call(
                    "ts_json_field_str",
                    vec![w.clone(), key, val],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
                let key = Operand::Const(Const::Str(self.intern(&json_quoted("data"))));
                let call =
                    self.rt_call("ts_json_key", vec![w.clone(), key], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.json_list(w, v, &Ty::Num, false, span)?;
                let close =
                    self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(close));
                return Ok(());
            }
            // An object with the indices as names, which surprises people and
            // is what both engines print.
            Ty::TypedArray(_) => return self.json_list(w, v, &Ty::Num, true, span),
            Ty::Tuple(_) => {
                let writer = self.json_value_writer(ty, self.json_compact)?;
                let call = self.user_call(
                    writer,
                    vec![w.clone(), v, Operand::Const(Const::Undef)],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // The order is the one the literal was written in rather than the
            // one the layout holds. Those differ because a layout is shared
            // between every spelling of the same fields, and JSON key order is
            // observable, so a layout values were made in more than one order
            // of writes the one this value was.
            Ty::Shape(idx) => {
                let idx = *idx;
                let writer = self.json_layout_writer(idx, self.json_compact)?;
                let call = self.user_call(writer, vec![w.clone(), v], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // An `unknown` is the one type this cannot write out here: two of
            // its six shapes are made of it, so the switch would have no end.
            // The runtime walks it instead, over the same explicit stack the
            // reader uses, which is what lets a document go back out as deep
            // as it came in.
            // The cell a recursive alias settles on goes here too: it is
            // `unknown`'s six shapes under `unknown`'s own tags, so the loop
            // with the explicit stack walks it unchanged. What it is not is
            // `unknown`, and the described box is the whole of the difference.
            Ty::Unknown | Ty::Any => {
                let described = self.json_described_writer(span)?;
                let call = self.rt_call("ts_json_unknown", vec![w.clone(), v, described], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // The cell holds no box of its own, but what it holds may: an array
            // of another union's values is handed to the walk as boxes, which
            // the program's writer for them writes.
            Ty::Sum(i) if self.a.cell_sum == Some(*i) => {
                let described = self.json_described_writer(span)?;
                let call = self.rt_call("ts_json_unknown", vec![w.clone(), v, described], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // `{}` and `object` hold the described box among `unknown`'s
            // other shapes, and a box is written by the runtime's walk over
            // the types the program boxes, which is `unknown`'s writer. The
            // value is converted to `unknown` first, the two tagging their
            // members differently.
            Ty::Sum(i) if self.a.sums[*i as usize].members.contains(&Ty::Described) => {
                let (rv, t, r) = self.convert(RValue::Use(v), ty.clone(), repr, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, t, r);
                let described = self.json_described_writer(span)?;
                let call = self.rt_call("ts_json_unknown", vec![w.clone(), value, described], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // A discriminated union writes whichever member the layout number
            // in its header says it is, via an outlined per-type writer.
            Ty::Union(_) | Ty::Sum(_) => {
                let writer = self.json_value_writer(ty, self.json_compact)?;
                let key = if self.json_takes_key(ty) {
                    self.json_key_operand()
                } else {
                    Operand::Const(Const::Undef)
                };
                let call = self.user_call(writer, vec![w.clone(), v, key], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // A record's keys are only known at run time, so this walks the
            // table's snapshots rather than a layout. Every entry writes its
            // comma in front of its name, which is what the loop can say and a
            // layout's optional field cannot.
            Ty::Dict(vt) => {
                let vt = (**vt).clone();
                let open =
                    self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                let ka = self.json_snapshot(v.clone(), "ts_record_keys", &Ty::Str, span)?;
                let values = self.record_values(&v, &vt);
                let va = self.json_snapshot(v, values, &vt, span)?;
                let vr = self.a.elem_repr(&vt);
                let len = self.into_temp(
                    RValue::Len(Operand::Copy(Place::Local(ka))),
                    Ty::Num,
                    Repr::Int,
                );
                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let cond = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond, then: body_b, else_: exit });
                self.start(body_b);
                let kv = self.into_temp(
                    RValue::Load(Place::Index {
                        base: ka,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    Ty::Str,
                    Repr::F64,
                );
                let kv_name = kv.clone();
                let vv = self.into_temp(
                    RValue::Load(Place::Index {
                        base: va,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    vt.clone(),
                    vr,
                );
                // An entry whose value has no document is left out, key and
                // all, which has to be known before the key is written.
                let next = self.fresh();
                if let Some(absent) = self.json_value_absent(&vv, &vt, vr, span)? {
                    let write = self.fresh();
                    self.terminate(Term::If { cond: absent, then: next, else_: write });
                    self.start(write);
                }
                let call =
                    self.rt_call("ts_json_key_str", vec![w.clone(), kv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                let outer = std::mem::replace(&mut self.json_key, JsonKey::Held(kv_name));
                let written = self.json_write(w, vv, &vt, vr, span);
                self.json_key = outer;
                written?;
                self.terminate(Term::Goto(next));
                self.start(next);
                self.emit(StmtKind::Assign(
                    Place::Local(idx),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                self.terminate(Term::Goto(head));
                self.start(exit);
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // A class declares its properties once and in one order, and a
            // base's come first because that is the order the constructors
            // assign them in. A `#private` field is not a property, so nothing
            // writes it.
            Ty::Class(cname) => {
                let cname = cname.clone();
                let writer = self.json_class_writer(&cname, self.json_compact)?;
                let key = if self.json_takes_key(ty) {
                    self.json_key_operand()
                } else {
                    Operand::Const(Const::Undef)
                };
                let call = self.user_call(writer, vec![w.clone(), v, key], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                return Ok(());
            }
            // A view is read through a table, and what JSON writes is every
            // property the value it holds has, which is the value's own type:
            // the table's entry for it is that type's writer.
            Ty::Iface(view) => {
                let view = *view;
                self.view_walk(v, view, crate::build::witness::PropertyAccess::Json);
                return Ok(());
            }
            // What a match answers is an array of what each group took, and
            // is written as one: its `index`, `input` and `groups` are
            // properties of an array, which JSON leaves out.
            Ty::MatchResult => return self.json_list(w, v, &Ty::Str.opt(), false, span),
            Ty::TemplateStrings => return self.json_list(w, v, &Ty::Str, false, span),
            Ty::Arguments => return self.json_list(w, v, &Ty::Unknown, true, span),
            // Builtins and internal-slot objects with no own enumerable
            // property to list and no special `toJSON`: `{}`.
            other
                if crate::ty::builtin(other).is_some()
                    || matches!(
                        other,
                        Ty::Map(..)
                            | Ty::Set(_)
                            | Ty::Promise(_)
                            | Ty::Regex
                            | Ty::ReadableStream(_)
                            | Ty::StreamReader(_)
                            | Ty::StreamController(_)
                            | Ty::WritableStream(_)
                            | Ty::StreamWriter(_)
                            | Ty::TransformStream(..)
                            | Ty::TransformController(_)
                            | Ty::Iter(_)
                            | Ty::AsyncGen(_)
                            | Ty::Gen(..)
                            | Ty::AsyncLocalStorage(_)
                            | Ty::Worker(..)
                            | Ty::MessagePort(..)
                            | Ty::MessageChannel(..)
                            | Ty::PortEvent(_)
                            | Ty::Error
                            | Ty::Never
                    ) =>
            {
                let open = self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // Builtin namespaces with no value properties (`console`, `Math`,
            // `JSON`, `Reflect`, `Atomics`, `Intl`, ...) write as `{}`.
            Ty::Module(crate::loader::Dep::Builtin(module))
                if *module != "globalThis"
                    && !crate::api::all().any(|m| m.surface == *module && m.is_property) =>
            {
                let open = self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(open));
                self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int)
            }
            // Other module namespaces (e.g. `globalThis`, `process`, file
            // modules) stop safely at runtime if reached via a witness walk.
            Ty::Module(_) => {
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                let dead = self.fresh();
                self.start(dead);
                return Ok(());
            }
            other => {
                return err(
                    self.file,
                    span,
                    format!("writing a {other} as JSON is not supported yet in the MIR builder"),
                )
            }
        };
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// One property of a layout. A field holding `undefined` takes its name
    /// with it, which is the one place the two nullish values differ.
    fn json_field(
        &mut self,
        w: &Operand,
        base: LocalId,
        index: u32,
        owner: FieldOwner,
        f: &crate::infer::Field,
        // What this property owes in front of its name, where that is known
        // here: `None` leaves the writer to work it out. An optional field
        // that might not be written is what makes the fields after it unable
        // to say whether they are the first, so they go back to asking.
        lead: Option<&str>,
        span: Span,
    ) -> R<()> {
        let load = RValue::Load(Place::Field { base, index, owner });
        let v = self.borrow_temp(load, f.ty.clone(), f.repr, base);
        let outer = std::mem::replace(&mut self.json_key, JsonKey::Name(f.name.clone()));
        let written = self.json_field_value(w, v, f, lead, span);
        self.json_key = outer;
        written
    }

    fn json_field_value(
        &mut self,
        w: &Operand,
        v: Operand,
        f: &crate::infer::Field,
        lead: Option<&str>,
        span: Span,
    ) -> R<()> {
        let boxes = matches!(f.ty.inner(), Ty::Unknown | Ty::Any)
            || matches!(f.ty.inner(), Ty::Sum(i) if self.a.sums[*i as usize].members.contains(&Ty::Described));
        let after = if boxes {
            let (rv, t, r) = self.convert(RValue::Use(v.clone()), f.ty.clone(), f.repr, &Ty::Unknown, Repr::F64);
            let value = self.materialise(rv, t, r);
            let described = self.json_described_writer(span)?;
            let rv = self.rt_call("ts_json_unwritten", vec![value, described], Ty::Bool, Repr::Int);
            let missing = self.into_temp(rv, Ty::Bool, Repr::Int);
            let (skip, write) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: skip, else_: write });
            self.start(write);
            Some(skip)
        } else if self.json_field_may_be_absent(&f.ty) {
            let missing = self.nullish_test(v.clone(), crate::ty::Nullish::UNDEF);
            let (skip, write) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: skip, else_: write });
            self.start(write);
            Some(skip)
        } else {
            None
        };
        // Quoted and escaped here rather than at run time. A layout's names
        // are constants the compiler wrote, so the escape scan over `"id"` on
        // every object of every document is work that never has to happen.
        //
        // Where the separator is known too, the whole of the punctuation is
        // one literal and the writer decides nothing about it.
        let name = match lead {
            Some(sep) => self.intern(&format!("{sep}{}:", json_quoted(&f.name))),
            None => self.intern(&json_quoted(&f.name)),
        };
        let key = Operand::Const(Const::Str(name));
        // A name and a scalar go over together. That is most of a document and
        // it is the one thing the runtime cannot work out for itself: it sees
        // one call where it used to see two, each computing a separator and
        // reserving room for one property.
        let flat = lead.is_some();
        let together = match &f.ty {
            Ty::Num | Ty::NumSet(_) => {
                Some(if flat { "ts_json_lit_num" } else { "ts_json_field_num" })
            }
            Ty::Bool | Ty::BoolLit(_) => {
                Some(if flat { "ts_json_lit_bool" } else { "ts_json_field_bool" })
            }
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                Some(if flat { "ts_json_lit_str" } else { "ts_json_field_str" })
            }
            _ => None,
        };
        if let Some(helper) = together {
            let value = if f.ty.is_num() {
                self.coerce(v, Ty::Num, f.repr, Repr::F64)
            } else {
                v
            };
            let call = self.rt_call(helper, vec![w.clone(), key, value], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
        } else {
            let helper = if flat { "ts_json_lit_key" } else { "ts_json_key" };
            let call = self.rt_call(helper, vec![w.clone(), key], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.json_write(w, v, &f.ty, f.repr, span)?;
        }
        if let Some(skip) = after {
            self.terminate(Term::Goto(skip));
            self.start(skip);
        }
        Ok(())
    }

    /// One of the dense snapshots a record's table keeps, as an array to walk.
    fn json_snapshot(
        &mut self,
        recv: Operand,
        helper: &'static str,
        elem: &Ty,
        span: Span,
    ) -> R<LocalId> {
        let arr = Ty::Array(Arc::new(elem.clone()));
        self.runtime_array(elem, "JSON.stringify", span)?;
        let rv = self.rt_call(helper, vec![recv], arr.clone(), Repr::F64);
        let o = self.into_temp(rv, arr, Repr::F64);
        match o.local() {
            Some(l) => Ok(l),
            None => err(self.file, span, "writing this record as JSON is not supported yet"),
        }
    }

    /// Every element of an array, as a list or as an object keyed by index.
    fn json_list(
        &mut self,
        w: &Operand,
        v: Operand,
        elem: &Ty,
        keyed: bool,
        span: Span,
    ) -> R<()> {
        let Some(base) = v.local() else {
            return err(self.file, span, "writing this array is not supported yet in the MIR builder");
        };
        let open = if keyed { "ts_json_obj_open" } else { "ts_json_arr_open" };
        let call = self.rt_call(open, vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        let tracked = self.json_tracking && !keyed;
        if tracked {
            let ctor = Operand::Const(Const::Str(self.intern("Array")));
            let enter = self.rt_call("ts_json_enter", vec![w.clone(), v.clone(), ctor], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(enter));
        }

        let len = self.into_temp(RValue::Len(v), Ty::Num, Repr::Int);
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let (head, body_b, exit) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });
        self.start(body_b);
        if keyed {
            let at = self.coerce(
                Operand::Copy(Place::Local(idx)),
                Ty::Num,
                Repr::Int,
                Repr::F64,
            );
            let key = self.rt_call("ts_json_index", vec![w.clone(), at], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(key));
        }
        let er = self.elem_r(elem);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let item = self.borrow_temp(load, elem.clone(), er, base);
        if tracked {
            let at = self.rt_call("ts_json_at", vec![w.clone(), Operand::Copy(Place::Local(idx))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(at));
        }
        let outer = std::mem::replace(&mut self.json_key, JsonKey::Index(idx));
        let written = self.json_write(w, item, elem, er, span);
        self.json_key = outer;
        written?;
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));
        self.start(exit);
        if tracked {
            let leave = self.rt_call("ts_json_leave", vec![w.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(leave));
        }
        let close = if keyed { "ts_json_obj_close" } else { "ts_json_arr_close" };
        let call = self.rt_call(close, vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// Whether a value of this type can hold another of the same type, which
    /// is what decides that its writer keeps the path of open objects.
    pub(in crate::build) fn json_recursive(&self, ty: &Ty) -> bool {
        fn reaches(b: &Builder<'_>, from: &Ty, target: &Ty, seen: &mut HashSet<Ty>) -> bool {
            let from = from.inner();
            if from == target {
                return true;
            }
            match from {
                Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) | Ty::Promise(e) => {
                    reaches(b, e, target, seen)
                }
                Ty::ArrayMin(a, _) => reaches(b, a, target, seen),
                Ty::OpenTuple(o) => reaches(b, &o.array, target, seen),
                Ty::Indexed { object, .. } => reaches(b, object, target, seen),
                Ty::Tuple(items) => items.iter().any(|i| reaches(b, i, target, seen)),
                Ty::Sum(u) => {
                    if !seen.insert(from.clone()) {
                        return false;
                    }
                    b.a.sums[*u as usize]
                        .members
                        .iter()
                        .any(|m| reaches(b, m, target, seen))
                }
                Ty::Union(u) => {
                    if !seen.insert(from.clone()) {
                        return false;
                    }
                    b.a.unions[*u as usize]
                        .members
                        .iter()
                        .any(|(_, owner)| reaches(b, &b.a.member_ty(owner), target, seen))
                }
                Ty::Shape(idx) => {
                    if !seen.insert(from.clone()) {
                        return false;
                    }
                    b.json_members(from).iter().any(|t| reaches(b, t, target, seen))
                        || b.a.widened.get(idx).is_some_and(|ws| {
                            ws.iter().any(|w| {
                                *w != *idx
                                    && matches!(b.a.shape_ty(*w), Ty::Shape(_))
                                    && reaches(b, &Ty::Shape(*w), target, seen)
                            })
                        })
                }
                Ty::Class(_) => {
                    if !seen.insert(from.clone()) {
                        return false;
                    }
                    b.json_members(from).iter().any(|t| reaches(b, t, target, seen))
                }
                _ => false,
            }
        }
        let mut seen = HashSet::default();
        if self.json_members(ty).iter().any(|t| reaches(self, t, ty, &mut seen)) {
            return true;
        }
        if let Ty::Shape(idx) = ty
            && let Some(ws) = self.a.widened.get(idx)
        {
            for w in ws.iter() {
                if *w != *idx
                    && matches!(self.a.shape_ty(*w), Ty::Shape(_))
                    && self
                        .json_members(&Ty::Shape(*w))
                        .iter()
                        .any(|t| reaches(self, t, ty, &mut seen))
                {
                    return true;
                }
            }
        }
        false
    }

    /// The types a layout or a class writes: its properties', or what its
    /// `toJSON` answers where it has one.
    fn json_members(&self, ty: &Ty) -> Vec<Ty> {
        match ty {
            Ty::Sum(u) => self.a.sums.get(*u as usize).map(|s| s.members.clone()).unwrap_or_default(),
            Ty::Union(u) => self
                .a
                .unions
                .get(*u as usize)
                .map(|u| u.members.iter().map(|(_, owner)| self.a.member_ty(owner)).collect())
                .unwrap_or_default(),
            Ty::Tuple(items) => items.iter().cloned().collect(),
            Ty::Shape(i) => self.a.shapes.get(*i as usize).map(|s| s.fields.iter().map(|f| f.ty.clone()).collect()).unwrap_or_default(),
            Ty::Class(c) => {
                let Some(ci) = self.a.classes.get(c) else { return Vec::new() };
                match ci.methods.get("toJSON").filter(|s| crate::infer::json_to_json(s)) {
                    Some(sig) => vec![sig.ret.clone()],
                    None => ci.fields.iter().filter(|f| ci.json_field(&f.name)).map(|f| f.ty.clone()).collect(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn json_takes_key(&self, ty: &Ty) -> bool {
        fn check(b: &Builder<'_>, ty: &Ty, seen: &mut HashSet<Ty>) -> bool {
            let ty = ty.inner();
            match ty {
                Ty::Class(c) => b
                    .a
                    .classes
                    .get(c)
                    .and_then(|ci| ci.methods.get("toJSON"))
                    .is_some_and(|s| {
                        crate::infer::json_to_json(s) && !s.rest && !s.params.is_empty()
                    }),
                Ty::Sum(u) => {
                    if !seen.insert(ty.clone()) {
                        return false;
                    }
                    b.a.sums
                        .get(*u as usize)
                        .is_some_and(|s| s.members.iter().any(|m| check(b, m, seen)))
                }
                Ty::Union(u) => {
                    if !seen.insert(ty.clone()) {
                        return false;
                    }
                    b.a.unions.get(*u as usize).is_some_and(|u| {
                        u.members
                            .iter()
                            .any(|(_, owner)| check(b, &b.a.member_ty(owner), seen))
                    })
                }
                _ => false,
            }
        }
        check(self, ty, &mut HashSet::default())
    }

    /// The name the value being written is held under, as a string.
    pub(in crate::build) fn json_key_operand(&mut self) -> Operand {
        match self.json_key.clone() {
            JsonKey::Root => Operand::Const(Const::Str(self.intern(""))),
            JsonKey::Name(name) => Operand::Const(Const::Str(self.intern(&name))),
            JsonKey::Held(key) => key,
            JsonKey::Index(index) => {
                let text = self.rt_call("ts_int_to_str", vec![Operand::Copy(Place::Local(index))], Ty::Str, Repr::F64);
                self.into_temp(text, Ty::Str, Repr::F64)
            }
        }
    }

    /// The function that writes a single layout's own fields without
    /// dispatching over widened layouts.
    fn json_own_layout_writer(&mut self, layout: u32, compact: bool) -> R<String> {
        let key = (layout, compact);
        if let Some(name) = self.json_own_layout_writers.get(&key) {
            return Ok(name.clone());
        }
        let name = if compact {
            format!("ts.json.own_layout.{layout}.c")
        } else {
            format!("ts.json.own_layout.{layout}")
        };
        self.json_own_layout_writers.insert(key, name.clone());
        let span = self.span;
        let recursive = self.json_recursive(&Ty::Shape(layout));
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let w = self.body.new_local(Ty::Undef, Repr::F64, None);
        let v = self.body.new_local(Ty::Shape(layout), Repr::F64, None);
        self.body.params.extend([w, v]);
        let entry = self.fresh();
        self.start_entry(entry);
        let outer = (
            std::mem::replace(&mut self.json_compact, compact),
            std::mem::replace(&mut self.json_tracking, recursive),
            std::mem::replace(&mut self.json_key, JsonKey::Root),
            self.json_defining.take(),
        );
        let w_op = Operand::Copy(Place::Local(w));
        let v_op = Operand::Copy(Place::Local(v));
        if recursive {
            let ctor = Operand::Const(Const::Str(self.intern("Object")));
            let enter = self.rt_call(
                "ts_json_enter",
                vec![w_op.clone(), v_op.clone(), ctor],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(enter));
        }
        let built = self.json_layout(&w_op, &v_op, layout, span);
        if recursive {
            let leave = self.rt_call("ts_json_leave", vec![w_op], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(leave));
        }
        self.terminate(Term::Return(None));
        (self.json_compact, self.json_tracking, self.json_key, self.json_defining) = outer;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        if let Err(e) = built {
            self.json_own_layout_writers.remove(&key);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    /// The function that writes a layout's value, dispatching over any
    /// widened layouts it may hold.
    fn json_layout_writer(&mut self, shape: u32, compact: bool) -> R<String> {
        let has_wider = self.a.widened.get(&shape).is_some_and(|w| {
            w.iter().any(|&x| x != shape && matches!(self.a.shape_ty(x), Ty::Shape(_)))
        });
        if !has_wider {
            return self.json_own_layout_writer(shape, compact);
        }
        let key = (shape, compact);
        if let Some(name) = self.json_layout_writers.get(&key) {
            return Ok(name.clone());
        }
        let name = if compact {
            format!("ts.json.wlayout.{shape}.c")
        } else {
            format!("ts.json.wlayout.{shape}")
        };
        self.json_layout_writers.insert(key, name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::JsonLayoutWriter {
                name: name.clone(),
                shape,
                compact,
            });
            return Ok(name);
        }
        match self.build_json_layout_writer_body(&name, shape, compact) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.json_layout_writers.remove(&key);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_json_layout_writer_body(
        &mut self,
        name: &str,
        shape: u32,
        compact: bool,
    ) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let prev_compact = std::mem::replace(&mut self.json_compact, compact);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let w = self.body.new_local(Ty::Undef, Repr::F64, None);
        let v = self.body.new_local(Ty::Shape(shape), Repr::F64, None);
        self.body.params.extend([w, v]);
        let entry = self.fresh();
        self.start_entry(entry);
        let w_op = Operand::Copy(Place::Local(w));
        let v_op = Operand::Copy(Place::Local(v));
        let built = self.each_widened(&v_op, shape, |b, val, layout| {
            let own = b.json_own_layout_writer(layout, compact)?;
            let call = b.user_call(own, vec![w_op.clone(), val], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
            Ok(())
        });
        self.terminate(Term::Return(None));
        self.json_compact = prev_compact;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Outlined JSON writer for one class type.
    fn json_class_writer(&mut self, cname: &str, compact: bool) -> R<String> {
        let key = (cname.to_string(), compact);
        if let Some(name) = self.json_class_writers.get(&key) {
            return Ok(name.clone());
        }
        let id = self.json_class_writers.len();
        let name = if compact {
            format!("ts.json.class.{id}.c")
        } else {
            format!("ts.json.class.{id}")
        };
        self.json_class_writers.insert(key.clone(), name.clone());
        let span = self.span;
        let ty = Ty::Class(cname.to_string());
        let recursive = self.json_recursive(&ty);
        let takes_key = self.json_takes_key(&ty);
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        self.body.requires_class = Some(cname.to_string());
        let w = self.body.new_local(Ty::Undef, Repr::F64, None);
        let v = self.body.new_local(ty, Repr::F64, None);
        let k = self.body.new_local(Ty::Str.opt(), Repr::F64, None);
        self.body.params.extend([w, v, k]);
        let entry = self.fresh();
        self.start_entry(entry);
        let outer = (
            std::mem::replace(&mut self.json_compact, compact),
            std::mem::replace(&mut self.json_tracking, recursive),
            std::mem::replace(
                &mut self.json_key,
                if takes_key {
                    JsonKey::Held(Operand::Copy(Place::Local(k)))
                } else {
                    JsonKey::Root
                },
            ),
            self.json_defining.take(),
        );
        let w_op = Operand::Copy(Place::Local(w));
        let v_op = Operand::Copy(Place::Local(v));
        if recursive {
            let ctor_name = cname.rsplit('.').next().unwrap_or(cname).to_string();
            let ctor = Operand::Const(Const::Str(self.intern(&ctor_name)));
            let enter = self.rt_call(
                "ts_json_enter",
                vec![w_op.clone(), v_op.clone(), ctor],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(enter));
        }
        let built = self.json_class_body(&w_op, v_op, cname, span);
        if recursive {
            let leave = self.rt_call("ts_json_leave", vec![w_op], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(leave));
        }
        self.terminate(Term::Return(None));
        (self.json_compact, self.json_tracking, self.json_key, self.json_defining) = outer;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        if let Err(e) = built {
            self.json_class_writers.remove(&key);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    fn json_class_body(&mut self, w: &Operand, v: Operand, cname: &str, span: Span) -> R<()> {
        let Some(ci) = self.a.classes.get(cname).cloned() else {
            return err(self.file, span, format!("unknown class `{cname}`"));
        };
        // A class with a `toJSON` writes what that answers, which is
        // the standard's rule and how a class says what it looks
        // like serialised. Through the vtable, so a subclass's own
        // answer is the one written.
        if let Some(sig) = ci.methods.get("toJSON").filter(|s| crate::infer::json_to_json(s)).cloned() {
            let slot = crate::infer::VSlot::Method("toJSON".into());
            let callee = self.method_callee(cname, &slot, v.clone(), &sig.ll_name);
            let mut args = vec![v];
            // The name the value is written under, which is what the
            // standard hands `toJSON`: `""` for the document itself
            // and the index as a string for an element.
            let keyed = !sig.rest && !sig.params.is_empty();
            if keyed {
                let key = self.json_key_operand();
                let (key, _, _) = self.convert(RValue::Use(key), Ty::Str, Repr::F64, &sig.params[0], sig.param_repr[0]);
                let key = self.materialise(key, sig.params[0].clone(), sig.param_repr[0]);
                args.push(key);
            }
            if !sig.rest && !sig.params.is_empty() {
                self.pad_argument_slots(&mut args, &sig.params, &sig.param_repr);
                args.push(Operand::Const(Const::Int(i64::from(keyed))));
            }
            let rv = self.call_with(callee, args, sig.ret.clone(), sig.ret_repr);
            let out = self.into_temp(rv, sig.ret.clone(), sig.ret_repr);
            return self.json_write(w, out, &sig.ret, sig.ret_repr, span);
        }
        let done_bb = if ci.instance_proto.is_some()
            && let Some((_, desc_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Described)
        {
            let key = Operand::Const(Const::Str(self.intern("toJSON")));
            let prop = self.class_instance_proto_get(&v, cname, key)?;
            let is_fn = self.into_temp(
                RValue::DescIs {
                    value: prop.clone(),
                    ask: crate::mir::DescAsk::Word("function"),
                    tag: desc_tag,
                },
                Ty::Bool,
                Repr::Int,
            );
            let (call_bb, fields_bb, done_bb) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_fn, then: call_bb, else_: fields_bb });
            self.start(call_bb);
            let cty = Ty::Class(cname.to_string());
            let this_unk = if self.can_widen_to_unknown(&cty) {
                let (trv, tt, tr) = self.convert(RValue::Use(v.clone()), cty, Repr::F64, &Ty::Unknown, Repr::F64);
                self.materialise(trv, tt, tr)
            } else {
                Operand::Const(Const::Undef)
            };
            let json_key = self.json_key_operand();
            let (krv, kt, kr) = self.convert(RValue::Use(json_key), Ty::Str, Repr::F64, &Ty::Unknown, Repr::F64);
            let key_unk = self.materialise(krv, kt, kr);
            let helper = self.unknown_fn_caller(1)?;
            let rv = self.user_call(helper, vec![prop, this_unk, key_unk], Ty::Unknown, Repr::F64);
            let out = self.into_temp(rv, Ty::Unknown, Repr::F64);
            self.json_write(w, out, &Ty::Unknown, Repr::F64, span)?;
            self.terminate(Term::Goto(done_bb));
            self.start(fields_bb);
            Some(done_bb)
        } else {
            None
        };
        let Some(base) = v.local() else {
            return err(self.file, span, "writing this object is not supported yet in the MIR builder");
        };
        let open = self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(open));
        let mut lead = self.json_compact.then_some("");
        for (i, f) in ci.fields.iter().enumerate() {
            if f.name == crate::infer::INSTANCE_PROTO_FIELD || !ci.json_field(&f.name) || json_field_unwritten(&f.ty) {
                continue;
            }
            let f = f.clone();
            let skips = self.json_field_may_be_absent(&f.ty);
            self.json_field(
                w,
                base,
                i as u32,
                FieldOwner::Class(cname.to_string()),
                &f,
                lead,
                span,
            )?;
            lead = if skips { None } else { lead.map(|_| ",") };
        }
        let close = self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(close));
        if let Some(done_bb) = done_bb {
            self.terminate(Term::Goto(done_bb));
            self.start(done_bb);
        }
        Ok(())
    }

    /// Outlined JSON writer for composite types (`Sum`, `Union`, `Tuple`).
    fn json_value_writer(&mut self, ty: &Ty, compact: bool) -> R<String> {
        let key = (ty.clone(), compact);
        if let Some(name) = self.json_value_writers.get(&key) {
            return Ok(name.clone());
        }
        let id = self.json_value_writers.len();
        let name = if compact {
            format!("ts.json.val.{id}.c")
        } else {
            format!("ts.json.val.{id}")
        };
        self.json_value_writers.insert(key.clone(), name.clone());
        let span = self.span;
        let recursive = self.json_recursive(ty);
        let takes_key = self.json_takes_key(ty);
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let w = self.body.new_local(Ty::Undef, Repr::F64, None);
        let v = self.body.new_local(ty.clone(), Repr::F64, None);
        let k = self.body.new_local(Ty::Str.opt(), Repr::F64, None);
        self.body.params.extend([w, v, k]);
        let entry = self.fresh();
        self.start_entry(entry);
        let outer = (
            std::mem::replace(&mut self.json_compact, compact),
            std::mem::replace(&mut self.json_tracking, recursive),
            std::mem::replace(
                &mut self.json_key,
                if takes_key {
                    JsonKey::Held(Operand::Copy(Place::Local(k)))
                } else {
                    JsonKey::Root
                },
            ),
            self.json_defining.take(),
        );
        let w_op = Operand::Copy(Place::Local(w));
        let v_op = Operand::Copy(Place::Local(v));
        let is_tuple = matches!(ty, Ty::Tuple(_));
        if recursive && is_tuple {
            let ctor = Operand::Const(Const::Str(self.intern("Array")));
            let enter = self.rt_call(
                "ts_json_enter",
                vec![w_op.clone(), v_op.clone(), ctor],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(enter));
        }
        let built = match ty {
            Ty::Tuple(items) => self.json_tuple_body(&w_op, v_op, items, span),
            Ty::Union(_) => self.json_union_body(&w_op, v_op, ty, span),
            Ty::Sum(_) => self.json_sum_body(&w_op, v_op, ty, span),
            _ => unreachable!("json_value_writer called on unexpected type {ty}"),
        };
        if recursive && is_tuple {
            let leave = self.rt_call("ts_json_leave", vec![w_op], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(leave));
        }
        self.terminate(Term::Return(None));
        (self.json_compact, self.json_tracking, self.json_key, self.json_defining) = outer;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        if let Err(e) = built {
            self.json_value_writers.remove(&key);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    fn json_tuple_body(
        &mut self,
        w: &Operand,
        v: Operand,
        items: &crate::ty::TupleTy,
        span: Span,
    ) -> R<()> {
        let Some(base) = v.local() else {
            return err(self.file, span, "writing this tuple is not supported yet in the MIR builder");
        };
        let open = self.rt_call("ts_json_arr_open", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(open));
        let tracked = self.json_tracking;
        self.walk_tuple(&v, items, |b, idx, ty, load| {
            if tracked {
                let at = b.rt_call(
                    "ts_json_at",
                    vec![w.clone(), Operand::Const(Const::Int(idx as i64))],
                    Ty::Void,
                    Repr::Int,
                );
                b.emit(StmtKind::Eval(at));
            }
            let field = b.borrow_temp(load, ty.clone(), Repr::F64, base);
            let outer = std::mem::replace(&mut b.json_key, JsonKey::Name(idx.to_string()));
            let written = b.json_write(w, field, ty, Repr::F64, span);
            b.json_key = outer;
            written
        })?;
        let close = self.rt_call("ts_json_arr_close", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(close));
        Ok(())
    }

    fn json_union_body(&mut self, w: &Operand, v: Operand, of: &Ty, span: Span) -> R<()> {
        self.dispatch_members(v, of, Ty::Void, Repr::Int, span, |b, value, member| {
            b.json_write(w, value, &member, Repr::F64, span)?;
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        })?;
        Ok(())
    }

    fn json_sum_body(&mut self, w: &Operand, v: Operand, of: &Ty, span: Span) -> R<()> {
        let members = self.a.tagged_members(of).unwrap_or_default();
        // `undefined` is the null pointer, and the standard drops a
        // property whose value is one. Nothing here can drop the key
        // that was already written, so it writes `null`, which is what
        // `JSON.stringify` does for an array element too.
        let tag = self.into_temp(RValue::SumTag(v.clone()), Ty::Num, Repr::Int);
        let join = self.fresh();
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
        for m in &members {
            let Some((_, t)) = self.a.slot_of(of, m) else { continue };
            let b = self.fresh();
            arms.push((Const::Int(i64::from(t)), b));
            plan.push((b, m.clone()));
        }
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: tag, arms, default });
        for (b, m) in plan {
            self.start(b);
            if m == Ty::Null {
                let call = self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
            } else {
                // A member comes out of the cell in the form it went
                // in, and a `number` goes in as a double.
                let mr = Repr::F64;
                let inner = self.into_temp(self.sum_get(of, &m, v.clone()), m.clone(), mr);
                self.json_write(w, inner, &m, mr, span)?;
            }
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        let call = self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }
}

/// The name a value being written is held under, kept so that it costs
/// nothing until a `toJSON` that takes one asks.
#[derive(Clone)]
pub enum JsonKey {
    Root,
    Name(String),
    Index(LocalId),
    Held(Operand),
}

pub fn stringify<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.json_stringify(cx.call, cx.span)
}

/// `JSON.parse(text)`.
///
/// One call, and the type is the whole of what makes it one: an `unknown` is a
/// tagged pointer, so the reader builds the document into the same
/// representation the compiler emits for a sum and nothing translates between
/// them afterwards.
///
/// A reviver is `json_parse_revived`, and a document wanted at a type never
/// reaches here: `json_parse_as` reads it into that type where it is written.
/// `JSON.isRawJSON(x)`.
///
/// The brand is the type, so for everything the checker can name this folds:
/// a `RawJSON` is one and nothing else is. An `unknown` is the one shape that
/// cannot be answered here, the value having crossed a boundary, and there the
/// described box carries the id that says which type went in.
pub fn is_raw<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
    };
    let (rv, at, r) = b.expr(e)?;
    let v = b.materialise(rv, at.clone(), r);
    if at.inner() == &Ty::Unknown {
        let tag = b.desc_tag(&Ty::Unknown);
        let ask = crate::mir::DescAsk::builtin(Ty::RawJson);
        return Ok((RValue::DescIs { value: v, ask, tag }, Ty::Bool, Repr::Int));
    }
    let answer = at.inner() == &Ty::RawJson;
    Ok((RValue::Use(Operand::Const(Const::Bool(answer))), Ty::Bool, Repr::Int))
}

pub fn parse<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`JSON.parse` needs a document");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let text = b.materialise(rv, ty, repr);
    if let Some(reviver) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        return b.json_parse_revived(text, reviver);
    }
    Ok((b.rt_call("ts_json_parse", vec![text], Ty::Unknown, Repr::F64), Ty::Unknown, Repr::F64))
}

/// What `JSON.stringify`'s third argument settled: the two the runtime takes
/// and whether the walk may use the compact separators.
///
/// One value rather than three arguments because the writer is now called
/// twice, once on each side of the branch an absent value takes.
#[derive(Clone)]
struct Spacing {
    num: Operand,
    text: Operand,
    compact: bool,
}

impl<'a> Builder<'a> {
    /// A layout's value as an object, in the order this value defined its
    /// properties rather than the order the layout holds them in. Those
    /// differ because a layout is shared between every spelling of the same
    /// fields, and JSON key order is observable.
    fn json_layout(&mut self, w: &Operand, v: &Operand, idx: u32, span: Span) -> R<()> {
        let Some(sh) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        let Some(base) = v.local() else {
            return err(self.file, span, "writing this object is not supported yet in the MIR builder");
        };
        let open = self.rt_call("ts_json_obj_open", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(open));
        // A property can say what it owes in front of its name only while
        // every property before it is certain to have been written. The first
        // optional one ends that, because whether the next is the first in the
        // object then depends on the run.
        self.each_key_order(base, idx, |b, entry| {
            let (keys, whole) = match entry {
                Entry::Declared(keys, whole) => (keys, whole),
                Entry::Other { key, value } => return b.json_other(w, key, value, span),
            };
            let mut lead = (whole && b.json_compact).then_some("");
            for name in keys {
                let Some(i) = sh.fields.iter().position(|f| &f.name == name) else { continue };
                let f = sh.fields[i].clone();
                // A property behind a getter is written as what the getter
                // answers, called with the object, and one with only a
                // setter reads `undefined` and is left out.
                if let Some((getter, property)) = crate::infer::accessor_half(&f.name) {
                    let Some(answer) = sh.accessor(true, property).map(|(_, sig)| sig.ret.clone()).filter(|_| getter) else {
                        continue;
                    };
                    let (rv, ty, repr) = b.member_value(v.clone(), &Ty::Shape(idx), property, &answer)?;
                    let value = b.materialise(rv, ty.clone(), repr);
                    let read = crate::infer::Field { optional: false, name: property.to_string(), ty, repr };
                    let outer = std::mem::replace(&mut b.json_key, JsonKey::Name(read.name.clone()));
                    let written = b.json_field_value(w, value, &read, None, span);
                    b.json_key = outer;
                    written?;
                    lead = None;
                    continue;
                }
                if json_field_unwritten(&f.ty) {
                    continue;
                }
                let skips = b.json_field_may_be_absent(&f.ty);
                b.json_field(w, base, i as u32, FieldOwner::Shape(idx), &f, lead, span)?;
                lead = if skips { None } else { lead.map(|_| ",") };
            }
            Ok(())
        })?;
        let close = self.rt_call("ts_json_obj_close", vec![w.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(close));
        Ok(())
    }

    /// A property a value has that its type does not declare, written as a
    /// record's entry is: the name is data, and one holding `undefined` is
    /// left out as a field holding it is.
    fn json_other(&mut self, w: &Operand, key: Operand, value: Operand, span: Span) -> R<()> {
        let missing = self.is_undefined(value.clone(), &Ty::Unknown);
        let (write, skip) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: missing, then: skip, else_: write });
        self.start(write);
        let name = self.rt_call("ts_json_key_str", vec![w.clone(), key.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(name));
        let outer = std::mem::replace(&mut self.json_key, JsonKey::Held(key));
        let written = self.json_write(w, value, &Ty::Unknown, Repr::F64, span);
        self.json_key = outer;
        written?;
        self.terminate(Term::Goto(skip));
        self.start(skip);
        Ok(())
    }

    /// The function the runtime's walk of an `unknown` calls for a described
    /// box, which holds a value of a type the program boxed: a switch over
    /// those types, each written as `JSON.stringify` of one is. Null where the
    /// program boxes nothing the writer can write, and the walk then stops the
    /// program by name as it always did.
    pub(in crate::build) fn json_described_writer(&mut self, _span: Span) -> R<Operand> {
        let types = self.a.json_described.clone();
        if types.is_empty() && !self.a.described.iter().any(json_field_unwritten) {
            return Ok(Operand::Const(Const::Null));
        }
        if let Some(name) = &self.json_described {
            return Ok(Operand::Const(Const::FnRef(name.clone())));
        }
        let name = "ts.json.described".to_string();
        self.json_described = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::JsonDescribedWriter {
                name: name.clone(),
                compact: false,
            });
            return Ok(Operand::Const(Const::FnRef(name)));
        }
        match self.build_json_described_writer_body(&name, false) {
            Ok(body) => {
                self.extra.push(body);
                Ok(Operand::Const(Const::FnRef(name)))
            }
            Err(e) => {
                self.json_described = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_json_described_writer_body(&mut self, name: &str, compact: bool) -> R<Body> {
        let types = self.a.json_described.clone();
        let span = self.span;
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        // Asked with no writer, it answers whether the box has a document at
        // all, before the walk writes the key a property would sit under: a
        // function and a symbol have none, and the standard leaves the
        // property out. In an array's slot the same box is `null`.
        self.body = Body::new(name.to_string(), (Ty::Bool, Repr::Int));
        let w = self.body.new_local(Ty::Undef, Repr::F64, None);
        self.body.params.push(w);
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(value);
        let entry = self.fresh();
        self.start_entry(entry);
        // The writer's own state decides every separator here, since this is
        // reached from inside a walk this body cannot see the start of.
        let outer = (
            std::mem::replace(&mut self.json_compact, compact),
            std::mem::replace(&mut self.json_tracking, false),
            std::mem::replace(&mut self.json_key, JsonKey::Root),
            self.json_defining.take(),
        );
        let built = (|| -> R<()> {
            let (w, value) = (Operand::Copy(Place::Local(w)), Operand::Copy(Place::Local(value)));
            let probe = self.into_temp(RValue::Binary(BinOp::Eq, w.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (asked, write) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: probe, then: asked, else_: write });
            self.start(asked);
            let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
            let written = self.fresh();
            let mut unwritten: Option<BlockId> = None;
            let unwritten_ids: Vec<i64> = self
                .described_ids_slice()
                .iter()
                .enumerate()
                .filter(|(_, ty)| self.desc_allowed(ty) && json_field_unwritten(ty))
                .map(|(i, _)| i as i64)
                .collect();
            let arms: Vec<(Const, BlockId)> = if unwritten_ids.is_empty() {
                Vec::new()
            } else {
                let bb = self.fresh();
                unwritten = Some(bb);
                unwritten_ids.into_iter().map(|i| (Const::Int(i), bb)).collect()
            };
            self.terminate(Term::Switch { scrutinee: id, arms, default: written });
            self.start(written);
            self.terminate(Term::Return(Some(Operand::Const(Const::Bool(true)))));
            if let Some(bb) = unwritten {
                self.start(bb);
                self.terminate(Term::Return(Some(Operand::Const(Const::Bool(false)))));
            }
            self.start(write);
            let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
            let (join, default) = (self.fresh(), self.fresh());
            let matched: Vec<(usize, Ty)> = self
                .described_ids_slice()
                .iter()
                .enumerate()
                .filter(|(_, ty)| {
                    self.desc_allowed(ty) && (types.contains(ty) || json_field_unwritten(ty))
                })
                .map(|(i, ty)| (i, ty.clone()))
                .collect();
            let mut arms: Vec<(Const, BlockId)> = Vec::new();
            let mut plan: Vec<(BlockId, Ty)> = Vec::new();
            let mut write_null: Option<BlockId> = None;
            for (i, ty) in matched {
                if json_field_unwritten(&ty) {
                    let bb = *write_null.get_or_insert_with(|| self.fresh());
                    arms.push((Const::Int(i as i64), bb));
                } else {
                    let b = self.fresh();
                    arms.push((Const::Int(i as i64), b));
                    plan.push((b, ty));
                }
            }
            self.terminate(Term::Switch { scrutinee: id, arms, default });
            if let Some(bb) = write_null {
                self.start(bb);
                let call = self.rt_call("ts_json_null", vec![w.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Goto(join));
            }
            for (b, ty) in plan {
                self.start(b);
                let raw = RValue::SumGet {
                    value: value.clone(),
                    ty: ty.clone(),
                    slot: crate::ty::SumSlot::Desc,
                };
                let raw = self.into_temp(raw, ty.clone(), Repr::F64);
                self.json_write(&w, raw, &ty, Repr::F64, span)?;
                self.terminate(Term::Goto(join));
            }
            self.start(default);
            let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Goto(join));
            self.start(join);
            Ok(())
        })();
        (self.json_compact, self.json_tracking, self.json_key, self.json_defining) = outer;
        self.terminate(Term::Return(Some(Operand::Const(Const::Bool(true)))));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Whether a record's value has no document, which leaves its entry out:
    /// `undefined`, a function and a symbol, and a box holding either of the
    /// last two, which the program's writer for boxes is asked about.
    fn json_value_absent(&mut self, v: &Operand, vt: &Ty, vr: Repr, span: Span) -> R<Option<Operand>> {
        if json_field_unwritten(vt) {
            return Ok(Some(Operand::Const(Const::Bool(true))));
        }
        let boxes = |b: &Self, t: &Ty| match t.inner() {
            Ty::Unknown | Ty::Any => true,
            Ty::Sum(i) => b.a.sums[*i as usize].members.contains(&Ty::Described),
            _ => false,
        };
        if boxes(self, vt) {
            let (rv, t, r) = self.convert(RValue::Use(v.clone()), vt.clone(), vr, &Ty::Unknown, Repr::F64);
            let value = self.materialise(rv, t, r);
            let described = self.json_described_writer(span)?;
            let rv = self.rt_call("ts_json_unwritten", vec![value, described], Ty::Bool, Repr::Int);
            return Ok(Some(self.into_temp(rv, Ty::Bool, Repr::Int)));
        }
        if vt.nullish().is_some_and(|n| n.undef) {
            return Ok(Some(self.is_undefined(v.clone(), vt)));
        }
        Ok(None)
    }

    /// Nullish assertions keep their operand's sentinel, so even a field narrowed
    /// to `null` can contain undefined. Dynamic `unknown`/`any` fields may also
    /// hold `undefined`, a function, or a symbol and therefore omit the key.
    fn json_field_may_be_absent(&self, ty: &Ty) -> bool {
        matches!(ty.inner(), Ty::Null | Ty::Undef | Ty::Unknown | Ty::Any)
            || ty.nullish().is_some_and(|n| n.undef)
            || matches!(ty.inner(), Ty::Sum(i) if self.a.sums[*i as usize].members.contains(&Ty::Described))
    }
}

/// A property whose value has no document, which the standard leaves out of
/// the object: a function and a symbol.
pub(super) fn json_field_unwritten(ty: &Ty) -> bool {
    matches!(ty.inner(), Ty::Fn(_) | Ty::Symbol | Ty::UniqueSym(_) | Ty::Void)
}
