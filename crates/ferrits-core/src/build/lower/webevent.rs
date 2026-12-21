//! `MessageEvent.data`, which is the one member of the event objects that is
//! not a load.
//!
//! A message is text or it is bytes, and which of the two shapes bytes take is
//! the socket's `binaryType` rather than the message's. So the value comes out
//! from under one of three tags and the read is a switch: the box says which,
//! that member's own accessor answers it, and widening it into the union is
//! the same `convert` every other widening goes through.

use super::*;

/// One of the three: the helper that answers it and the type it comes back as.
type Reader = (&'static str, fn() -> Ty);

/// The three, in the order `runtime/event.h` numbers them.
const READERS: [Reader; 3] = [
    ("ts_event_data_str", || Ty::Str),
    ("ts_event_data_buffer", || Ty::ArrayBuffer),
    ("ts_event_data_blob", || Ty::Blob),
];

pub fn data<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((ev, ety)) = recv else {
        return err(b.file, span, "`data` needs a receiver".to_string());
    };
    // A port's message is the cell it crossed as, read at the event's own
    // type by the checked read a listener's annotation makes.
    if let Ty::PortEvent(t) = ety.inner() {
        let t = (**t).clone();
        let rv = b.rt_call("ts_event_data_value", vec![ev], Ty::Unknown, Repr::F64);
        return Ok(b.convert(rv, Ty::Unknown, Repr::F64, &t, Repr::F64));
    }
    let members: Vec<Ty> = READERS.iter().map(|(_, t)| t()).collect();
    let Some(idx) = b.a.sum_of(&members) else {
        // The checker interned this sum where it typed the read, so there is
        // one unless something read `data` without going through the table.
        return err(b.file, span, "`MessageEvent.data`'s union was never typed".to_string());
    };
    let of = Ty::Sum(idx);

    let kind = b.into_temp(
        b.rt_call_args("ts_event_data_kind", vec![ev.clone()]),
        Ty::Num,
        Repr::Int,
    );
    let out = b.temp(of.clone(), Repr::F64);
    let join = b.fresh();
    let mut arms: Vec<(Const, BlockId)> = Vec::new();
    let mut plan: Vec<(BlockId, &'static str, Ty)> = Vec::new();
    // The last is the default, so every value the runtime can answer lands
    // somewhere and the switch has no unreachable arm to keep well formed.
    for (i, (helper, ty)) in READERS.iter().enumerate() {
        let blk = b.fresh();
        if i + 1 < READERS.len() {
            arms.push((Const::Int(i as i64), blk));
        }
        plan.push((blk, helper, ty()));
    }
    let default = plan[plan.len() - 1].0;
    b.terminate(Term::Switch { scrutinee: kind, arms, default });
    for (blk, helper, ty) in plan {
        b.start(blk);
        let read = b.rt_call(helper, vec![ev.clone()], ty.clone(), Repr::F64);
        let (rv, got, gr) = b.convert(read, ty, Repr::F64, &of, Repr::F64);
        let value = b.materialise(rv, got, gr);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(value)));
        b.terminate(Term::Goto(join));
    }
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), of, Repr::F64))
}

/// `addEventListener(type, callback, { once })`.
///
/// The options are read here rather than passed on because what the runtime is
/// handed is a flag: an object it would have to look a field up in is a shape
/// this side already knows. `once` is the whole of what the standard's third
/// argument may carry here, and each of the other three is refused by name
/// where it is written: `capture` and `passive` describe a tree there is none
/// of, and `signal` wants an `AbortSignal` this surface has no other use for.
pub fn add_listener<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let target = cx.receiver(b)?;
    let args = &cx.call.arguments;
    let sig = cx.member.sig(&cx.recv_ty);
    let mut lowered = Vec::new();
    for i in 0..2 {
        let Some(e) = args.get(i).and_then(|a| a.as_expression()) else {
            return err(
                b.file,
                cx.span,
                "`addEventListener` takes the name and the listener".to_string(),
            );
        };
        let (rv, ty, repr) = b.expr(e)?;
        let (rv, ty, repr) = b.convert(rv, ty, repr, &sig.params[i], Repr::F64);
        lowered.push(b.materialise(rv, ty, repr));
    }
    let opts = args.get(2).and_then(|a| a.as_expression());
    if let Some(e) = opts {
        b.reject_unknown_options(e, &["once"], "addEventListener", cx.span)?;
    }
    let once = b.literal_flag(opts, "once", cx.span)?;
    let mut call = vec![target];
    call.append(&mut lowered);
    call.push(Operand::Const(Const::Bool(once)));
    let rv = b.rt_call("ts_target_add", call, Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// Lower a `MessageEvent`'s `data` expression into `(data_kind, data_raw, data_unknown)`.
///
/// Strings, `ArrayBuffer`s, and `Blob`s keep their typed slot so a `MessageEvent`
/// listener sees the exact union arm, while every value (including absent `data`,
/// which defaults to `null` per Node) is also boxed as `unknown` for `MessageEvent<T>`.
pub(in crate::build) fn lower_message_data<'a>(
    b: &mut Builder<'a>,
    expr: Option<&'a Expression<'a>>,
) -> R<(Operand, Operand, Operand)> {
    let Some(e) = expr else {
        let (rv, ty, repr) = b.convert(
            RValue::Use(Operand::Const(Const::Null)),
            Ty::Null,
            Repr::F64,
            &Ty::Unknown,
            Repr::F64,
        );
        let null_unk = b.materialise(rv, ty, repr);
        return Ok((
            Operand::Const(Const::Int(5)),
            Operand::Const(Const::Undef),
            null_unk,
        ));
    };
    let (rv, ty, repr) = b.expr(e)?;
    let val = b.materialise(rv, ty.clone(), repr);
    let (urv, uty, urepr) = b.convert(
        RValue::Use(val.clone()),
        ty.clone(),
        repr,
        &Ty::Unknown,
        Repr::F64,
    );
    let data_unknown = b.materialise(urv, uty, urepr);
    let (kind, raw) = if !ty.is_opt() {
        match ty.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => (0, val),
            Ty::ArrayBuffer => (1, val),
            Ty::Blob | Ty::File => (2, val),
            _ => (5, Operand::Const(Const::Undef)),
        }
    } else {
        (5, Operand::Const(Const::Undef))
    };
    Ok((Operand::Const(Const::Int(kind)), raw, data_unknown))
}

/// `MessageEvent.prototype.initMessageEvent(type, bubbles?, cancelable?, data?, origin?, lastEventId?, source?, ports?)`.
///
/// Node 27's undici implementation constructs and returns a new `MessageEvent`
/// with the supplied fields while leaving the receiver unchanged.
pub fn init_message_event<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let _recv = cx.receiver(b)?;
    let args_ast = &cx.call.arguments;
    let Some(type_expr) = args_ast.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`initMessageEvent` needs an event type".to_string());
    };
    let (rv, ty, repr) = b.expr_as(type_expr, &Ty::Str, Repr::F64)?;
    let ev_type = b.materialise(rv, ty, repr);

    let bubbles = match args_ast.get(1).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr_as(e, &Ty::Bool, Repr::Int)?;
            b.materialise(rv, ty, repr)
        }
        None => Operand::Const(Const::Bool(false)),
    };
    let cancelable = match args_ast.get(2).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr_as(e, &Ty::Bool, Repr::Int)?;
            b.materialise(rv, ty, repr)
        }
        None => Operand::Const(Const::Bool(false)),
    };
    let composed = Operand::Const(Const::Bool(false));

    let (data_kind, data_raw, data_unknown) =
        lower_message_data(b, args_ast.get(3).and_then(|a| a.as_expression()))?;

    let origin = match args_ast.get(4).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            b.materialise(rv, ty, repr)
        }
        None => Operand::Const(Const::Undef),
    };
    let last_id = match args_ast.get(5).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            b.materialise(rv, ty, repr)
        }
        None => Operand::Const(Const::Undef),
    };
    let source = match args_ast.get(6).and_then(|a| a.as_expression()) {
        Some(e) => {
            let want = Ty::EventTarget.opt_with(crate::ty::Nullish::NULL);
            let (rv, ty, repr) = b.expr_as(e, &want, Repr::F64)?;
            b.materialise(rv, ty, repr)
        }
        None => Operand::Const(Const::Undef),
    };
    let ports = match args_ast.get(7).and_then(|a| a.as_expression()) {
        Some(e) => {
            let want = Ty::Array(std::sync::Arc::new(Ty::EventTarget));
            let (rv, ty, repr) = b.expr_as(e, &want, Repr::F64)?;
            b.materialise(rv, ty, repr)
        }
        None => Operand::Const(Const::Undef),
    };

    let call = vec![
        ev_type,
        bubbles,
        cancelable,
        composed,
        data_kind,
        data_raw,
        data_unknown,
        origin,
        last_id,
        source,
        ports,
    ];
    let rv = b.rt_call("ts_message_event_new", call, cx.recv_ty.clone(), Repr::F64);
    Ok((rv, cx.recv_ty, Repr::F64))
}
