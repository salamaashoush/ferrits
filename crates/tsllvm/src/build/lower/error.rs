//! `Error`'s statics.

use super::super::*;
use super::Cx;

/// `Error.isError(v)`, which the checker has already answered.
///
/// node reads a brand off the value, because a program there can hold one from
/// another realm or an object whose prototype is `Error.prototype` and which is
/// not an error. Neither exists here: every value has a type, and an error is a
/// class descending from `Error`. So this folds to a constant and there is
/// nothing left of the test at run time, which is the same trade
/// `util.types`'s predicates make.
///
/// The argument is still evaluated. `Error.isError(f())` has to call `f`.
pub fn is_error<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let at = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr(e)?;
            let _ = b.materialise(rv, t.clone(), r);
            t
        }
        None => Ty::Undef,
    };
    let answer = match at.inner() {
        Ty::Class(name) => crate::infer::Infer::derives_from(b.a, name, "Error"),
        _ => false,
    };
    Ok((RValue::Use(Operand::Const(Const::Bool(answer))), Ty::Bool, Repr::Int))
}
