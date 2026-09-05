//! `util.types`, every one of which the checker decides.

use super::super::*;
use super::Cx;


/// A `util.types` predicate. The type is known here, so the call is a constant
/// and there is nothing left of it at run time; the argument is still
/// evaluated, because it may have done something.
pub fn type_is<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let at = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr(e)?;
            let _ = b.materialise(rv, t.clone(), r);
            t
        }
        None => Ty::Undef,
    };
    let answer = Builder::util_type_is(cx.name(), &at);
    Ok((RValue::Use(Operand::Const(Const::Bool(answer))), Ty::Bool, Repr::Int))
}
