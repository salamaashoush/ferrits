//! `Stats`'s four instants, which are the `*Ms` fields in a `Date`.
//!
//! Three calls rather than a helper of its own: `ts_stats_field` already
//! answers the milliseconds and `ts_date_new` already wraps them, and a
//! `ts_stats_date` in `runtime/fs.c` would make every program that stats a
//! file link `date.c` for a property it may never read.
//!
//! The rounding in the middle is node's and is observable: a `TsStats` holds
//! the fraction the `timespec` carried, so `atimeMs` is 1788364496373.65 and
//! `atime` is the millisecond 374 rather than the 373 a truncation answers.
//! It is `ts_math_round` and not `llvm.round` because the two disagree on a
//! negative half, which is any instant before 1970.

use super::super::*;

/// The index into `TsStats`, which `src/api/stats.rs` names on the other side.
fn wrap<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
    field: i64,
    what: &str,
) -> R<(RValue, Ty, Repr)> {
    let Some((s, _)) = recv else {
        return err(b.file, span, format!("`{what}` needs a receiver"));
    };
    let ms = b.rt_call(
        "ts_stats_field",
        vec![s, Operand::Const(Const::Int(field))],
        Ty::Num,
        Repr::F64,
    );
    let ms = b.into_temp(ms, Ty::Num, Repr::F64);
    let whole = b.rt_call("ts_math_round", vec![ms], Ty::Num, Repr::F64);
    let whole = b.into_temp(whole, Ty::Num, Repr::F64);
    let rv = b.rt_call("ts_date_new", vec![whole], Ty::Date, Repr::F64);
    Ok((rv, Ty::Date, Repr::F64))
}

pub fn atime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap(b, recv, span, crate::api::stats::ATIME_MS, "atime")
}

pub fn mtime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap(b, recv, span, crate::api::stats::MTIME_MS, "mtime")
}

pub fn ctime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap(b, recv, span, crate::api::stats::CTIME_MS, "ctime")
}

pub fn birthtime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap(b, recv, span, crate::api::stats::BIRTHTIME_MS, "birthtime")
}

/// The same four on a `BigIntStats`, which is node's
/// `new Date(Number(this.atimeMs))`: the `*Ms` field there is a `bigint` of
/// whole milliseconds, so there is no fraction to round and the instant is the
/// millisecond a truncation answers.
fn wrap_whole<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
    field: i64,
    what: &str,
) -> R<(RValue, Ty, Repr)> {
    let Some((s, _)) = recv else {
        return err(b.file, span, format!("`{what}` needs a receiver"));
    };
    let ms = b.rt_call(
        "ts_stats_big_ms",
        vec![s, Operand::Const(Const::Int(field))],
        Ty::BigInt,
        Repr::F64,
    );
    let ms = b.into_temp(ms, Ty::BigInt, Repr::F64);
    let whole = b.rt_call("ts_bigint_to_f64", vec![ms], Ty::Num, Repr::F64);
    let whole = b.into_temp(whole, Ty::Num, Repr::F64);
    let rv = b.rt_call("ts_date_new", vec![whole], Ty::Date, Repr::F64);
    Ok((rv, Ty::Date, Repr::F64))
}

pub fn big_atime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap_whole(b, recv, span, crate::api::stats::ATIME_NS, "atime")
}

pub fn big_mtime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap_whole(b, recv, span, crate::api::stats::MTIME_NS, "mtime")
}

pub fn big_ctime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap_whole(b, recv, span, crate::api::stats::CTIME_NS, "ctime")
}

pub fn big_birthtime<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    wrap_whole(b, recv, span, crate::api::stats::BIRTHTIME_NS, "birthtime")
}
