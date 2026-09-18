//! `AbortSignal`'s statics, which are the two that answer a signal nothing
//! owns a controller for.

use super::super::*;
use super::Cx;

/// `AbortSignal.abort(reason)`, which is a signal already at its end.
///
/// `Custom` rather than a table line because the helper is handed the reason's
/// counting pair, and `Ops` speaks for what the *result* carries: a `Signal`
/// and not the `Error` that goes into it.
pub fn abort<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let want = Ty::Class("Error".into());
    if cx.call.arguments.is_empty() {
        let rv = b.rt_call("ts_signal_aborted_default", vec![], Ty::Signal, Repr::F64);
        return Ok((rv, Ty::Signal, Repr::F64));
    }
    let args = b.args_as(cx.call, std::slice::from_ref(&want), &[Repr::F64])?;
    let Some(reason) = args.into_iter().next() else {
        return err(b.file, cx.span, "`AbortSignal.abort` needs a reason");
    };
    let rv = b.rt_call(
        "ts_signal_aborted_with",
        vec![reason, Operand::Const(Const::ElemOps(want))],
        Ty::Signal,
        Repr::F64,
    );
    Ok((rv, Ty::Signal, Repr::F64))
}
