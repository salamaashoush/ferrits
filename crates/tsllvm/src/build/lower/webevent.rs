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
    // A port's message is one type, so the read is one load by it: the same
    // three shapes `postMessage` sends by.
    if let Ty::PortEvent(t) = ety.inner() {
        let t = (**t).clone();
        let helper = match &t {
            Ty::Bool | Ty::BoolLit(_) => "ts_event_data_bool",
            Ty::Num | Ty::NumSet(_) => "ts_event_data_num",
            Ty::Opt(inner, _) if **inner == Ty::Num => "ts_event_data_num",
            _ => "ts_event_data_value",
        };
        let rv = b.rt_call(helper, vec![ev], t.clone(), Repr::F64);
        return Ok((rv, t, Repr::F64));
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
