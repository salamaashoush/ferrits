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
    rt(
        "ts_date_set",
        "double",
        &["ptr", "i32", "i32", "double", "double", "double", "double", "i64"],
        Flag::NOUNWIND,
    ),
    rt("ts_date_set_time", "double", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_date_parse", "double", &["ptr"], Flag::NOUNWIND),
    // The two English spellings that name no zone. The two that do are
    // `intl.rs`'s, the name being ICU's.
    rt("ts_date_utc_string", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_day_string", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_get_year", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_set_year", "double", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_date_iso", "ptr", &["ptr"], Flag::NONE),
    // The same string for `console.log`, which prints an invalid date as two
    // words where `toISOString` throws. Inspecting a value is not converting
    // one, and node prints `Invalid Date`.
    //
    // `ts_` and not `tsi_`, which `abi-check` is what says: emitted code calls
    // it, so it is part of the runtime's declared surface however internal to
    // the formatter it looks. `tsi_pg_event` beside it is the other half of
    // the same rule, called by the loop and named accordingly.
    rt("ts_date_inspect", "ptr", &["ptr"], Flag::NOUNWIND),
];
