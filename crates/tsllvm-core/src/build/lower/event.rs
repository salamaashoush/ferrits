//! `on`, `once` and `off`, for every surface that has events.
//!
//! Nothing here is about sockets, and that is the point: `dgram.Socket` and
//! `http.Server` register listeners exactly as `net.Socket` does, so the
//! lookup lives once and each surface contributes rows to
//! `src/api/event.rs` rather than a copy of this.
//!
//! The lookup is the compiler's rather than the runtime's. The event name is a
//! string literal, so which helper stores this listener was decided before the
//! program ran, and what reaches the runtime is a store into a known field
//! rather than a name to hash and an arguments array to build.

use std::sync::Arc;
use super::*;
use super::Cx;

pub fn on<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    // Which of the three this is. `addListener` and `removeListener` are
    // node's own aliases for the first and the third, and
    // `removeEventListener` is the standard's.
    let once = match cx.name() {
        "addEventListener" => {
            b.literal_flag(cx.call.arguments.get(2).and_then(|a| a.as_expression()), "once", cx.span)?
        }
        _ => false,
    };
    let mode = match cx.name() {
        "once" => 1i64,
        "off" | "removeListener" | "removeEventListener" => 2,
        _ if once => 1,
        _ => 0,
    };
    // Which spelling, which decides the row and so the listener's parameter:
    // the arguments positionally, or one event object.
    let dom = crate::api::event::is_dom_method(cx.name());
    let Some(surface) = crate::api::surface_of(&cx.recv_ty) else {
        return err(b.file, cx.span, format!("`{}` has no events", cx.recv_ty));
    };
    // The checker has already refused a name that is not a literal and one
    // that is not an event of this surface, so this reads the same literal it
    // did rather than checking it again.
    let name = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(Expression::StringLiteral(s)) => s.value.to_string(),
        _ => {
            return err(b.file, cx.span, "an event name has to be written out".to_string())
        }
    };
    let Some(ev) = crate::api::event::find(surface, &name, dom) else {
        return err(b.file, cx.span, format!("`{surface}` has no `{name}` event"));
    };
    // Declared and not built. The checker has already said so, so reaching
    // here is a lowering running on a program that did not type; saying it
    // again beats emitting a call to the empty name.
    if ev.set.is_empty() {
        return err(
            b.file,
            cx.span,
            format!("`{surface}`'s `{name}` event is declared and not built yet"),
        );
    }
    // The checker interned whatever records this listener takes, so the same
    // rule run here finds them rather than making a second shape with a
    // different id.
    let mut want = crate::api::event::listener_ty_built(b.a, ev, &cx.recv_ty);
    // A message arrives as the cell it crossed as, so the entry the runtime
    // calls takes `any` and the program's listener is adapted to it.
    if ev.carries_message()
        && let Ty::Fn(f) = &mut want
    {
        Arc::make_mut(f).params.iter_mut().for_each(|p| *p = Ty::Any);
    }
    let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`on` needs a listener".to_string());
    };
    let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
    let cb = b.materialise(crv, ct, cr);
    // The counting pair for whichever parameter is a record, and null where
    // none is: the runtime builds that value and hands it over, so it needs
    // the pair the compiler emitted to release it afterwards. `Ty::Num` is not
    // counted, so asking for its operations is how null is spelled.
    // A message is the `unknown` cell it crossed as.
    let carried = match &want {
        _ if ev.carries_message() => Some(Ty::Unknown),
        Ty::Fn(f) => f.params.iter().find(|p| matches!(p, Ty::Shape(_))).cloned(),
        _ => None,
    };
    let ops = Operand::Const(Const::ElemOps(carried.unwrap_or(Ty::Num)));
    let call = b.rt_call(
        ev.set,
        vec![recv.clone(), cb, Operand::Const(Const::F64((mode as f64).to_bits())), ops],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    // Node answers the emitter, so registrations chain.
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
}

