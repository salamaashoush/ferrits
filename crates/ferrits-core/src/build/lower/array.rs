//! `Array.prototype`, and the iteration its methods share.

use std::sync::Arc;
use super::super::*;
use super::{Args, Cx, Passed};

/// `Array.prototype.toString` held as a value (`Array.prototype.toString.call(x)`).
pub fn proto_to_string_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`Array.prototype.toString` needs a receiver");
    };
    let out = b.temp(Ty::Str, Repr::F64);
    let join = b.fresh();
    let is_nullish = b.is_nullish(recv.clone(), &Ty::Unknown);
    let (bad, check) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond: is_nullish, then: bad, else_: check });
    b.start(bad);
    let msg = Operand::Const(Const::Str(b.intern("Cannot convert undefined or null to object")));
    let throws = b.rt_call("ts_type_error", vec![msg], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(throws));
    b.terminate(Term::Unreachable);
    b.start(check);
    let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
    let comma = Operand::Const(Const::Str(b.intern(",")));
    if let Some((_, arr_tag)) = b.a.slot_of(&Ty::Unknown, &arr_ty) {
        let tag = b.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
        let is_arr = b.into_temp(
            RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(arr_tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let (hit, fallback) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_arr, then: hit, else_: fallback });
        b.start(hit);
        let arr = b.tagged_member_read(&Ty::Unknown, &arr_ty, recv.clone(), Repr::F64);
        let joined = b.join_op(arr, &Ty::Unknown, Repr::F64, comma, span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(joined)));
        b.terminate(Term::Goto(join));
        b.start(fallback);
    }
    // Per ES2024 23.1.3.35: fall back to `Object.prototype.toString.call(this)`.
    let (rv, _, _) = super::object::proto_to_string_value(b, values, span)?;
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64))
}

/// `Array.prototype[Symbol.iterator]` (`values`) held as a value.
pub fn proto_values_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, _, _)) = values.first() else {
        return err(b.file, span, "`Array.prototype[Symbol.iterator]` needs a receiver");
    };
    let iter_ty = Ty::Iter(Arc::new(Ty::Unknown));
    let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
    let out = b.temp(iter_ty.clone(), Repr::F64);
    let join = b.fresh();
    let is_nullish = b.is_nullish(recv.clone(), &Ty::Unknown);
    let (bad, check) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond: is_nullish, then: bad, else_: check });
    b.start(bad);
    let msg = Operand::Const(Const::Str(b.intern("Cannot convert undefined or null to object")));
    let throws = b.rt_call("ts_type_error", vec![msg], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(throws));
    b.terminate(Term::Unreachable);
    b.start(check);
    if let Some((_, arr_tag)) = b.a.slot_of(&Ty::Unknown, &arr_ty) {
        let tag = b.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
        let is_arr = b.into_temp(
            RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(arr_tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let (hit, other) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_arr, then: hit, else_: other });
        b.start(hit);
        let arr = b.tagged_member_read(&Ty::Unknown, &arr_ty, recv.clone(), Repr::F64);
        let iter = b.rt_call("ts_iter_new", vec![arr], iter_ty.clone(), Repr::F64);
        b.emit(StmtKind::Assign(Place::Local(out), iter));
        b.terminate(Term::Goto(join));
        b.start(other);
    }
    let empty = b.into_temp(
        RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: vec![], on_stack: false },
        arr_ty,
        Repr::F64,
    );
    let iter = b.rt_call("ts_iter_new", vec![empty], iter_ty.clone(), Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), iter));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), iter_ty, Repr::F64))
}

/// `Array.isArray(x)` lowered via `Args`, serving first-class `Array.isArray`
/// function values as well as table dispatch.
pub fn is_array<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.at(0) else {
        return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
    };
    let (val, ty) = match arg {
        Passed::Written(e) => {
            let (rv, t, r) = b.expr(e)?;
            (b.materialise(rv, t.clone(), r), t)
        }
        Passed::Held(v, t, _) => (v.clone(), t.clone()),
    };
    b.is_array_value(val, &ty)
}

impl<'a> Builder<'a> {
    pub(in crate::build) fn array_method(
        &mut self,
        prop: &str,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let elem_repr = self.elem_r(elem);
        // `flatMap` is `map` and then one level of `flat`, and which of the two
        // it needs is what the callback's return type says: a callback
        // answering `U` has nothing to flatten and one answering `U[]` has
        // exactly one level. The checker settled that, so there is no test at
        // run time.
        if prop == "flatMap" {
            let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, span, "`flatMap` needs a callback");
            };
            let inner = match self.node_ty(cb.node_id()).inner().clone() {
                Ty::Fn(f) => f.ret.inner().clone(),
                _ => return err(self.file, span, "`flatMap` needs a function"),
            };
            let Ty::Array(_) = inner.inner() else {
                return self.array_iter("map", recv, elem, c, ty, repr, span);
            };
            let mapped_ty = Ty::Array(Arc::new(inner));
            let (mrv, _, _) = self.array_iter("map", recv, elem, c, mapped_ty.clone(), repr, span)?;
            let mapped = self.materialise(mrv, mapped_ty, repr);
            let out_elem = ty.inner().clone().into_elem().unwrap_or(Ty::Num);
            let out_repr = self.elem_r(&out_elem);
            let (size, _) = out_elem.layout(out_repr, self.a.target);
            let rv = self.rt_call(
                "ts_array_flat",
                vec![
                    mapped,
                    Operand::Const(Const::F64(1f64.to_bits())),
                    Operand::Const(Const::Int(size as i64)),
                    elem_ops_operand(&out_elem),
                ],
                ty.clone(),
                repr,
            );
            return Ok((rv, ty, repr));
        }
        if prop == "forEach"
            && c.arguments.len() == 1
            && let Some(base) = recv.local()
            && let recv_ty = self.body.locals[base as usize].ty.clone()
            && matches!(recv_ty.inner(), Ty::Array(_))
            && let Some(cb) = c.arguments[0].as_expression()
            && self.inlinable_foreach_callback_for(cb, elem, &recv_ty)
        {
            let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
            let idx = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
            let (head, check_b, body_b, step_b, done_b) =
                (self.fresh(), self.fresh(), self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::Goto(head));
            self.start(head);
            let cond = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond, then: check_b, else_: done_b });
            self.start(check_b);
            let cur_len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
            let in_bounds = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), cur_len),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: in_bounds, then: body_b, else_: step_b });
            self.start(body_b);
            let item = self.into_temp(
                RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(idx))) }),
                elem.clone(),
                elem_repr,
            );
            let feed = [
                (item, elem.clone(), elem_repr),
                (Operand::Copy(Place::Local(idx)), Ty::Num, Repr::Int),
                (recv, recv_ty, Repr::F64),
            ];
            self.inline_foreach_body(cb, &feed, None)?;
            self.terminate(Term::Goto(step_b));
            self.start(step_b);
            let next = self.into_temp(
                RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
                Ty::Num,
                Repr::Int,
            );
            self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(next)));
            self.terminate(Term::Goto(head));
            self.start(done_b);
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }
        if matches!(
            prop,
            "map"
                | "filter"
                | "reduce"
                | "reduceRight"
                | "forEach"
                | "some"
                | "every"
                | "findIndex"
                | "find"
                | "findLast"
                | "findLastIndex"
        ) {
            return self.array_iter(prop, recv, elem, c, ty, repr, span);
        }
        match prop {
            "push" => {
                // The runtime grows the array and returns the slot to fill, so
                // the value is written through that pointer.
                let mut last = None;
                for arg in &c.arguments {
                    // `out.push(...xs)` is the loop it means. The length is
                    // not known when the call is compiled, which is why a
                    // spread into an arbitrary call is still refused; `push`
                    // is the one that has somewhere to put them one at a time.
                    if let Argument::SpreadElement(sp) = arg {
                        self.append_spread(sp, &recv, elem, elem_repr)?;
                        last = Some(());
                        continue;
                    }
                    let Some(e) = arg.as_expression() else {
                        return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
                    };
                    let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    let written = self.node_ty(e.node_id());
                    self.covariant_guard(&recv, elem, &v, Some(&written));
                    self.push_array(&recv, v, elem, elem_repr);
                    last = Some(());
                }
                let _ = last;
                Ok((RValue::Len(recv), Ty::Num, Repr::Int))
            }
            // The same shape as `push`, at the other end. The runtime moves
            // the payload up and hands back the slot that opened at the front.
            "unshift" => {
                // The arguments run in the order written and go in from the
                // last, which is what leaves them at the front in that order.
                // A spread's count is known only when it runs, so with one
                // they are gathered first and walked backwards.
                if c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
                    let items = self.rest_array(c, 0, elem, elem_repr)?;
                    self.unshift_all(&recv, items, elem, elem_repr);
                    return Ok((RValue::Len(recv), Ty::Num, Repr::Int));
                }
                let mut values = Vec::new();
                for arg in &c.arguments {
                    let Some(e) = arg.as_expression() else {
                        return err(self.file, span, "this argument form is not supported");
                    };
                    let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    let written = self.node_ty(e.node_id());
                    self.covariant_guard(&recv, elem, &v, Some(&written));
                    values.push(v);
                }
                for v in values.into_iter().rev() {
                    self.unshift_one(&recv, v, elem, elem_repr);
                }
                Ok((RValue::Len(recv), Ty::Num, Repr::Int))
            }
            "pop" | "shift" => {
                // The runtime hands back the payload pointer for an empty
                // array rather than null, and expects the length to have been
                // checked first. That check is what makes the result
                // `T | undefined`, so it happens before the call and not after.
                let helper: &'static str =
                    if prop == "pop" { "ts_array_pop_slot" } else { "ts_array_shift_slot" };
                let out = self.temp(ty.clone(), repr);
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let have = self.into_temp(
                    RValue::Binary(BinOp::Gt, len, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let hit = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: have, then: hit, else_: miss });

                self.start(hit);
                let slot = self.slot_temp(elem.clone(), elem_repr, &recv);
                let call = self.rt_call(helper, vec![recv], elem.clone(), elem_repr);
                self.emit(StmtKind::Assign(Place::Local(slot), call));
                let got = RValue::Use(Operand::Move(Place::Cell(slot)));
                let (conv, _, _) = self.convert(got, elem.clone(), elem_repr, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                let miss_rv = if ty.is_opt() || matches!(ty, Ty::Unknown | Ty::Any | Ty::Undef | Ty::Sum(_)) {
                    self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr).0
                } else {
                    RValue::Use(zero_of(&ty, repr))
                };
                self.emit(StmtKind::Assign(Place::Local(out), miss_rv));
                self.terminate(Term::Goto(join));

                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            // `at(i)`, whose whole reason to exist beside `a[i]` is that a
            // negative index counts from the end, and whose answer is
            // `T | undefined` because it checks the bounds rather than leaving
            // a read past them to the payload.
            "at" => {
                let Some(base) = recv.local() else {
                    return err(self.file, span, "`at` on this expression is not supported yet in the MIR builder");
                };
                let want = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::Int)?;
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::Int(0)),
                };
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let wrapped = self.into_temp(
                    RValue::Binary(BinOp::Add, want.clone(), len.clone()),
                    Ty::Num,
                    Repr::Int,
                );
                let below = self.into_temp(
                    RValue::Binary(BinOp::Lt, want.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let idx = self.temp(Ty::Num, Repr::Int);
                let from_end = self.fresh();
                let from_start = self.fresh();
                let checked = self.fresh();
                self.terminate(Term::If { cond: below, then: from_end, else_: from_start });

                self.start(from_end);
                self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(wrapped)));
                self.terminate(Term::Goto(checked));

                self.start(from_start);
                self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(want)));
                self.terminate(Term::Goto(checked));

                self.start(checked);
                // Both ends in one test: an index that wrapped past the front
                // is still negative, and one past the back was never wrapped.
                let at = Operand::Copy(Place::Local(idx));
                let low = self.into_temp(
                    RValue::Binary(BinOp::Ge, at.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let out = self.temp(ty.clone(), repr);
                let upper = self.fresh();
                let hit = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                // Two tests rather than one conjunction, so that an index below
                // the front never reaches the load at all.
                self.terminate(Term::If { cond: low, then: upper, else_: miss });

                self.start(upper);
                let high = self.into_temp(
                    RValue::Binary(BinOp::Lt, at.clone(), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: high, then: hit, else_: miss });

                self.start(hit);
                let got = RValue::Load(Place::Index { base, index: Box::new(at) });
                let (conv, _, _) = self.convert(got, elem.clone(), elem_repr, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));

                self.start(miss);
                let miss_rv = if ty.is_opt() || matches!(ty, Ty::Unknown | Ty::Any | Ty::Undef | Ty::Sum(_)) {
                    self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr).0
                } else {
                    RValue::Use(zero_of(&ty, repr))
                };
                self.emit(StmtKind::Assign(Place::Local(out), miss_rv));
                self.terminate(Term::Goto(join));

                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            // Every level down, from one helper: only the innermost array
            // holds the values, so the size and counting of the answer are its
            // and not the receiver's, and an empty receiver has no inner array
            // to read them off.
            "flat" => {
                // The same reading the checker did, off the syntax: a depth
                // that is not written out was refused there.
                let depth: f64 = match c.arguments.first().and_then(|a| a.as_expression()) {
                    None => 1.0,
                    Some(Expression::NumericLiteral(n)) => n.value,
                    Some(_) => f64::from(i32::MAX),
                };
                let out_elem = ty.inner().clone().into_elem().unwrap_or(Ty::Num);
                let out_repr = self.elem_r(&out_elem);
                // An array of tuples flattened one level is each tuple's
                // positions in turn. A tuple is a layout of its own and not
                // an array, so the walk is written here over its positions
                // rather than left to the helper, which reads nested arrays.
                if let Ty::Tuple(items) = elem.inner().clone()
                    && depth >= 1.0
                {
                    let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                        return err(self.file, span, "unknown tuple layout");
                    };
                    let Some(base) = recv.local() else {
                        return err(self.file, span, "`flat` on this expression is not supported yet");
                    };
                    let out = self.growing_array(&ty, &out_elem, out_repr);
                    let tuple = elem.clone();
                    self.each_index(&recv, |b, index| {
                        let held = b.into_temp(
                            RValue::Load(Place::Index { base, index: Box::new(index) }),
                            tuple.clone(),
                            Repr::F64,
                        );
                        let Some(at) = held.local() else { return Ok(()) };
                        let owner = FieldOwner::Tuple(shape);
                        let length = b.into_temp(
                            RValue::Load(Place::Field { base: at, index: items.len() as u32, owner: owner.clone() }),
                            Ty::Num,
                            Repr::Int,
                        );
                        for (position, item) in items.iter().enumerate() {
                            let (there, next) = (b.fresh(), b.fresh());
                            let has = b.into_temp(
                                RValue::Binary(BinOp::Gt, length.clone(), Operand::Const(Const::Int(position as i64))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            b.terminate(Term::If { cond: has, then: there, else_: next });
                            b.start(there);
                            let read = RValue::Load(Place::Field { base: at, index: position as u32, owner: owner.clone() });
                            let (rv, t, r) = b.convert(read, item.clone(), Repr::F64, &out_elem, out_repr);
                            let value = b.materialise(rv, t, r);
                            b.push_onto(&Operand::Copy(Place::Local(out)), value, &out_elem);
                            b.terminate(Term::Goto(next));
                            b.start(next);
                        }
                        Ok(())
                    })?;
                    return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
                }
                // An array of a union one member of which is an array,
                // `[path].flat()` over `string | string[]`: the runtime's walk
                // reads every element as a possible array, which a tagged word
                // is not, so each is asked which member it holds here.
                if matches!(elem.inner(), Ty::Sum(_))
                    && depth == 1.0
                    && self.a.tagged_members(elem.inner()).is_some_and(|ms| ms.iter().any(|m| matches!(m, Ty::Array(_))))
                {
                    let out = self.growing_array(&ty, &out_elem, out_repr);
                    let array = Operand::Copy(Place::Local(out));
                    let held_ty = elem.clone();
                    let held_repr = self.elem_r(&held_ty);
                    let Some(base) = recv.local() else {
                        return err(self.file, span, "`flat` on this expression is not supported yet");
                    };
                    self.each_index(&recv, |b, index| {
                        let item = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), held_ty.clone(), held_repr);
                        let (rv, _, _) = b.dispatch_members(item, held_ty.inner(), Ty::Void, Repr::Int, span, |b, value, member| {
                            if let Ty::Array(inner) = &member {
                                let inner = (**inner).clone();
                                b.walk_array_value(value, &inner, b.elem_r(&inner), |b, x, t, r| {
                                    let (rv, t, r) = b.convert(RValue::Use(x), t.clone(), r, &out_elem, out_repr);
                                    let v = b.materialise(rv, t, r);
                                    b.push_onto(&array, v, &out_elem);
                                    Ok(())
                                })?;
                            } else {
                                let (rv, t, r) = b.convert(RValue::Use(value), member, Repr::F64, &out_elem, out_repr);
                                let v = b.materialise(rv, t, r);
                                b.push_onto(&array, v, &out_elem);
                            }
                            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                        })?;
                        b.emit(StmtKind::Eval(rv));
                        Ok(())
                    })?;
                    return Ok((RValue::Use(array), ty, repr));
                }
                let (size, _) = out_elem.layout(out_repr, self.a.target);
                let rv = self.rt_call(
                    "ts_array_flat",
                    vec![
                        recv,
                        Operand::Const(Const::F64(depth.to_bits())),
                        Operand::Const(Const::Int(size as i64)),
                        elem_ops_operand(&out_elem),
                    ],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            // The change-by-copy three: the copy, then the member they are
            // named after. Written this way rather than as three more loops so
            // that `sort` and `toSorted` cannot come to order differently.
            "toReversed" | "toSorted" => {
                let copy = self.array_copy(&recv, &ty, repr);
                let base = if prop == "toReversed" { "reverse" } else { "sort" };
                self.array_method(base, copy, elem, c, ty, repr, span)
            }
            "with" => {
                let args = self.args_as(c, &[Ty::Num], &[Repr::F64])?;
                let Some(at) = args.first().cloned() else {
                    return err(self.file, span, "`with` needs an index");
                };
                // Resolved and checked before the copy, because node raises
                // here and a `RangeError` must not leave an array behind that
                // the program cannot see and did not ask for.
                let idx = self.rt_call("ts_array_check_index", vec![recv.clone(), at], Ty::Num, Repr::Int);
                let idx = self.into_temp(idx, Ty::Num, Repr::Int);
                let vals = self.elem_args_from(c, 1, elem, elem_repr)?;
                let Some(v) = vals.first().cloned() else {
                    return err(self.file, span, "`with` needs a value");
                };
                let copy = self.array_copy(&recv, &ty, repr);
                let Some(base) = copy.local() else {
                    return err(self.file, span, "`with` on this expression is not supported yet in the MIR builder");
                };
                self.emit(StmtKind::Assign(
                    Place::Index { base, index: Box::new(idx) },
                    RValue::Use(v),
                ));
                Ok((RValue::Use(copy), ty, repr))
            }
            "copyWithin" => {
                let got = c.arguments.len();
                let params = vec![Ty::Num; got];
                let args = self.args_as(c, &params, &vec![Repr::F64; got])?;
                let zero = Operand::Const(Const::F64(0f64.to_bits()));
                let target = args.first().cloned().unwrap_or(zero.clone());
                let from = args.get(1).cloned().unwrap_or(zero.clone());
                let to = args.get(2).cloned().unwrap_or(zero);
                let rv = self.rt_call(
                    "ts_array_copy_within",
                    vec![recv.clone(), target, from, to, Operand::Const(Const::Bool(got > 2))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(recv), ty, repr))
            }
            // `splice` answers what it took out and changes the receiver;
            // `toSpliced` answers the copy it changed instead. One shape, so
            // the inserts are written once.
            "splice" | "toSpliced" => {
                let copying = prop == "toSpliced";
                if !copying && c.arguments.len() > 2 {
                    self.require_unknown_slots(&recv);
                }
                let self_ty = self.body.locals[recv.local().unwrap_or(0) as usize].ty.clone();
                let copy_ty = if matches!(self_ty.inner(), Ty::Array(_)) {
                    Ty::Array(Arc::new(elem.clone()))
                } else {
                    self_ty
                };
                let subject = if copying {
                    self.array_copy(&recv, &copy_ty, repr)
                } else {
                    recv
                };
                let got = c.arguments.len().min(2);
                let params = vec![Ty::Num; got];
                let args = self.args_as(c, &params, &vec![Repr::F64; got])?;
                let zero = Operand::Const(Const::F64(0f64.to_bits()));
                let start = args.first().cloned().unwrap_or(zero.clone());
                let count = args.get(1).cloned().unwrap_or(zero);
                let removed_ty = Ty::Array(Arc::new(elem.clone()));
                let unread = !copying && self.discarded_calls.contains(&c.node_id());
                let has_count = Operand::Const(Const::Bool(c.arguments.len() > 1));
                let removed = if unread {
                    let rv = self.rt_call(
                        "ts_array_splice_drop",
                        vec![subject.clone(), start.clone(), count, has_count],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    None
                } else {
                    let rv = self.rt_call(
                        "ts_array_splice",
                        vec![subject.clone(), start.clone(), count, has_count],
                        removed_ty.clone(),
                        Repr::F64,
                    );
                    Some(self.into_temp(rv, removed_ty.clone(), Repr::F64))
                };
                // The inserts, front to back, each opening one slot. `start`
                // is re-resolved per insert against the length as it grows,
                // which is why the offset is added here rather than in C.
                let inserts = self.elem_args_from(c, 2, elem, elem_repr)?;
                for (i, v) in inserts.iter().enumerate() {
                    let written = c.arguments.get(i + 2).and_then(|a| a.as_expression()).map(|e| self.node_ty(e.node_id()));
                    self.covariant_guard(&subject, elem, v, written.as_ref());
                }
                for (i, v) in inserts.into_iter().enumerate() {
                    let at = self.into_temp(
                        RValue::Binary(
                            BinOp::Add,
                            start.clone(),
                            Operand::Const(Const::F64((i as f64).to_bits())),
                        ),
                        Ty::Num,
                        Repr::F64,
                    );
                    let slot = self.slot_temp(elem.clone(), elem_repr, &subject);
                    let call = self.rt_call(
                        "ts_array_insert_slot",
                        vec![subject.clone(), at],
                        elem.clone(),
                        elem_repr,
                    );
                    self.emit(StmtKind::Assign(Place::Local(slot), call));
                    self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
                }
                match removed {
                    _ if copying => Ok(self.convert(RValue::Use(subject), copy_ty, repr, &ty, repr)),
                    Some(removed) => Ok(self.convert(RValue::Use(removed), removed_ty, Repr::F64, &ty, repr)),
                    None => Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::F64)),
                }
            }
            // The payload itself rather than a copy of it, which is both what
            // node does and one allocation fewer: the iterator takes a
            // reference and yields whatever the array holds when it is asked.
            "values" | "@@iterator" => {
                let rv = self.rt_call("ts_iter_new", vec![recv], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            "keys" => {
                let num_repr = self.elem_r(&Ty::Num);
                let idx_ty = Ty::Array(Arc::new(Ty::Num));
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let (size, _) = Ty::Num.layout(num_repr, self.a.target);
                let seed = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        len.clone(),
                        elem_ops_operand(&Ty::Num),
                    ],
                    idx_ty.clone(),
                    Repr::F64,
                );
                let out = self.into_temp(seed, idx_ty, Repr::F64);
                let Some(obase) = out.local() else {
                    return err(self.file, span, "`keys` on this expression is not supported yet in the MIR builder");
                };
                let i = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(i),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });
                self.start(body_b);
                let at = Operand::Copy(Place::Local(i));
                let (v, _, _) = self.convert(
                    RValue::Use(at.clone()),
                    Ty::Num,
                    Repr::Int,
                    &Ty::Num,
                    num_repr,
                );
                self.emit(StmtKind::Assign(
                    Place::Index { base: obase, index: Box::new(at.clone()) },
                    v,
                ));
                self.emit(StmtKind::Assign(
                    Place::Local(i),
                    RValue::Binary(BinOp::Add, at, Operand::Const(Const::Int(1))),
                ));
                self.terminate(Term::Goto(head));
                self.start(exit);
                let rv = self.rt_call("ts_iter_new", vec![out], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            "entries" => {
                let pair = Ty::tuple(vec![Ty::Num, elem.clone()]);
                let Some(&shape) = self.a.tuple_shape.get(&vec![Ty::Num, elem.clone()]) else {
                    return err(self.file, span, "`entries` here has no tuple layout");
                };
                let arr_ty = Ty::Array(Arc::new(pair.clone()));
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                let seed = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(self.a.target.ptr_bytes as i64)),
                        len.clone(),
                        elem_ops_operand(&pair),
                    ],
                    arr_ty.clone(),
                    Repr::F64,
                );
                let out = self.into_temp(seed, arr_ty, Repr::F64);
                let (Some(obase), Some(rbase)) = (out.local(), recv.local()) else {
                    return err(self.file, span, "`entries` on this expression is not supported yet in the MIR builder");
                };
                let i = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(i),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });
                self.start(body_b);
                let at = || Box::new(Operand::Copy(Place::Local(i)));
                // A tuple slot is eight bytes read back as a double, so both
                // halves are converted to that here rather than to whatever
                // the arrays hold. `number[]` may hold integers, and an `i64`
                // stored into a slot a `double` is read out of is what made
                // `for (const [i, x] of xs.entries())` answer index 0 for
                // every step: a program with a `Map<string, number>` in it
                // happened to hold numbers as doubles and worked.
                let (n, _, _) = self.convert(
                    RValue::Use(Operand::Copy(Place::Local(i))),
                    Ty::Num,
                    Repr::Int,
                    &Ty::Num,
                    Repr::F64,
                );
                let n = self.into_temp(n, Ty::Num, Repr::F64);
                let (v, _, _) = self.convert(
                    RValue::Load(Place::Index { base: rbase, index: at() }),
                    elem.clone(),
                    elem_repr,
                    elem,
                    Repr::F64,
                );
                let v = self.into_temp(v, elem.clone(), Repr::F64);
                let tup = self.into_temp(
                    RValue::tuple(shape, vec![n, v]),
                    pair,
                    Repr::F64,
                );
                self.emit(StmtKind::Assign(
                    Place::Index { base: obase, index: at() },
                    RValue::Use(tup),
                ));
                self.emit(StmtKind::Assign(
                    Place::Local(i),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(i)),
                        Operand::Const(Const::Int(1)),
                    ),
                ));
                self.terminate(Term::Goto(head));
                self.start(exit);
                let rv = self.rt_call("ts_iter_new", vec![out], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            // `toString` is `join` with nothing written, so the comma.
            "join" | "toString" => {
                let sep = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
                        self.materialise(rv, t, r)
                    }
                    None => {
                        let i = self.intern(",");
                        Operand::Const(Const::Str(i))
                    }
                };
                // The same conversion `String(xs)` goes through, which is
                // what `join` is: an element with no bounded spelling is a
                // loop here rather than an `[object]` the runtime wrote for
                // every one of them alike.
                let out = self.join_op(recv, elem, elem_repr, sep, span)?;
                Ok((RValue::Use(out), ty, repr))
            }
            "toLocaleString" => {
                let comma = Operand::Const(Const::Str(self.intern(",")));
                let elem_inner = elem.inner();
                if elem_inner.is_num() || matches!(elem_inner, Ty::BigInt | Ty::Date) {
                    let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                    let str_arr_ty = Ty::Array(Arc::new(Ty::Str));
                    let seed = self.rt_call(
                        "ts_array_new",
                        vec![
                            Operand::Const(Const::Int(8)),
                            len.clone(),
                            Operand::Const(Const::ElemOps(Ty::Str)),
                        ],
                        str_arr_ty.clone(),
                        Repr::F64,
                    );
                    let out_arr = self.into_temp(seed, str_arr_ty, Repr::F64);
                    let (Some(obase), Some(rbase)) = (out_arr.local(), recv.local()) else {
                        let out = self.join_op(recv, elem, elem_repr, comma, span)?;
                        return Ok((RValue::Use(out), ty, repr));
                    };
                    let rest = if matches!(elem_inner, Ty::Date) {
                        super::intl::datetime_operands(
                            self,
                            c.arguments.first(),
                            c.arguments.get(1),
                            span,
                            super::intl::DateNeeds::All,
                        )?
                    } else {
                        super::intl::number_args(
                            self,
                            c.arguments.first(),
                            c.arguments.get(1),
                            span,
                        )?
                    };
                    let i = self.body.new_temp(Ty::Num, Repr::Int);
                    self.emit(StmtKind::Assign(
                        Place::Local(i),
                        RValue::Use(Operand::Const(Const::Int(0))),
                    ));
                    let head = self.fresh();
                    let body_b = self.fresh();
                    let exit = self.fresh();
                    self.terminate(Term::Goto(head));
                    self.start(head);
                    let cond = self.into_temp(
                        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond, then: body_b, else_: exit });
                    self.start(body_b);
                    let at = || Box::new(Operand::Copy(Place::Local(i)));
                    let item = self.into_temp(
                        RValue::Load(Place::Index { base: rbase, index: at() }),
                        elem.clone(),
                        elem_repr,
                    );
                    let formatted_rv = if elem_inner.is_num() {
                        let (rv, t, r) = self.convert(
                            RValue::Use(item),
                            elem.clone(),
                            elem_repr,
                            &Ty::Num,
                            Repr::F64,
                        );
                        let num_op = self.materialise(rv, t, r);
                        let mut args = vec![rest[0].clone(), num_op];
                        args.extend(rest[1..].iter().cloned());
                        self.rt_call("ts_intl_number_once", args, Ty::Str, Repr::F64)
                    } else if matches!(elem_inner, Ty::BigInt) {
                        let dec_rv = self.rt_call(
                            "ts_bigint_to_radix",
                            vec![item, Operand::Const(Const::F64(10.0f64.to_bits()))],
                            Ty::Str,
                            Repr::F64,
                        );
                        let dec = self.materialise(dec_rv, Ty::Str, Repr::F64);
                        let mut args = vec![rest[0].clone(), dec];
                        args.extend(rest[1..].iter().cloned());
                        self.rt_call("ts_intl_decimal_once", args, Ty::Str, Repr::F64)
                    } else {
                        let ms_rv = self.rt_call("ts_date_time", vec![item], Ty::Num, Repr::F64);
                        let ms = self.materialise(ms_rv, Ty::Num, Repr::F64);
                        let mut args = vec![rest[0].clone(), ms];
                        args.extend(rest[1..].iter().cloned());
                        self.rt_call("ts_intl_datetime_once", args, Ty::Str, Repr::F64)
                    };
                    let formatted = self.materialise(formatted_rv, Ty::Str, Repr::F64);
                    self.emit(StmtKind::Assign(
                        Place::Index { base: obase, index: at() },
                        RValue::Use(formatted),
                    ));
                    self.emit(StmtKind::Assign(
                        Place::Local(i),
                        RValue::Binary(
                            BinOp::Add,
                            Operand::Copy(Place::Local(i)),
                            Operand::Const(Const::Int(1)),
                        ),
                    ));
                    self.terminate(Term::Goto(head));
                    self.start(exit);
                    let out = self.join_op(out_arr, &Ty::Str, Repr::F64, comma, span)?;
                    Ok((RValue::Use(out), ty, repr))
                } else {
                    let out = self.join_op(recv, elem, elem_repr, comma, span)?;
                    Ok((RValue::Use(out), ty, repr))
                }
            }
            "reverse" => {
                let rv = self.rt_call("ts_array_reverse", vec![recv.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(recv), ty, repr))
            }
            "slice" => {
                let zero = Operand::Const(Const::F64(0f64.to_bits()));
                let got = c.arguments.len();
                // Each as a number that may be absent, which is a double
                // either way: the runtime reads the absence as the end left
                // off, where a `NaN` a program computed is zero.
                let params = vec![Ty::Num.opt(); got];
                let args = self.args_as(c, &params, &vec![Repr::F64; got])?;
                let from = args.first().cloned().unwrap_or(zero.clone());
                let to = args.get(1).cloned().unwrap_or(zero);
                let rv = self.rt_call(
                    "ts_array_slice",
                    vec![recv, from, to, Operand::Const(Const::Bool(got > 1))],
                    ty.clone(),
                    repr,
                );
                Ok((rv, ty, repr))
            }
            "indexOf" | "lastIndexOf" | "includes" => {
                // A linear scan, inlined: the comparison depends on the element
                // type, which a generic runtime helper would have to branch on.
                let Some(sought) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, span, format!("`{prop}` needs a value"));
                };
                let (rv, t, r) = self.elem_as(sought, elem, elem_repr)?;
                let needle = self.materialise(rv, t, r);
                // Where to start, which for `lastIndexOf` is where to stop:
                // one past the last index it looks at.
                let from = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                        let at = self.materialise(rv, t, r);
                        let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                        let helper =
                            if prop == "lastIndexOf" { "ts_array_search_until" } else { "ts_array_search_from" };
                        let rv = self.rt_call(helper, vec![at, len], Ty::Num, Repr::Int);
                        Some(self.into_temp(rv, Ty::Num, Repr::Int))
                    }
                    None => None,
                };
                let (first, until) = match (&from, prop) {
                    (Some(at), "lastIndexOf") => (Operand::Const(Const::Int(0)), Some(at.clone())),
                    (Some(at), _) => (at.clone(), None),
                    (None, _) => (Operand::Const(Const::Int(0)), None),
                };
                let want_index = prop != "includes";
                // The scan accumulates at the type the answer has, not at the
                // type the expression has: `xs?.includes(v)` is a
                // `boolean | undefined`, which is boxed and so a pointer, and
                // seeding that with `false` stored an `i1` into a pointer
                // slot. The chain converts what this hands back.
                let (acc_ty, acc_repr) =
                    if want_index { (Ty::Num, Repr::Int) } else { (Ty::Bool, Repr::Int) };
                let out = self.temp(acc_ty.clone(), acc_repr);
                let seed = if want_index {
                    Operand::Const(Const::Int(-1))
                } else {
                    Operand::Const(Const::Bool(false))
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(seed)));

                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(first)));
                let head = self.fresh();
                let body_b = self.fresh();
                let step_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));

                self.start(head);
                let len = match until {
                    Some(until) => until,
                    None => self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int),
                };
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });

                self.start(body_b);
                let Some(base) = recv.local() else {
                    return err(self.file, span, format!("`{prop}` on this expression is not supported yet"));
                };
                let item = self.into_temp(
                    RValue::Load(Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                    elem.clone(),
                    elem_repr,
                );
                // Strings compare by content and a tagged value by what its
                // slot holds, everything else by value. A sum allocates a cell
                // per widening in two of its five slots, so `unknown[]` scanned
                // by the word compared where each element was put rather than
                // what was put there.
                let (held, wanted) = (item.clone(), needle.clone());
                let same = if elem.is_str() {
                    self.rt_call(
                        "ts_str_eq",
                        vec![item, needle],
                        Ty::Bool,
                        Repr::Int,
                    )
                } else if matches!(elem.inner(), Ty::Sum(_) | Ty::Unknown | Ty::Any) {
                    // `includes` scans by `SameValueZero` and the other two by
                    // `===`, which differ over `NaN` alone. An `any` is held as
                    // an `unknown` and compared as one: by the word, two
                    // numbers of one value were two different cells.
                    let held = if matches!(elem.inner(), Ty::Any) { Ty::Unknown } else { elem.clone() };
                    self.sum_eq_call(item, &held, needle, &held, !want_index)
                } else if matches!(elem.inner(), Ty::Fn(_) | Ty::Iface(_)) {
                    // By the identity `===` reads through an adapter or a
                    // view: a listener written into a list at another
                    // signature is the same function it was.
                    let l = self.reference_identity(item, elem);
                    let r = self.reference_identity(needle, elem);
                    RValue::Binary(BinOp::Eq, l, r)
                } else if *elem == Ty::BigInt {
                    // By value, as `===` on two of them is: two `bigint`s of
                    // one value are two words or two allocations.
                    let c = self.rt_call("ts_bigint_cmp", vec![item, needle], Ty::Num, Repr::Int);
                    let c = self.into_temp(c, Ty::Num, Repr::Int);
                    RValue::Binary(BinOp::Eq, c, Operand::Const(Const::Int(0)))
                } else {
                    RValue::Binary(BinOp::Eq, item, needle)
                };
                let hit_c = self.materialise(same, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let after = self.fresh();
                // `includes` finds a `NaN`, which equals nothing: where the
                // value sought is not itself, an element that is not itself
                // is the one. Only a double can be either.
                if !want_index && elem.is_num() && elem_repr == Repr::F64 {
                    let other = self.fresh();
                    let unequal = self.fresh();
                    self.terminate(Term::If { cond: hit_c, then: hit, else_: other });
                    self.start(other);
                    let sought = self.into_temp(
                        RValue::Binary(BinOp::Ne, wanted.clone(), wanted),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond: sought, then: unequal, else_: after });
                    self.start(unequal);
                    let odd = self.into_temp(RValue::Binary(BinOp::Ne, held.clone(), held), Ty::Bool, Repr::Int);
                    self.terminate(Term::If { cond: odd, then: hit, else_: after });
                } else {
                    self.terminate(Term::If { cond: hit_c, then: hit, else_: after });
                }

                self.start(hit);
                let found = if want_index {
                    Operand::Copy(Place::Local(idx))
                } else {
                    Operand::Const(Const::Bool(true))
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(found)));
                // lastIndexOf keeps looking; the others stop at the first hit.
                if prop == "lastIndexOf" {
                    self.terminate(Term::Goto(after));
                } else {
                    self.terminate(Term::Goto(exit));
                }
                self.start(after);
                self.terminate(Term::Goto(step_b));

                self.start(step_b);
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
                let read = RValue::Use(Operand::Copy(Place::Local(out)));
                if acc_ty == ty && acc_repr == repr {
                    return Ok((read, ty, repr));
                }
                Ok(self.convert(read, acc_ty, acc_repr, &ty, repr))
            }
            "sort" => {
                // With no comparator the runtime uses its own ordering for the
                // element kind, which is why the kind is passed either way.
                let cmp = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr(e)?;
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::Undef),
                };
                let kind = crate::rt::elem_kind(elem, elem_repr == Repr::Int);
                // A comparator written at the call is a lambda whose code the
                // emitter names, and a sort handed that name inlines it: the
                // merge sort is inlined here and the comparison becomes a
                // direct call. A boolean payload is a byte, which that sort
                // does not take.
                let written = c.arguments.first().and_then(|a| a.as_expression()).and_then(|e| {
                    let node = match e.without_parentheses() {
                        Expression::ArrowFunctionExpression(f) if !f.r#async => f.node_id(),
                        Expression::FunctionExpression(f) if !f.r#async && !f.generator => f.node_id(),
                        _ => return None,
                    };
                    self.a.lambdas.get(&(self.scope, node)).map(|lam| lam.ll_name.clone())
                });
                if let Some(name) = written
                    && !elem.is_bool()
                {
                    let code = Operand::Const(Const::FnRef(name.trim_start_matches('@').to_string()));
                    let rv = self.rt_call(
                        "ts_array_sort_by",
                        vec![recv.clone(), cmp, Operand::Const(Const::Int(kind as i64)), code],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(recv), ty, repr));
                }
                // What the elements themselves hold, for an array of arrays.
                // A sort with no comparator orders by the string each element
                // converts to, and for an array that is its own elements
                // joined; the runtime cannot work that out because a payload
                // is uniform bytes. -1 for everything else, where every
                // element converts to the same `[object ...]` and comparing
                // them really does answer equal.
                // A tuple is ordered by the string it converts to as well,
                // which only its own type can write: the strings are made
                // here, one an element, and the helper orders the array by
                // them.
                if let (Ty::Tuple(_), true) = (elem.inner(), c.arguments.is_empty()) {
                    let keys_ty = Ty::Array(Arc::new(Ty::Str));
                    let keys = self.growing_array(&keys_ty, &Ty::Str, Repr::F64);
                    let Some(base) = recv.local() else {
                        return err(self.file, span, "`sort` on this expression is not supported yet");
                    };
                    let tuple = elem.clone();
                    self.each_index(&recv, |b, index| {
                        let held = b.into_temp(
                            RValue::Load(Place::Index { base, index: Box::new(index) }),
                            tuple.clone(),
                            Repr::F64,
                        );
                        let text = b.to_string_op(held, &tuple, Repr::F64, span)?;
                        b.push_onto(&Operand::Copy(Place::Local(keys)), text, &Ty::Str);
                        Ok(())
                    })?;
                    let rv = self.rt_call(
                        "ts_array_sort_keyed",
                        vec![recv.clone(), Operand::Copy(Place::Local(keys))],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(recv), ty, repr));
                }
                let inner = match elem.inner() {
                    Ty::Array(e) => {
                        let r = self.a.elem_repr(e);
                        crate::rt::elem_kind(e, r == Repr::Int) as i64
                    }
                    _ => -1,
                };
                let rv = self.rt_call(
                    "ts_array_sort",
                    vec![
                        recv.clone(),
                        cmp,
                        Operand::Const(Const::Int(kind as i64)),
                        Operand::Const(Const::Int(inner)),
                    ],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(recv), ty, repr))
            }
            "fill" => {
                self.require_unknown_slots(&recv);
                let Some(val_expr) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, span, "`fill` needs a value");
                };
                let (vrv, vt, vr) = self.elem_as(val_expr, elem, elem_repr)?;
                let v = self.materialise(vrv, vt, vr);
                let written = Some(self.node_ty(val_expr.node_id()));
                self.covariant_guard(&recv, elem, &v, written.as_ref());
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                // Clamp optional `start` and `end` per ECMAScript Array.prototype.fill:
                // negative indices count from `len`, clamped into [0, len].
                let clamp = |b: &mut Self, arg: Option<&'a Expression<'a>>, default: Operand| -> R<Operand> {
                    let Some(expr) = arg else { return Ok(default); };
                    let (rv, t, r) = b.expr(expr)?;
                    let raw = b.materialise(rv, t.clone(), r);
                    let out = b.temp(Ty::Num, Repr::Int);
                    let compute_from = |b: &mut Self, raw: Operand, t: Ty, r: Repr| -> R<Operand> {
                        let (nrv, nt, nr) = b.to_number_op(raw, &t, r, Repr::Int, expr.span())?;
                        let n = b.materialise(nrv, nt, nr);
                        let neg = b.into_temp(RValue::Binary(BinOp::Lt, n.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                        let (is_neg, is_pos, done) = (b.fresh(), b.fresh(), b.fresh());
                        let adj = b.temp(Ty::Num, Repr::Int);
                        b.terminate(Term::If { cond: neg, then: is_neg, else_: is_pos });
                        b.start(is_neg);
                        let sum = b.into_temp(RValue::Binary(BinOp::Add, len.clone(), n.clone()), Ty::Num, Repr::Int);
                        let below = b.into_temp(RValue::Binary(BinOp::Lt, sum.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                        let (z, ok) = (b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: below, then: z, else_: ok });
                        b.start(z);
                        b.emit(StmtKind::Assign(Place::Local(adj), RValue::Use(Operand::Const(Const::Int(0)))));
                        b.terminate(Term::Goto(done));
                        b.start(ok);
                        b.emit(StmtKind::Assign(Place::Local(adj), RValue::Use(sum)));
                        b.terminate(Term::Goto(done));
                        b.start(is_pos);
                        let over = b.into_temp(RValue::Binary(BinOp::Gt, n.clone(), len.clone()), Ty::Bool, Repr::Int);
                        let (cap, keep) = (b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: over, then: cap, else_: keep });
                        b.start(cap);
                        b.emit(StmtKind::Assign(Place::Local(adj), RValue::Use(len.clone())));
                        b.terminate(Term::Goto(done));
                        b.start(keep);
                        b.emit(StmtKind::Assign(Place::Local(adj), RValue::Use(n)));
                        b.terminate(Term::Goto(done));
                        b.start(done);
                        Ok(Operand::Copy(Place::Local(adj)))
                    };
                    if t.is_opt() || matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Undef) {
                        let undef = b.is_undefined(raw.clone(), &t);
                        let (use_def, use_val, join) = (b.fresh(), b.fresh(), b.fresh());
                        b.terminate(Term::If { cond: undef, then: use_def, else_: use_val });
                        b.start(use_def);
                        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(default)));
                        b.terminate(Term::Goto(join));
                        b.start(use_val);
                        let c = compute_from(b, raw, t, r)?;
                        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(c)));
                        b.terminate(Term::Goto(join));
                        b.start(join);
                    } else {
                        let c = compute_from(b, raw, t, r)?;
                        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(c)));
                    }
                    Ok(Operand::Copy(Place::Local(out)))
                };
                let start = clamp(self, c.arguments.get(1).and_then(|a| a.as_expression()), Operand::Const(Const::Int(0)))?;
                let end = clamp(self, c.arguments.get(2).and_then(|a| a.as_expression()), len.clone())?;
                let idx = self.body.new_temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(start)));
                let head = self.fresh();
                let body_b = self.fresh();
                let exit = self.fresh();
                self.terminate(Term::Goto(head));
                self.start(head);
                let more = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), end),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: more, then: body_b, else_: exit });
                self.start(body_b);
                let Some(base) = recv.local() else {
                    return err(self.file, span, "`fill` on this expression is not supported yet");
                };
                self.emit(StmtKind::Assign(
                    Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    },
                    RValue::Use(v),
                ));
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
                Ok((RValue::Use(recv), ty, repr))
            }
            // Each array after the receiver in turn, the receiver itself left
            // as it is: `a.concat()` is a copy of `a`.
            "concat" => {
                let wants = vec![ty.clone(); c.arguments.len()];
                let reprs = vec![Repr::F64; c.arguments.len()];
                let args = self.args_as(c, &wants, &reprs)?;
                if args.is_empty() {
                    return Ok((RValue::Use(self.array_copy(&recv, &ty, repr)), ty, repr));
                }
                let mut joined = recv;
                for (i, arg) in args.into_iter().enumerate() {
                    let rv = self.rt_call("ts_array_concat", vec![joined, arg], ty.clone(), repr);
                    if i + 1 == c.arguments.len() {
                        return Ok((rv, ty, repr));
                    }
                    joined = self.into_temp(rv, ty.clone(), repr);
                }
                unreachable!("the last argument returned")
            }
            other => err(self.file, 
                span,
                format!("`Array.{other}` is not supported yet in the MIR builder"),
            ),
        }
    }


    /// The callback-taking array methods are inlined loops rather than runtime
    /// calls. The callback is still an indirect call, but the traversal, the
    /// element load and the accumulation are ordinary blocks, which is what
    /// lets the optimiser see through the whole thing.
    /// The whole payload, as a new array. What every change-by-copy member
    /// starts with, so there is one spelling of "a copy" rather than four.
    fn array_copy(&mut self, recv: &Operand, ty: &Ty, repr: Repr) -> Operand {
        let zero = Operand::Const(Const::F64(0f64.to_bits()));
        let rv = self.rt_call(
            "ts_array_slice",
            vec![recv.clone(), zero.clone(), zero, Operand::Const(Const::Bool(false))],
            ty.clone(),
            repr,
        );
        self.into_temp(rv, ty.clone(), repr)
    }

    fn array_iter(
        &mut self,
        prop: &str,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, format!("`Array.{prop}` needs a callback"));
        };
        // reduce takes its optional seed second, and it is evaluated before the loop.
        let seed = match prop {
            "reduce" | "reduceRight" => match c.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, &ty, repr)?;
                    Some(self.materialise(rv, t, r))
                }
                None => None,
            },
            _ => None,
        };
        let seedless = matches!(prop, "reduce" | "reduceRight") && seed.is_none();
        // `filter(Boolean)` names the global rather than a value: there is no
        // closure to build, so the loop asks the element for its truth where
        // it would have called one. `Analysis::boolean_preds` is what the
        // checker put the node in, which is what tells it from a `Boolean` a
        // program declared.
        let bare_truth = self.a.boolean_preds.contains(&arg.node_id());
        let (cb, cb_ty) = if bare_truth {
            (Operand::Const(Const::Undef), None)
        } else {
            let (frv, fty, fr) = self.expr(arg)?;
            let held = fty.clone();
            (self.materialise(frv, fty, fr), Some(held))
        };

        let Some(base) = recv.local() else {
            return err(self.file, span, format!("`Array.{prop}` on this expression is not supported yet"));
        };
        let elem_ty = if elem.is_num() { Ty::Num } else { elem.clone() };
        // A typed array's element is held at whatever its width reads back as
        // rather than at what the whole program settled on for a `number`, and
        // what `map` and `filter` answer is another typed array of the same
        // width, whose store narrows from a representation its load does not
        // produce. Both ends of that differ from an ordinary array's, so both
        // are asked of the width rather than of the element type.
        let recv_prim = match self.body.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) => Some(*p),
            _ => None,
        };
        let out_prim = match ty.inner() {
            Ty::TypedArray(p) => Some(*p),
            _ => None,
        };
        let elem_repr = match recv_prim {
            Some(p) => p.repr(),
            None => self.elem_r(&elem_ty),
        };
        // A typed array's payload is raw bytes whatever its width, so the
        // element type here is what a stored value is converted *to* and not
        // what the allocation counts: its element operations are null at every
        // width, including the two whose values are counted pointers.
        let out_elem = match out_prim {
            Some(p) => p.elem_ty(),
            None => ty.inner().clone().into_elem().unwrap_or(Ty::Num),
        };
        let out_repr = match out_prim {
            Some(p) => p.store_repr(),
            None => self.elem_r(&out_elem),
        };

        // The result, seeded by what the method produces.
        //
        // A method whose answer is a fixed primitive keeps that type here even
        // where the expression's is optional: `xs?.some(f)` is a
        // `boolean | undefined`, which is boxed and so a pointer, and seeding
        // the accumulator with `false` at that type stored an `i1` into a
        // pointer slot. The chain converts what this hands back, so the
        // narrower type is the right one to accumulate in.
        let (acc_ty, acc_repr) = match prop {
            "some" | "every" => (Ty::Bool, Repr::Int),
            "findIndex" | "findLastIndex" => (Ty::Num, Repr::Int),
            _ => (ty.clone(), repr),
        };
        let out = self.temp(acc_ty.clone(), acc_repr);
        match prop {
            "map" | "filter" => {
                let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                // A typed array is fixed length, so `filter` fills one of the
                // receiver's length and cuts it back to what it kept. An
                // ordinary array grows a slot at a time and starts empty.
                let cap = if prop == "map" || out_prim.is_some() {
                    len
                } else {
                    Operand::Const(Const::Int(0))
                };
                let size = match out_prim {
                    Some(p) => p.size(),
                    None => out_elem.layout(out_repr, self.a.target).0 as i64,
                };
                // A payload of raw bytes releases nothing, which is what
                // `Ty::Num` spells here: a `BigInt64Array` holds eight bytes
                // an element and not eight bytes of pointer.
                let ops = if out_prim.is_some() { Ty::Num } else { out_elem.clone() };
                let rv = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size)),
                        cap,
                        elem_ops_operand(&ops),
                    ],
                    ty.clone(),
                    repr,
                );
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            "reduce" | "reduceRight" => {
                if let Some(seed_op) = seed {
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(seed_op)));
                } else {
                    let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
                    let empty = self.into_temp(
                        RValue::Binary(BinOp::Eq, len.clone(), Operand::Const(Const::Int(0))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let throw_b = self.fresh();
                    let ok_b = self.fresh();
                    self.terminate(Term::If { cond: empty, then: throw_b, else_: ok_b });
                    self.start(throw_b);
                    let msg = self.intern("Reduce of empty array with no initial value");
                    let call = self.rt_call(
                        "ts_type_error",
                        vec![Operand::Const(Const::Str(msg))],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(call));
                    self.terminate(Term::Unreachable);
                    self.start(ok_b);
                    let first_idx = if prop == "reduceRight" {
                        self.into_temp(
                            RValue::Binary(BinOp::Sub, len, Operand::Const(Const::Int(1))),
                            Ty::Num,
                            Repr::Int,
                        )
                    } else {
                        Operand::Const(Const::Int(0))
                    };
                    let load = RValue::Load(Place::Index {
                        base,
                        index: Box::new(first_idx),
                    });
                    let (load, item_ty, item_repr) = match recv_prim {
                        Some(p) => self.elem_after_load(p, load),
                        None => (load, elem_ty.clone(), elem_repr),
                    };
                    let (conv, _, _) = self.convert(load, item_ty, item_repr, &acc_ty, acc_repr);
                    self.emit(StmtKind::Assign(Place::Local(out), conv));
                }
            }
            "some" | "every" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Bool(prop == "every"))),
                ));
            }
            "findIndex" | "findLastIndex" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Int(-1))),
                ));
            }
            "find" | "findLast" => {
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
            }
            "forEach" => {}
            other => {
                return err(self.file, 
                    span,
                    format!("`Array.{other}` is not supported yet in the MIR builder"),
                )
            }
        }

        // `filter` over a typed array writes at a running count rather than
        // pushing, because the array it is filling is already its full length.
        let kept = self.body.new_temp(Ty::Num, Repr::Int);
        if out_prim.is_some() && prop == "filter" {
            self.emit(StmtKind::Assign(
                Place::Local(kept),
                RValue::Use(Operand::Const(Const::Int(0))),
            ));
        }

        // The three that walk from the end. Only the start, the test and the
        // step differ, so they share everything between.
        let backward = matches!(prop, "findLast" | "findLastIndex" | "reduceRight");
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        let start = if backward {
            let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
            self.into_temp(
                RValue::Binary(BinOp::Sub, len, Operand::Const(Const::Int(if seedless { 2 } else { 1 }))),
                Ty::Num,
                Repr::Int,
            )
        } else {
            Operand::Const(Const::Int(if seedless { 1 } else { 0 }))
        };
        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(start)));
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = if backward {
            self.into_temp(
                RValue::Binary(
                    BinOp::Ge,
                    Operand::Copy(Place::Local(idx)),
                    Operand::Const(Const::Int(0)),
                ),
                Ty::Bool,
                Repr::Int,
            )
        } else {
            let len = self.into_temp(RValue::Len(recv.clone()), Ty::Num, Repr::Int);
            self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            )
        };
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let (load, item_ty, item_repr) = match recv_prim {
            Some(p) => self.elem_after_load(p, load),
            None => (load, elem_ty.clone(), elem_repr),
        };
        let item = self.into_temp(load, item_ty, item_repr);
        let arg_item = self.coerce(item.clone(), elem_ty.clone(), elem_repr, Repr::F64);
        let index_arg = self.coerce(
            Operand::Copy(Place::Local(idx)),
            Ty::Num,
            Repr::Int,
            Repr::F64,
        );

        // The array itself is the last argument, which is node's own
        // signature. Passed only where the callback declared a parameter for
        // it, because the entry a closure has is the arity its type says and
        // an argument for a parameter nobody wrote is one the loop pays for
        // every element.
        //
        // The arity is the closure's own, as built, which is the entry the call
        // reaches: a callback can be built wider than the checker typed it at
        // this argument, and an entry handed fewer arguments than it declares
        // runs natively and traps under WebAssembly.
        let built = cb_ty.unwrap_or_else(|| self.node_ty(arg.node_id()));
        let (params, answers) = match built.inner() {
            Ty::Fn(f) => (f.params.clone(), f.ret.clone()),
            _ => (Vec::new(), Ty::Void),
        };
        let declared = params.len();
        let fixed = if matches!(prop, "reduce" | "reduceRight") { 3 } else { 2 };
        // A callback whose parameter holds the element another way, the
        // `unknown` of `xs.every(isTop)`, takes it converted: the loop's
        // element is the array's, and a view handed over as an `unknown`
        // is not the word the body reads.
        let at = usize::from(matches!(prop, "reduce" | "reduceRight"));
        let arg_item = match params.get(at) {
            Some(p) if !bare_truth && !crate::ty::abi_same(&elem_ty, p, self.a.target) => {
                let (rv, t, r) = self.convert(RValue::Use(arg_item), elem_ty.clone(), Repr::F64, p, Repr::F64);
                self.materialise(rv, t, r)
            }
            _ => arg_item,
        };
        let takes_recv = !bare_truth && declared > fixed;
        let call_args = match prop {
            // The index is the third argument, and leaving it off is what made
            // `[1, 2, 3].reduce((acc, v, i) => acc + v * i, 0)` answer 0 here
            // against node's 8: the callback read a parameter nothing had
            // written. Every other method on this loop already passes one more
            // argument than a one-parameter callback declares.
            "reduce" | "reduceRight" => {
                let acc = Operand::Copy(Place::Local(out));
                let acc = match params.first() {
                    Some(p) if !crate::ty::abi_same(&ty, p, self.a.target) => {
                        let (rv, t, r) = self.convert(RValue::Use(acc), ty.clone(), repr, p, Repr::F64);
                        self.materialise(rv, t, r)
                    }
                    _ => acc,
                };
                vec![acc, arg_item, index_arg]
            }
            _ => vec![arg_item, index_arg],
        };
        let call_args = match takes_recv {
            true => {
                let mut a = call_args;
                // A callback typed against a union of arrays takes the union,
                // which this array is one member of.
                let held = self.body.locals[base as usize].ty.clone();
                let whole = match params.get(fixed) {
                    Some(p) if recv_prim.is_none() && !crate::ty::abi_same(&held, p, self.a.target) => {
                        let (rv, t, r) = self.convert(RValue::Use(recv), held, Repr::F64, p, Repr::F64);
                        self.materialise(rv, t, r)
                    }
                    _ => recv,
                };
                a.push(whole);
                a
            }
            false => call_args,
        };
        let cb_ret = match prop {
            // A typed array's `map` answers one of the same width, so what the
            // callback returns is a `number` rather than the element type of an
            // array that has none.
            "map" if out_prim.is_some() => out_elem.clone(),
            "map" => ty.inner().clone().into_elem().unwrap_or(Ty::Num),
            "reduce" | "reduceRight" => ty.clone(),
            // What the body answers, where that is a reference: an `async`
            // callback's promise is the loop's to let go, and read as nothing
            // it was never released.
            "forEach" if crate::mir::rc_managed(&answers) => answers,
            "forEach" => Ty::Void,
            _ => Ty::Bool,
        };
        let _ = &cb_ret;
        let rv = if bare_truth {
            let t = self.truthy(item.clone(), &elem_ty);
            RValue::Use(t)
        } else {
            let callee = Callee::Closure(cb);
            let n = call_args.len();
            self.closure_call(callee, call_args, n, cb_ret.clone(), Repr::F64)
        };

        match prop {
            "map" => {
                let (conv, ct, cr) = self.convert(rv, cb_ret, Repr::F64, &out_elem, out_repr);
                let v = self.materialise(conv, ct, cr);
                self.emit(StmtKind::Assign(
                    Place::Index {
                        base: out,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    },
                    RValue::Use(v),
                ));
            }
            "reduce" | "reduceRight" => {
                let (conv, _, _) = self.convert(rv, cb_ret, Repr::F64, &acc_ty, acc_repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
            }
            "forEach" if cb_ret != Ty::Void => {
                self.into_temp(rv, cb_ret, Repr::F64);
            }
            "forEach" => {
                self.emit(StmtKind::Eval(rv));
            }
            _ => {
                let keep = self.materialise(rv, Ty::Bool, Repr::Int);
                let hit = self.fresh();
                let after = self.fresh();
                match prop {
                    "every" => self.terminate(Term::If { cond: keep, then: after, else_: hit }),
                    _ => self.terminate(Term::If { cond: keep, then: hit, else_: after }),
                }
                self.start(hit);
                match prop {
                    // A typed array is already its full length, so the kept
                    // element goes at the running count and the array is cut
                    // back at the end. Pushing would write at the element
                    // representation rather than at the payload width, which
                    // is eight bytes into a `Float32Array`'s four.
                    "filter" if out_prim.is_some() => {
                        self.emit(StmtKind::Assign(
                            Place::Index {
                                base: out,
                                index: Box::new(Operand::Copy(Place::Local(kept))),
                            },
                            RValue::Use(item),
                        ));
                        self.emit(StmtKind::Assign(
                            Place::Local(kept),
                            RValue::Binary(
                                BinOp::Add,
                                Operand::Copy(Place::Local(kept)),
                                Operand::Const(Const::Int(1)),
                            ),
                        ));
                        self.terminate(Term::Goto(after));
                    }
                    "filter" => {
                        // The kept element goes in at the answer's own element
                        // type, which a callback declaring `v is T` makes
                        // narrower than the receiver's: what comes out from
                        // under the tag is the member, and copying the eight
                        // bytes of the cell instead would put a tagged pointer
                        // in an array whose release reads it as the member.
                        let slot = self.slot_temp(
                            out_elem.clone(),
                            out_repr,
                            &Operand::Copy(Place::Local(out)),
                        );
                        let call = self.rt_call(
                            "ts_array_push_slot",
                            vec![Operand::Copy(Place::Local(out))],
                            out_elem.clone(),
                            out_repr,
                        );
                        let (kept, kt, kr) = self.convert(
                            RValue::Use(item),
                            elem_ty,
                            elem_repr,
                            &out_elem,
                            out_repr,
                        );
                        let kept = self.materialise(kept, kt, kr);
                        self.emit(StmtKind::Assign(Place::Local(slot), call));
                        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(kept)));
                        self.terminate(Term::Goto(after));
                    }
                    "some" | "every" => {
                        self.emit(StmtKind::Assign(
                            Place::Local(out),
                            RValue::Use(Operand::Const(Const::Bool(prop == "some"))),
                        ));
                        self.terminate(Term::Goto(exit));
                    }
                    "find" | "findLast" => {
                        // find stops at the first hit and yields the element.
                        // When a type predicate narrowed `S | undefined` from a
                        // wider element `E`, narrow `item` from `E` to `S` first
                        // (matching `filter`) before wrapping into `S | undefined`.
                        let (narrowed, nt, nr) = if let Ty::Opt(inner, n) = &ty
                            && !n.null
                            && inner.as_ref() != &elem_ty
                        {
                            self.convert(RValue::Use(item), elem_ty, elem_repr, inner, Repr::F64)
                        } else {
                            (RValue::Use(item), elem_ty, elem_repr)
                        };
                        let (widened, _, _) = self.convert(narrowed, nt, nr, &ty, repr);
                        self.emit(StmtKind::Assign(Place::Local(out), widened));
                        self.terminate(Term::Goto(exit));
                    }
                    _ => {
                        // findIndex stops at the first hit.
                        self.emit(StmtKind::Assign(
                            Place::Local(out),
                            RValue::Use(Operand::Copy(Place::Local(idx))),
                        ));
                        self.terminate(Term::Goto(exit));
                    }
                }
                self.start(after);
            }
        }
        self.terminate(Term::Goto(step_b));

        self.start(step_b);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(if backward { -1 } else { 1 })),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(exit);
        // What `filter` kept, which is the array's length now that the loop
        // has finished counting.
        if out_prim.is_some() && prop == "filter" {
            let cut = self.rt_call(
                "ts_bytes_truncate",
                vec![Operand::Copy(Place::Local(out)), Operand::Copy(Place::Local(kept))],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(cut));
        }
        if ty == Ty::Void {
            // `forEach` produces nothing, and the accumulator was never
            // written. Reading it back emits a load of void, which the LLVM
            // verifier rejects.
            return Ok((RValue::Use(Operand::Const(Const::Undef)), ty, repr));
        }
        let read = RValue::Use(Operand::Copy(Place::Local(out)));
        if acc_ty == ty && acc_repr == repr {
            return Ok((read, ty, repr));
        }
        Ok(self.convert(read, acc_ty, acc_repr, &ty, repr))
    }
}

impl<'a> Builder<'a> {
    /// Every element of an array appended to another, as the loop it means.
    ///
    /// This is what a spread whose length is not known here comes to, both in
    /// `out.push(...xs)` and in the array a rest parameter collects. The
    /// source is walked by index rather than concatenated, because the
    /// receiver grows in place and a fresh array would be a different object.
    ///
    /// Each element is read and stored the way one written out by hand is, so
    /// the counting is the one `rc.rs` already inserts for a store.
    /// `value` into the slot that opens at the front of `recv`.
    pub(in crate::build) fn unshift_one(&mut self, recv: &Operand, value: Operand, elem: &Ty, elem_repr: Repr) {
        self.require_unknown_slots(recv);
        let slot = self.slot_temp(elem.clone(), elem_repr, recv);
        let call = self.rt_call("ts_array_unshift_slot", vec![recv.clone()], elem.clone(), elem_repr);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(value)));
    }

    /// Every element of `items` onto the front of `recv`, the last first.
    fn unshift_all(&mut self, recv: &Operand, items: Operand, elem: &Ty, elem_repr: Repr) {
        let base = items.local().expect("gathered arguments are a local");
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Len(items)));
        let (head, body, exit) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Gt, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body, else_: exit });
        self.start(body);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(BinOp::Sub, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
        ));
        let item = self.into_temp(
            RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(idx))) }),
            elem.clone(),
            elem_repr,
        );
        self.unshift_one(recv, item, elem, elem_repr);
        self.terminate(Term::Goto(head));
        self.start(exit);
    }

    /// Every value a spread holds, in order: an array's elements, a tuple's,
    /// or what any other iterable yields, gathered first as `[...x]` would be.
    pub(in crate::build) fn walk_spread(
        &mut self, sp: &'a SpreadElement<'a>,
        visit: impl FnMut(&mut Self, Operand, &Ty, Repr) -> R<()>,
    ) -> R<()> {
        let (from, sty, _) = self.spread_source(sp)?;
        self.walk_spread_value(from, &sty, sp.span, visit)
    }

    /// The same over a spread already evaluated by `spread_source`.
    pub(in crate::build) fn walk_spread_value(
        &mut self, from: Operand, sty: &Ty, span: Span,
        mut visit: impl FnMut(&mut Self, Operand, &Ty, Repr) -> R<()>,
    ) -> R<()> {
        if let Ty::Tuple(items) = sty.inner().clone() {
            return self.walk_tuple(&from, &items, |b, _, ty, load| {
                let v = b.into_temp(load, ty.clone(), Repr::F64);
                visit(b, v, ty, Repr::F64)
            });
        }
        let Some(selem) = sty.inner().clone().into_elem() else {
            return err(self.file, span, format!("a spread of `{sty}` is not supported yet in the MIR builder"));
        };
        let selem_repr = self.elem_r(&selem);
        self.walk_array_value(from, &selem, selem_repr, visit)
    }

    pub(in crate::build) fn walk_array_value(
        &mut self, from: Operand, selem: &Ty, selem_repr: Repr,
        visit: impl FnMut(&mut Self, Operand, &Ty, Repr) -> R<()>,
    ) -> R<()> {
        self.walk_array_value_from(from, selem, selem_repr, 0, visit)
    }

    pub(in crate::build) fn walk_array_value_from(
        &mut self, from: Operand, selem: &Ty, selem_repr: Repr, start: usize,
        mut visit: impl FnMut(&mut Self, Operand, &Ty, Repr) -> R<()>,
    ) -> R<()> {
        let base = from.local().expect("an array walk has a materialised source");
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(start as i64))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(from), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let item = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            selem.clone(),
            selem_repr,
        );
        visit(self, item, selem, selem_repr)?;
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
        Ok(())
    }
    pub(in crate::build) fn append_spread(
        &mut self, sp: &'a SpreadElement<'a>, recv: &Operand, elem: &Ty, elem_repr: Repr,
    ) -> R<()> {
        self.walk_spread(sp, |b, item, from, repr| {
            let (rv, ty, repr) = b.convert(RValue::Use(item), from.clone(), repr, elem, elem_repr);
            let value = b.materialise(rv, ty, repr);
            b.push_array(recv, value, elem, repr);
            Ok(())
        })
    }

}

/// Every `Array.prototype` member the table marks `Custom`.
///
/// One entry rather than nineteen, because the lowering is one `match` over a
/// receiver that has already been evaluated: splitting it would mean nineteen
/// copies of that preamble.
pub fn method<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    if let Ty::Tuple(items) = &cx.recv_ty {
        let sep = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let (rv, ty, repr) = b.expr_as(e, &Ty::Str, Repr::F64)?;
                b.materialise(rv, ty, repr)
            }
            None => Operand::Const(Const::Str(b.intern(","))),
        };
        let texts = b.into_temp(RValue::Array {
            elem: Ty::Str, elem_repr: Repr::F64, items: Vec::new(), on_stack: false
        }, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
        b.walk_tuple(&recv, items, |b, _, ty, load| {
            let value = b.materialise(load, ty.clone(), Repr::F64);
            let text = b.join_element(value, ty, Repr::F64, cx.span)?;
            b.push_array(&texts, text, &Ty::Str, Repr::F64);
            Ok(())
        })?;
        let out = b.join_op(texts, &Ty::Str, Repr::F64, sep, cx.span)?;
        return Ok((RValue::Use(out), cx.ty, cx.repr));
    }
    // `OpenTuple` and `ArrayMin` unwrap via `.inner()` to their underlying
    // `Ty::Array(elem)` (`TsArray *`) so mutators (`push`/`pop`/`shift`/
    // `unshift`/`splice`) operate directly on the backing `TsArray *`.
    let elem = crate::api::elem_of(&cx.recv_ty);
    b.array_method(cx.name(), recv, &elem, cx.call, cx.ty, cx.repr, cx.span)
}

impl<'a> Builder<'a> {
    /// `Array.fromAsync(src)` and `Array.fromAsync(src, map)`.
    ///
    /// A coroutine of its own rather than a loop in the caller. The member
    /// answers a promise from synchronous code, so a drain written where the
    /// call is would run every wait in the caller's turn and settle before the
    /// caller had the promise back. `taskGroup` is built the same way and for
    /// the same reason.
    ///
    /// The source and the mapper go into the frame; everything else the drain
    /// needs is a local, and `coro::split` spills the ones that are live
    /// across a wait exactly as it does for a body a program wrote.
    fn array_from_async(&mut self, cx: &Cx<'a>) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(out_ty) = cx.ty.inner().clone() else {
            return err(self.file, cx.span, "`Array.fromAsync` answers with a promise");
        };
        let out_ty = Arc::unwrap_or_clone(out_ty);
        if !matches!(out_ty.inner(), Ty::Array(_)) {
            return err(self.file, cx.span, "`Array.fromAsync` answers with an array");
        }
        let Some(se) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, cx.span, "`Array.fromAsync` needs a source to drain");
        };
        let (srv, src_ty, src_repr) = self.expr(se)?;
        let src = self.materialise(srv, src_ty.clone(), src_repr);
        let mapper = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
            None => None,
            Some(me) => {
                let (mrv, mty, mrr) = self.expr(me)?;
                let m = self.materialise(mrv, mty.clone(), mrr);
                Some((m, mty, mrr))
            }
        };

        let frame = self.frames.len() as u32;
        let mut slots = vec![FrameSlot {
            ll: src_ty.ll_repr(src_repr),
            ty: src_ty.clone(),
            cell: false,
            env: None,
        }];
        if let Some((_, mty, mrr)) = &mapper {
            slots.push(FrameSlot { ll: mty.ll_held(*mrr), ty: mty.clone(), cell: false, env: None });
        }
        self.frames.push(slots);
        let name = format!("ts.fromasync.{frame}");

        let map_ty = mapper.as_ref().map(|(_, t, r)| (t.clone(), *r));
        let saved = self.swap_out();
        let built =
            self.from_async_body(&name, frame, (&src_ty, src_repr), map_ty, &out_ty, cx.span);
        self.swap_in(saved);
        self.extra.push(built?);

        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(fr_l) = fr.local() else {
            return err(self.file, cx.span, "the `Array.fromAsync` frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame) },
            RValue::Use(src),
        ));
        if let Some((m, _, _)) = mapper {
            self.emit(StmtKind::Assign(
                Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame) },
                RValue::Use(m),
            ));
        }
        self.used_rt.insert("ts_spawn");
        let call = self.rt_call(
            "ts_spawn",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame}"))),
                Operand::Const(Const::ValueOps(out_ty)),
            ],
            cx.ty.clone(),
            Repr::F64,
        );
        Ok((call, cx.ty.clone(), cx.repr))
    }

    /// The drain itself: one value per turn, appended as it arrives.
    fn from_async_body(
        &mut self,
        name: &str,
        frame: u32,
        src: (&Ty, Repr),
        map: Option<(Ty, Repr)>,
        out_ty: &Ty,
        span: Span,
    ) -> R<Body> {
        let (src_ty, src_repr) = src;
        let Ty::Array(elem) = out_ty.inner().clone() else {
            return err(self.file, span, "`Array.fromAsync` answers with an array");
        };
        let elem = &*elem;
        self.body = Body::new(format!("{name}.body"), (out_ty.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls: vec!["ptr"], state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let source = self.body.new_local(src_ty.clone(), src_repr, Some("source".into()));
        self.emit(StmtKind::Assign(
            Place::Local(source),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let mapper = map.as_ref().map(|(mty, mrr)| {
            let m = self.body.new_local(mty.clone(), *mrr, Some("map".into()));
            self.emit(StmtKind::Assign(
                Place::Local(m),
                RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
            ));
            m
        });

        let elem_repr = self.elem_r(elem);
        let (size, _) = elem.layout(elem_repr, self.a.target);
        let made = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(size as i64)),
                Operand::Const(Const::Int(0)),
                Operand::Const(Const::ElemOps(elem.clone())),
            ],
            out_ty.clone(),
            Repr::F64,
        );
        let out = self.body.new_local(out_ty.clone(), Repr::F64, Some("out".into()));
        self.emit(StmtKind::Assign(Place::Local(out), made));

        // The index the mapper is handed, which both source shapes count and
        // only the array one steps with.
        let idx = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));

        // A stream is locked for the length of the drain and released at the
        // end of it, which is the same pair `for await` over one holds.
        let steps = Self::async_steps(src_ty).map(|(p, _)| p);
        if let Some(lock) = steps.and_then(|p| p.lock) {
            let rv = self.rt_call_args(lock, vec![Operand::Copy(Place::Local(source))]);
            self.emit(StmtKind::Eval(rv));
            self.used_rt.insert(lock);
        }

        let head = self.fresh();
        let step = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let taken = if let Some((pair, stepped)) = Self::async_steps(src_ty) {
            let (p, bits) =
                self.agen_step(Operand::Copy(Place::Local(source)), &stepped, span, pair.next)?;
            let done =
                self.into_temp(self.rt_call_args(pair.done, vec![p]), Ty::Bool, Repr::Int);
            self.used_rt.insert(pair.done);
            self.terminate(Term::If { cond: done, then: exit, else_: step });
            self.start(step);
            let sr = self.elem_r(&stepped);
            let raw = self.into_temp(
                RValue::FromBits(bits, stepped.clone()),
                stepped.clone(),
                Repr::F64,
            );
            let (rv, t, r) =
                self.convert(RValue::Use(raw), stepped.clone(), Repr::F64, &stepped, sr);
            (self.materialise(rv, t, r), stepped, sr)
        } else if let Ty::Array(held) = src_ty.inner().clone() {
            // An array is walked by index and each element waited on, which is
            // what makes `Array.fromAsync([p, q])` the same drain as
            // `Array.fromAsync(gen())` rather than a second mechanism.
            let len =
                self.into_temp(RValue::Len(Operand::Copy(Place::Local(source))), Ty::Num, Repr::Int);
            let more = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: more, then: step, else_: exit });
            self.start(step);
            let hr = self.elem_r(&held);
            let load = RValue::Load(Place::Index {
                base: source,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            });
            let v = self.into_temp(load, (*held).clone(), hr);
            let (rv, t, r) = self.await_settled(v, (*held).clone(), hr)?;
            (self.materialise(rv, t.clone(), r), t, r)
        } else {
            return err(
                self.file,
                span,
                format!("`Array.fromAsync` cannot drain `{src_ty}` yet"),
            );
        };

        let (value, vty, vr) = taken;
        // A mapper is called with the value and its index, and whatever it
        // answers is waited on by the same rule the source's steps are: an
        // `async` mapper is the reason the member takes one at all.
        let (value, vty, vr) = match mapper {
            None => (value, vty, vr),
            Some(m) => {
                let Ty::Fn(f) = self.body.locals[m as usize].ty.inner().clone() else {
                    return err(self.file, span, "`Array.fromAsync`'s mapper is not a function");
                };
                let ret = f.ret.clone();
                let rr = self.elem_r(&ret);
                let call = self.closure_call(
                    Callee::Closure(Operand::Copy(Place::Local(m))),
                    vec![value, Operand::Copy(Place::Local(idx))],
                    2,
                    ret.clone(),
                    rr,
                );
                let got = self.materialise(call, ret.clone(), rr);
                let (rv, t, r) = self.await_settled(got, ret, rr)?;
                (self.materialise(rv, t.clone(), r), t, r)
            }
        };

        let (conv, _, _) = self.convert(RValue::Use(value), vty, vr, elem, elem_repr);
        let held = self.materialise(conv, elem.clone(), elem_repr);
        let arr = Operand::Copy(Place::Local(out));
        let slot = self.slot_temp(elem.clone(), elem_repr, &arr);
        let push = self.rt_call("ts_array_push_slot", vec![arr], elem.clone(), elem_repr);
        self.emit(StmtKind::Assign(Place::Local(slot), push));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(held)));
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
        if let Some(unlock) = steps.and_then(|p| p.unlock) {
            let rv = self.rt_call_args(unlock, vec![Operand::Copy(Place::Local(source))]);
            self.emit(StmtKind::Eval(rv));
            self.used_rt.insert(unlock);
        }
        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }
}

/// `Array.fromAsync`, whose drain is a coroutine the builder writes.
pub fn from_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.array_from_async(&cx)
}
