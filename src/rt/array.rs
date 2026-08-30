//! `Array.prototype`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_array_new", "ptr", &["i64", "i64", "ptr"], Flag::NOUNWIND),
    rt("ts_array_ensure", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_array_push_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_join", "ptr", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_array_slice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_array_concat", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_array_reverse", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_pop_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_shift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_unshift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    // It calls the program's own comparator, so it throws whatever that
    // throws. Claiming otherwise cost the `try` around a `sort` its landing
    // pad, and the throw walked out of the process instead.
    rt("ts_array_sort", "void", &["ptr", "ptr", "i32", "i32"], Flag::NONE),
    rt("ts_array_adopt", "void", &["ptr", "ptr"], Flag::NOUNWIND),
];
