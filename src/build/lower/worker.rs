//! `postMessage`, whose helper is chosen by what crosses.
//!
//! The type carries what each end sends, so the argument's type here is
//! already the one `src/infer/ports.rs` read off the `message` listener's
//! annotation. What is left is which helper it goes through, and that is a
//! choice rather than a call, which is why this is `Custom` rather than a
//! second line in the table.
//!
//! Two shapes cross today. A `number` is eight bytes and always could. A
//! `string` is shared rather than copied: it is immutable, so the second one
//! node's structured clone would have made is one nothing can tell from this,
//! and sharing costs a store instead of a walk. Everything else is a compile
//! error naming the type, which is the contract: the alternative to a
//! divergence is stopping.

use super::super::*;
use super::Cx;

/// Whether a value of this type may cross a port, and how.
///
/// The two are the shapes a message can be *held* as rather than a list of
/// what is convenient: a number is a word and a string is a pointer to bytes
/// nobody may write. An array or an object would have to be copied, which is
/// a function the emitter does not write yet.
fn helper(what: &Ty, port: bool) -> Option<&'static str> {
    match what.inner() {
        Ty::Num => Some(if port { "ts_port_post" } else { "ts_worker_post" }),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            Some(if port { "ts_port_post_str" } else { "ts_worker_post_str" })
        }
        _ => None,
    }
}

pub fn post<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let port = matches!(cx.recv_ty.inner(), Ty::MessagePort(..));
    let want = crate::api::sends_of(&cx.recv_ty);
    let Some(helper) = helper(&want, port) else {
        return err(
            b.file,
            cx.span,
            format!(
                "a `{}` cannot cross a port: a message is a `number` or a `string`, and \
                 anything else would have to be copied, which this compiler does not write \
                 yet. What crosses is read off the annotation on the `message` listener at \
                 each end",
                b.a.show(&want)
            ),
        );
    };
    let recv = cx.receiver(b)?;
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`postMessage` needs the message");
    };
    let (rv, ty, r) = b.expr_as(arg, &want, Repr::F64)?;
    let v = b.materialise(rv, ty, r);
    let rv = b.rt_call(helper, vec![recv, v], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}
