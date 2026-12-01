//! `node:diagnostics_channel`'s tracing channel, whose two registrations take
//! a handler per named sub-channel rather than one function.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// The five names node gives a tracing channel's sub-channels, in the order
/// `ts_tracing_subscribe` takes them.
const NAMES: [&str; 5] = ["start", "end", "asyncStart", "asyncEnd", "error"];

/// `subscribe(handlers)` and `unsubscribe(handlers)`, which differ only in the
/// mode and in whether the answer is looked at.
///
/// Two ways in, because an object written at the call has no shape to read:
/// the declared parameter is an options bag, so a literal there is a
/// `Record<string, unknown>` and only a value the program already holds
/// carries a layout. Both are the same five operands and the runtime cannot
/// tell them apart.
pub fn subscribe<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let what = cx.name();
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{what}` needs its handlers"));
    };
    // A handler per name, and the null the runtime reads as "this one was not
    // written" for the rest.
    let mut given: Vec<Operand> = vec![Operand::Const(Const::Undef); NAMES.len()];
    match e.without_parentheses() {
        Expression::ObjectExpression(o) => written_here(b, &cx, o, &mut given)?,
        _ => held_by(b, &cx, e, &mut given)?,
    }
    let mode = if what == "unsubscribe" { 2i64 } else { 0 };
    let mut args = vec![recv];
    args.extend(given);
    args.push(Operand::Const(Const::Int(mode)));
    let rv = b.rt_call("ts_tracing_subscribe", args, cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty, cx.repr))
}

/// The type a handler has, which is the plain channel's: a subscriber is
/// handed the message and the channel's name, in that order.
fn handler_ty(cx: &Cx<'_>) -> Ty {
    Ty::Fn(Arc::new(crate::ty::FnTy::new(
        vec![crate::api::val_of(&cx.recv_ty), Ty::Str],
        Ty::Void,
    )))
}

/// The object written out at the call, whose properties are read where they
/// stand. A name a tracing channel does not have is refused here, which the
/// other half cannot do: an object the program built elsewhere may carry
/// anything and node ignores what it does not know.
fn written_here<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    o: &'a ObjectExpression<'a>,
    given: &mut [Operand],
) -> R<()> {
    let what = cx.name();
    let want = handler_ty(cx);
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, format!("`{what}`'s handlers take no spread"));
        };
        let Some(name) = crate::infer::prop_name(&p.key) else {
            return err(
                b.file,
                cx.span,
                format!("`{what}`'s handlers have to be written out at the call here"),
            );
        };
        let Some(at) = NAMES.iter().position(|n| *n == name) else {
            return err(
                b.file,
                cx.span,
                format!(
                    "a tracing channel has no `{name}`; its five are `{}`",
                    NAMES.join("`, `")
                ),
            );
        };
        let (rv, t, r) = b.expr_as(&p.value, &want, Repr::F64)?;
        given[at] = b.materialise(rv, t, r);
    }
    Ok(())
}

/// An object the program is holding, whose fields are read out of its layout.
/// This is the half that matters for `unsubscribe`: node matches a subscriber
/// by function identity, so the object that subscribed is the one that has to
/// unsubscribe.
fn held_by<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    e: &'a Expression<'a>,
    given: &mut [Operand],
) -> R<()> {
    let what = cx.name();
    let (rv, ty, r) = b.expr(e)?;
    let held = b.materialise(rv, ty.clone(), r);
    let Ty::Shape(shape) = ty.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`{what}` takes an object of handlers, got `{ty}`"),
        );
    };
    let Some(base) = held.local() else {
        return err(b.file, cx.span, format!("`{what}` needs its handlers in a local"));
    };
    for (at, name) in NAMES.iter().enumerate() {
        let Some((index, field)) = b.a.shapes[shape as usize].field(name) else {
            continue;
        };
        let fty = field.ty.inner().clone();
        let load = RValue::Load(Place::Field {
            base,
            index: index as u32,
            owner: FieldOwner::Shape(shape),
        });
        given[at] = b.into_temp(load, fty, Repr::F64);
    }
    Ok(())
}
