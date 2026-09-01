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
    let Some((ev, _)) = recv else {
        return err(b.file, span, "`data` needs a receiver".to_string());
    };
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
