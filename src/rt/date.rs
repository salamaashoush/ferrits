//! `Date`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_now_ms", "i64", &[], Flag::NOUNWIND),
    // `Date`. One helper answers every getter, taking which field it is and
    // whether the question was asked in UTC, so sixteen members are sixteen
    // lines in `src/api/date.rs` and one function in the runtime.
    //
    // Only `toISOString` can throw, an instant that is not a date being a
    // `RangeError` rather than a string.
    rt("ts_date_new", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_date_now", "ptr", &[], Flag::NOUNWIND),
    rt("ts_date_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_time", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_field", "double", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_date_tz_offset", "double", &["ptr"], Flag::NOUNWIND),
    rt(
        "ts_date_utc",
        "double",
        &["double", "double", "double", "double", "double", "double", "double"],
        Flag::NOUNWIND,
    ),
    rt(
        "ts_date_local",
        "double",
        &["double", "double", "double", "double", "double", "double", "double"],
        Flag::NOUNWIND,
    ),
    rt("ts_date_iso", "ptr", &["ptr"], Flag::NONE),
];
