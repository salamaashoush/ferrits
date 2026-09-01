//! `WebSocket.send`, whose opcode is decided by what was written at the call.
//!
//! A text frame and a binary frame are different things on the wire and a
//! receiver can tell them apart, so the choice is the argument's type rather
//! than a flag the runtime works out: a string is text and bytes are binary,
//! which is what node's own `send` does with the same two.

use super::super::*;
use super::Cx;

pub fn send<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`send` needs something to send");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let arg = b.materialise(rv, ty.clone(), repr);
    let helper = match ty.inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_ws_send_text",
        Ty::TypedArray(_) => "ts_ws_send_bytes",
        other => {
            return err(
                b.file,
                cx.span,
                format!("`send` takes a string or bytes, and this is a `{other}`"),
            )
        }
    };
    let rv = b.rt_call(helper, vec![recv, arg], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}
