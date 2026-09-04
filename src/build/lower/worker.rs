//! `postMessage`, whose helper is chosen by what crosses.
//!
//! The type carries what each end sends, so the argument's type here is
//! already the one `src/infer/ports.rs` read off the `message` listener's
//! annotation. What is left is which helper it goes through, and that is a
//! choice rather than a call, which is why this is `Custom` rather than a
//! second line in the table.
//!
//! Three shapes cross. A `number` is eight bytes and always could. A `string`
//! is shared rather than copied: it is immutable, so the second one node's
//! structured clone would have made is one nothing can tell from this, and
//! sharing costs a store instead of a walk. Everything else is **copied**,
//! which is node's own semantics: `postMessage` structured-clones, so a sender
//! that keeps its value sees an unchanged one. The copy is the function the
//! emitter wrote for that layout, which the call names as a constant, and the
//! runtime makes the memo that spans it.

use super::super::*;
use super::Cx;

/// Which helper a message of this type goes through.
///
/// The order matters. `number | null` is a double carrying a payload no
/// arithmetic produces, so it goes the way a number does; `string | null` is
/// the string's own pointer, `null` being a singleton and `undefined` the null
/// pointer.
fn helper(what: &Ty, port: bool) -> Option<&'static str> {
    let pick = |a, b| Some(if port { b } else { a });
    match what {
        Ty::Num | Ty::NumSet(_) => pick("ts_worker_post", "ts_port_post"),
        Ty::Opt(inner, _) if **inner == Ty::Num => pick("ts_worker_post", "ts_port_post"),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => pick("ts_worker_post_str", "ts_port_post_str"),
        Ty::Opt(inner, _) if matches!(&**inner, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {
            pick("ts_worker_post_str", "ts_port_post_str")
        }
        Ty::Array(_) | Ty::Tuple(_) | Ty::Shape(_) => pick("ts_worker_post_obj", "ts_port_post_obj"),
        Ty::Opt(inner, _) if matches!(&**inner, Ty::Array(_) | Ty::Tuple(_) | Ty::Shape(_)) => {
            pick("ts_worker_post_obj", "ts_port_post_obj")
        }
        _ => None,
    }
}

pub fn post<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let port = matches!(cx.recv_ty.inner(), Ty::MessagePort(..));
    let want = crate::api::sends_of(&cx.recv_ty);
    let Some(helper) = helper(&want, port) else {
        // `crossable` is the one place that decides, so its reason is the one
        // reported. A listener's annotation is refused where it is written and
        // this is the same question asked of a type nothing annotated.
        let why = crate::infer::crossable(b.a, &want)
            .err()
            .unwrap_or_else(|| format!("a `{}` has no helper", b.a.show(&want)));
        return err(
            b.file,
            cx.span,
            format!(
                "this cannot cross a port: {why}. What crosses is read off the annotation on \
                 the `message` listener at each end"
            ),
        );
    };
    let recv = cx.receiver(b)?;
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`postMessage` needs the message");
    };
    let (rv, ty, r) = b.expr_as(arg, &want, Repr::F64)?;
    let v = b.materialise(rv, ty, r);
    // The copy is made in the runtime rather than here, and the two constants
    // are what it needs to make one: the walk for this layout, which the
    // emitter writes, and the counting pair the message releases it with once
    // the other end's listener has had it.
    let args = if helper.ends_with("_obj") {
        vec![
            recv,
            v,
            Operand::Const(Const::ElemOps(want.inner().clone())),
            Operand::Const(Const::CloneOf(want.clone())),
        ]
    } else {
        vec![recv, v]
    };
    let rv = b.rt_call(helper, args, Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}
