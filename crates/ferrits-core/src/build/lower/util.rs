//! `util.types` predicates.

use super::super::*;
use super::Cx;


pub fn type_is<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let at = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr(e)?;
            let value = b.into_temp(rv, t.clone(), r);
            if cx.name() == "isArrayBufferView" {
                let answer = b.array_buffer_view_test(value, &t);
                return Ok((RValue::Use(answer), Ty::Bool, Repr::Int));
            }
            t
        }
        None => Ty::Undef,
    };
    let answer = Builder::util_type_is(cx.name(), &at);
    Ok((RValue::Use(Operand::Const(Const::Bool(answer))), Ty::Bool, Repr::Int))
}

pub fn mark_promise_as_handled<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`util.markPromiseAsHandled` takes a Promise");
    };
    let (rv, t, r) = b.expr(arg)?;
    let p = b.materialise(rv, t.clone(), r);
    if matches!(t.inner(), Ty::Promise(_)) {
        let call = b.rt_call("ts_promise_mark_handled", vec![p], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}
