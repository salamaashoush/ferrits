//! `Array.prototype`.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_array_new", "ptr", &["i64", "i64", "ptr"], Flag::NOUNWIND),
    rt("ts_array_ensure", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    // A length that is not one throws a `RangeError`.
    rt("ts_array_set_length", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_array_push_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_join", "ptr", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_array_slice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_index_keys", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_index_key", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_sort_keyed", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_array_search_from", "i64", &["double", "i64"], Flag::NOUNWIND),
    rt("ts_array_search_until", "i64", &["double", "i64"], Flag::NOUNWIND),
    rt("ts_array_concat", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_array_made_for", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_covariant_refuse", "void", &["ptr"], f(Flag::NOUNWIND, Flag::NORETURN)),
    rt("ts_array_reverse", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_pop_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_shift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_unshift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    // It calls the program's own comparator, so it throws whatever that
    // throws. Claiming otherwise cost the `try` around a `sort` its landing
    // pad, and the throw walked out of the process instead.
    rt("ts_array_sort", "void", &["ptr", "ptr", "i32", "i32"], Flag::NONE),
    rt("ts_array_sort_by", "void", &["ptr", "ptr", "i32", "ptr"], Flag::NONE),
    rt("ts_array_adopt", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // The removed elements move into the array this answers rather than being
    // retained into it, so neither of these touches a count.
    rt("ts_array_splice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_array_splice_drop", "void", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_array_insert_slot", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_array_copy_within", "void", &["ptr", "double", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_array_flat", "ptr", &["ptr", "double", "i64", "ptr"], Flag::NOUNWIND),
    // The one index in the surface that raises rather than clamping, which is
    // what `with` does and why this is not `tsi_clamp_index`.
    rt("ts_array_check_index", "i64", &["ptr", "double"], Flag::NONE),
];
