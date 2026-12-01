//! `node:querystring`, whose parser answers a table and whose writer is driven
//! from the call the way `JSON.stringify`'s is.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The parser. It builds a `Record<unknown>`, a repeated name holding an
    // array of every string it has had, so it needs the encoding the emitter
    // hands over for that type.
    rt("ts_qs_parse", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    // The decode with node's fallback in front of it: `%zz` answers `%zz`
    // where `decodeURIComponent` throws, so this one cannot.
    rt("ts_qs_unescape", "ptr", &["ptr"], Flag::NOUNWIND),

    // The writer. An object written at the call is a sequence of appends the
    // lowering emits, one per field, because the shape is known there; a
    // `Record` goes through the one call at the bottom, its names being known
    // only while it runs.
    rt("ts_qs_begin", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_qs_str", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_qs_num", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_qs_bool", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_qs_arr_str", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_qs_arr_f64", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_qs_arr_i64", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_qs_empty", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_qs_end", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_qs_stringify", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_qs_stringify_str", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
];
