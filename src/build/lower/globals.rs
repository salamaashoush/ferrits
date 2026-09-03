//! The global functions: `parseInt`, `isNaN`, `String`, `setTimeout` and the
//! rest of what is callable without naming an object.

use super::super::*;
use super::Cx;


pub fn call<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    match b.global_fn(cx.name(), cx.call, cx.ty.clone(), cx.repr)? {
        Some(out) => Ok(out),
        None => err(b.file, cx.span, format!("`{}` is not supported", cx.name())),
    }
}

/// `unref`, `ref` and `refresh` on a `Timeout`, each of which answers the
/// timer so a program can chain, which is what node's do.
pub fn timer<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let helper = match cx.name() {
        "unref" => "ts_timeout_unref",
        "ref" => "ts_timeout_ref",
        _ => "ts_timeout_refresh",
    };
    let call = b.rt_call(helper, vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::Timeout, cx.repr))
}

/// `unref` and `ref` on an `Immediate`, which answer it so a program can
/// chain exactly as a timer's do. There is no `refresh`: node's `Immediate`
/// has none, an immediate having no delay to restart.
pub fn immediate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let helper =
        if cx.name() == "unref" { "ts_immediate_unref" } else { "ts_immediate_ref" };
    let call = b.rt_call(helper, vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::Immediate, cx.repr))
}
