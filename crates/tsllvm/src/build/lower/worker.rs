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
        Ty::Bool | Ty::BoolLit(_) => pick("ts_worker_post_bool", "ts_port_post_bool"),
        Ty::Opt(inner, _) if **inner == Ty::Num => pick("ts_worker_post", "ts_port_post"),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => pick("ts_worker_post_str", "ts_port_post_str"),
        Ty::Opt(inner, _) if matches!(&**inner, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {
            pick("ts_worker_post_str", "ts_port_post_str")
        }
        _ if crate::infer::crossable_pointer(what) => pick("ts_worker_post_obj", "ts_port_post_obj"),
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
    let vr = if matches!(want.inner(), Ty::Bool | Ty::BoolLit(_)) { Repr::Int } else { Repr::F64 };
    let (rv, ty, r) = b.expr_as(arg, &want, vr)?;
    let v = b.materialise(rv, ty, r);
    // The copy is made in the runtime rather than here, and the two constants
    // are what it needs to make one: the walk for this layout, which the
    // emitter writes, and the counting pair the message releases it with once
    // the other end's listener has had it.
    let args = if helper.ends_with("_obj") {
        // The transfer list, or a null where the program wrote none. A buffer
        // in it is handed over before the walk starts and filed under itself,
        // so wherever the value reaches it the walk finds the moved buffer and
        // copies nothing.
        let transfers = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
            Some(e) => {
                let want = Ty::Array(Box::new(Ty::ArrayBuffer));
                let (rv, ty, r) = b.expr_as(e, &want, Repr::F64)?;
                b.materialise(rv, ty, r)
            }
            None => Operand::Const(Const::Undef),
        };
        vec![
            recv,
            v,
            Operand::Const(Const::ElemOps(want.inner().clone())),
            Operand::Const(Const::CloneOf(want.clone())),
            transfers,
        ]
    } else {
        if cx.call.arguments.len() > 1 {
            return err(
                b.file,
                cx.span,
                "a transfer list moves buffers, and this message carries none: a `number` and \
                 a `string` cross without one",
            );
        }
        vec![recv, v]
    };
    let rv = b.rt_call(helper, args, Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// `receiveMessageOnPort(port)`, which takes one message off the port rather
/// than waiting for the loop to deliver it.
///
/// Two shapes, chosen by what the port carries, because a return value cannot
/// tell a number from a pointer: `null` is a message a `string | null` may be.
/// Which of them is a compile-time fact, so the branch is the emitter's.
pub fn receive<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`receiveMessageOnPort` needs a port");
    };
    let (prv, pty, pr) = b.expr(arg)?;
    if !matches!(pty.inner(), Ty::MessagePort(..)) {
        return err(
            b.file,
            cx.span,
            format!(
                "`receiveMessageOnPort` takes a `MessagePort`, and this is a `{}`",
                b.a.show(&pty)
            ),
        );
    }
    let carried = crate::api::sent_to(&pty);
    let Ty::Shape(shape) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`receiveMessageOnPort` answers a one-field record");
    };
    let port = b.materialise(prv, pty, pr);

    let out = b.temp(cx.ty.clone(), Repr::F64);
    let some = b.fresh();
    let none = b.fresh();
    let join = b.fresh();
    let has = b.rt_call("ts_port_has_message", vec![port.clone()], Ty::Bool, Repr::Int);
    let has = b.materialise(has, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond: has, then: some, else_: none });

    b.start(some);
    let (helper, ret, rr) = if crate::rc::runtime_counts(&carried) {
        ("ts_port_receive_ptr", carried, Repr::F64)
    } else {
        ("ts_port_receive_num", carried.clone(), b.a.elem_repr(&carried))
    };
    // The number comes back as a `double` whatever the program's own
    // representation is, so it is converted here rather than at the store.
    let got = b.rt_call(helper, vec![port], ret.clone(), Repr::F64);
    let got = b.materialise(got, ret.clone(), Repr::F64);
    let got = b.coerce(got, ret, Repr::F64, rr);
    let rec = b.into_temp(
        RValue::Object { shape, fields: vec![got], present: crate::mir::Presence::all(), spread: Vec::new(), on_stack: false },
        Ty::Shape(shape),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(rec)));
    b.terminate(Term::Goto(join));

    b.start(none);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), cx.ty.clone(), Repr::F64))
}
