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

/// `structuredClone`, which is `postMessage`'s copy under another name.
///
/// The same emitted walk and the same refusal, deliberately: a value that may
/// cross a port is a value this can copy, and one that may not is one it
/// cannot. Two paths would be two answers to one question.
///
/// A `number` and a `boolean` are their own bytes, so the copy of one is the
/// value. A `string` is immutable, so the copy of one is the string; node's
/// makes a second and no program can tell the two apart.
pub fn structured_clone<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`structuredClone` needs a value to copy");
    };
    let (rv, ty, r) = b.expr(arg)?;
    if !crate::rc::runtime_counts(&ty) {
        return Ok((rv, ty, r));
    }
    if let Err(why) = crate::infer::crossable(b.a, &ty) {
        return err(b.file, cx.span, format!("`structuredClone` cannot copy this: {why}"));
    }
    let v = b.materialise(rv, ty.clone(), r);
    // `{ transfer }`, or a null where the program wrote none. A buffer named
    // there is handed over before the walk starts and filed under itself, so
    // wherever the value reaches it the walk finds the moved buffer and copies
    // nothing.
    let opts = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let want = Ty::Array(Box::new(Ty::ArrayBuffer));
    let transfers = b
        .option_as(opts, "transfer", &want, Repr::F64, cx.span)?
        .unwrap_or(Operand::Const(Const::Undef));
    let out = b.rt_call(
        "ts_clone_value_with",
        vec![v, Operand::Const(Const::CloneOf(ty.clone())), transfers],
        ty.clone(),
        r,
    );
    Ok((out, ty, r))
}
