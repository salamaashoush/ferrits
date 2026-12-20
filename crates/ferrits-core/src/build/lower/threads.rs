//! `ferrits:threads`.

use super::super::*;
use super::Cx;

/// `publish(v)`: the walk the emitter writes for `v`'s type marks every
/// object `v` reaches, and the answer is `v` itself.
pub fn publish<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`publish` needs the value to publish");
    };
    let (rv, t, r) = b.expr(e)?;
    let value = b.materialise(rv, t.clone(), r);
    if crate::own::table::runtime_counts(&t) {
        let held = b.coerce(value.clone(), t.clone(), r, Repr::F64);
        let call = b.rt_call(
            "ts_publish_value",
            vec![held, Operand::Const(Const::PublishOf(t.inner().clone()))],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    Ok(b.convert(RValue::Use(value), t, r, &cx.ty, cx.repr))
}
