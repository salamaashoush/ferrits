//! The `Number` statics.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// `Number.isInteger` and friends, which are tests rather than calls into
    /// the runtime.
    pub(in crate::build) fn number_static(
        &mut self,
        c: &'a CallExpression<'a>,
        prop: &str,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, format!("`Number.{prop}` takes one argument"));
        };
        // Which of three the argument is, by its type: a number, which is
        // tested; a number that may be absent, which is tested and is false
        // where absent; or a type with no number in it, which is false.
        let (rv, t, r) = self.expr(arg)?;
        let num = |t: &Ty| matches!(t, Ty::Num | Ty::NumSet(_));
        // The optional before `inner`, which would look through it.
        let shape = match &t {
            Ty::Opt(..) => t.clone(),
            other => other.inner().clone(),
        };
        match shape {
            ref n if num(n) => {
                let (rv, t, r) = self.convert(rv, t, r, &Ty::Num, Repr::F64);
                let v = self.materialise(rv, t, r);
                self.number_test(prop, v, c.span)
            }
            Ty::Opt(inner, nullish) if num(&inner) => {
                let v = self.materialise(rv, t.clone(), r);
                // Absent is false. An optional `number` is a double whose
                // absence is one of its spare NaNs, so that is a test of the
                // bits; any other is a cell, absent where the pointer is.
                let missing = if inner.is_num() {
                    let bits = self.into_temp(RValue::ToBits(v.clone()), Ty::Num, Repr::Int);
                    let mut any = Operand::Const(Const::Bool(false));
                    for (allowed, pattern) in [(nullish.undef, crate::ty::OPT_NUM_UNDEF), (nullish.null, crate::ty::OPT_NUM_NULL)] {
                        if allowed {
                            let hit = self.into_temp(
                                RValue::Binary(BinOp::Eq, bits.clone(), Operand::Const(Const::Int(pattern as i64))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            any = self.into_temp(RValue::Binary(BinOp::BitOr, any, hit), Ty::Bool, Repr::Int);
                        }
                    }
                    any
                } else {
                    self.is_nullish(v.clone(), &t)
                };
                let out = self.temp(Ty::Bool, Repr::Int);
                let (gone, here, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: missing, then: gone, else_: here });
                self.start(gone);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                self.terminate(Term::Goto(join));
                self.start(here);
                let x = if inner.is_num() {
                    v
                } else {
                    self.into_temp(RValue::Unbox(v, Ty::Num), Ty::Num, Repr::F64)
                };
                let (rv, _, _) = self.number_test(prop, x, c.span)?;
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int))
            }
            ref other if !self.may_hold_number(other) => {
                let _ = self.materialise(rv, t.clone(), r);
                Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int))
            }
            // A value that may or may not be a number is asked which it is,
            // and answers the test where it is one and `false` where it is
            // anything else, which is what these four say of a string.
            ref other @ (Ty::Unknown | Ty::Sum(_)) => {
                let v = self.materialise(rv, t.clone(), r);
                let span = c.span;
                self.dispatch_members(v, other, Ty::Bool, Repr::Int, span, |b, held, member| {
                    if !matches!(member, Ty::Num | Ty::NumSet(_)) {
                        return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
                    }
                    let (rv, t, r) = b.convert(RValue::Use(held), member, Repr::F64, &Ty::Num, Repr::F64);
                    let x = b.materialise(rv, t, r);
                    b.number_test(prop, x, span)
                })
            }
            other => err(
                self.file,
                arg.span(),
                format!(
                    "`Number.{prop}` of a `{}`, which may or may not hold a number, is not built \
                     yet; narrow it with `typeof x === \"number\"` first",
                    self.a.show(&other)
                ),
            ),
        }
    }

    /// Whether a value of this type can be a number at run time: a union or
    /// an `unknown` may, a string or an object may not.
    fn may_hold_number(&self, t: &Ty) -> bool {
        match t {
            Ty::Num | Ty::NumSet(_) | Ty::Unknown | Ty::Any | Ty::JsValue => true,
            Ty::Opt(inner, _) => self.may_hold_number(inner),
            Ty::Sum(_) => self.a.tagged_members(t).is_none_or(|m| m.iter().any(|m| self.may_hold_number(m))),
            _ => false,
        }
    }

    fn number_test(&mut self, prop: &str, v: Operand, span: Span) -> R<(RValue, Ty, Repr)> {
        match prop {
            // x is an integer when truncating it changes nothing *and* it is
            // finite. NaN fails the first on its own, differing from itself;
            // an infinity does not, `trunc` of one being itself, so this used
            // to answer true for `Infinity` where node answers false. The
            // magnitude test below is what both arms need and what
            // `isSafeInteger` already had.
            //
            // `isSafeInteger` asks one more thing, and sharing this without it
            // answered true for 2^53: an integer is safe when it is the only
            // one a double spells, which stops at 2^53 - 1. The two shared an
            // arm the way `at` and `charAt` shared a helper.
            "isInteger" | "isSafeInteger" => {
                let t = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.trunc.f64".into(), "double"),
                        args: vec![v.clone()],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let whole = self.into_temp(
                    RValue::Binary(BinOp::Eq, v.clone(), t),
                    Ty::Bool,
                    Repr::Int,
                );
                let mag = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args: vec![v],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let (op, limit) = if prop == "isInteger" {
                    (BinOp::Lt, f64::INFINITY.to_bits())
                } else {
                    (BinOp::Le, 9007199254740991f64.to_bits())
                };
                let small = self.into_temp(
                    RValue::Binary(op, mag, Operand::Const(Const::F64(limit))),
                    Ty::Bool,
                    Repr::Int,
                );
                Ok((RValue::Binary(BinOp::BitAnd, whole, small), Ty::Bool, Repr::Int))
            }
            // NaN is the only value that differs from itself.
            "isNaN" => Ok((RValue::Binary(BinOp::Ne, v.clone(), v), Ty::Bool, Repr::Int)),
            "isFinite" => {
                let abs = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args: vec![v],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let inf = Operand::Const(Const::F64(f64::INFINITY.to_bits()));
                Ok((RValue::Binary(BinOp::Lt, abs, inf), Ty::Bool, Repr::Int))
            }
            other => err(self.file, span, format!("`Number.{other}` is not a test")),
        }
    }
}

/// `Number.prototype.valueOf`, which is the receiver.
pub fn value_of<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    Ok(b.convert(RValue::Use(recv), Ty::Num, cx.repr, &cx.ty, cx.repr))
}

/// The `Number` statics, which the checker has already given a type.
pub fn statik<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.number_static(cx.call, cx.name())
}

pub fn value_of_arm<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (_, ty, repr, _) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
            let r = b.operand_repr(&recv);
            Ok(b.convert(RValue::Use(recv), Ty::Num, r, &ty, repr))
}

/// `valueOf` on a primitive wrapper, which is the receiver.
///
/// A `boolean` is one machine bit here and a `bigint` is a counted value; in
/// neither case is there a wrapper object to unwrap, so the call is the
/// receiver and folds away rather than costing a helper and the counting
/// either side of it.
pub fn identity<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let from = cx.recv_ty.clone();
    Ok(b.convert(RValue::Use(recv), from, cx.recv_repr, &cx.ty, cx.repr))
}
