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
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let args = self.args_as(c, &[Ty::Num], &[Repr::F64])?;
        let Some(v) = args.first().cloned() else {
            return err(self.file, c.span, format!("`Number.{prop}` takes one argument"));
        };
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
            "parseFloat" => {
                let rv = self.rt_call("ts_parse_float", vec![v], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            "parseInt" => {
                let radix = args
                    .get(1)
                    .cloned()
                    .unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
                let rv = self.rt_call("ts_parse_int", vec![v, radix], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            other => err(self.file, 
                c.span,
                format!("`Number.{other}` is not supported yet in the MIR builder"),
            ),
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
    b.number_static(cx.call, cx.name(), cx.ty, cx.repr)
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
