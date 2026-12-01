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

/// `wss.publish(room, message)`, and `wss.publish(message)` for every socket.
///
/// The opcode comes from the argument's type exactly as `send`'s does, and
/// which of the two arities was written decides whether there is a room at
/// all: a string first and a message second is a room, and one argument is
/// everybody.
pub fn publish<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let args = &cx.call.arguments;
    let Some(first) = args.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`publish` needs something to send");
    };
    if args.len() > 2 {
        return err(b.file, cx.span, "`publish` takes a room and a message");
    }
    let (topic, msg) = match args.get(1).and_then(|a| a.as_expression()) {
        Some(second) => {
            let (rv, ty, repr) = b.expr(first)?;
            if !matches!(ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                return err(
                    b.file,
                    cx.span,
                    format!("a room is a string, and this is a `{}`", ty.inner()),
                );
            }
            (b.materialise(rv, ty, repr), second)
        }
        None => (Operand::Const(Const::Undef), first),
    };
    let (rv, ty, repr) = b.expr(msg)?;
    let arg = b.materialise(rv, ty.clone(), repr);
    let helper = match ty.inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_ws_server_publish_text",
        Ty::TypedArray(_) => "ts_ws_server_publish_bytes",
        other => {
            return err(
                b.file,
                cx.span,
                format!("`publish` takes a string or bytes, and this is a `{other}`"),
            )
        }
    };
    let rv = b.rt_call(helper, vec![recv, topic, arg], Ty::Num, Repr::F64);
    Ok((rv, Ty::Num, Repr::F64))
}
