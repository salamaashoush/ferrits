//! Iterators, generators and async generators.

use super::{Flag, Rt, f, rt, Keeps, Own};

pub(super) static MEMBERS: &[Rt] = &[
    // Driving a generator runs the program's own code, so it throws whatever
    // that body throws.
    rt("ts_gen_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_next", "i32", &["ptr"], Flag::LOOP),
    rt("ts_gen_value", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_take_value", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_value_ops", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_gen_yield", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_take_close", "i32", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_send", "void", &["ptr", "i64", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_take_sent", "i64", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_sent_ops", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_forward_sent", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_return", "void", &["i64", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_returned", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_close", "void", &["ptr"], Flag::LOOP),
    rt("ts_gen_resume", "i32", &["ptr", "i32", "i64", "ptr"], Flag::LOOP),
    rt("ts_gen_throwing", "i32", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_throw_pending", "void", &[], Flag::LOOP),
    rt("ts_gen_forward_throw", "void", &["ptr"], Flag::LOOP),
    rt("ts_gen_reject_current", "void", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_step_try_reuse", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_step_cache_set", "void", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // An async generator steps by entering its body, which is the program's
    // own code and throws whatever that throws. `ts_agen_drop` runs the
    // frame's release, which is the compiler's code for the same reason.
    rt("ts_agen_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_step", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_agen_resume", "ptr", &["ptr", "i32", "i64", "ptr"], Flag::LOOP),
    rt("ts_agen_take_close", "i32", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_throwing", "i32", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_throw_pending", "void", &[], Flag::LOOP),
    rt("ts_agen_forward_throw", "void", &["ptr"], Flag::LOOP),
    rt("ts_agen_forward_throw_async", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_stream_values", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_step_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_yield", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_iter_new", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::ADDS_ELEMENTS),
    rt("ts_gen_over_iter", "ptr", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_gen_resumable", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_adapt", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_iter_close", "void", &["ptr"], Flag::LOOP),
    rt("ts_array_unknown_next", "i64", &["ptr", "i64", "ptr"], Flag::UNKNOWN),
    rt("ts_array_unknown_at", "ptr", &["ptr", "i64"], Flag::UNKNOWN).own(Own::SLOT0),
    rt("ts_array_as_unknown", "ptr", &["ptr"], Flag::UNKNOWN),
    rt("ts_array_store_num", "void", &["ptr", "i64", "double"], Flag::UNKNOWN),
    rt("ts_array_store_unknown", "void", &["ptr", "i64", "ptr"], Flag::NONE).own(Own::DEFAULT.keeps(Keeps::Into(&[2]))),
    rt("ts_array_push_unknown", "void", &["ptr", "ptr"], Flag::NONE).own(Own::DEFAULT.keeps(Keeps::Into(&[1]))),
    rt("ts_array_require_unknown_slots", "void", &["ptr"], Flag::NONE),
    rt("ts_array_holds", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_array_view_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_array_view_len", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_array_view_get", "ptr", &["ptr", "i64"], Flag::NONE),
    rt("ts_array_view_set", "void", &["ptr", "i64", "ptr"], Flag::NONE),
    rt("ts_array_view_push", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_array_view_unshift", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_array_view_insert", "void", &["ptr", "double", "ptr"], Flag::NONE),
    rt("ts_array_view_pop", "ptr", &["ptr"], Flag::NONE),
    rt("ts_array_view_shift", "ptr", &["ptr"], Flag::NONE),
    rt("ts_not_iterable", "void", &[], Flag::NONE),
    rt("ts_map_iter", "ptr", &["ptr", "ptr", "ptr"], Flag::UNKNOWN),
    // The typed cursors `keys()`, `values()` and `entries()` answer, whose
    // callback builds the element the type names rather than an `unknown`.
    rt("ts_map_iter_values", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND).own(Own::ADDS_VALUES),
    rt("ts_map_iter_keys", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND).own(Own::ADDS_VALUES),
    // The cursor for a callback reading a key or a value as an `unknown`,
    // which the table may not hold as one: it boxes by what the table holds.
    rt("ts_map_iter_boxed", "ptr", &["ptr", "ptr", "ptr", "i32", "i32"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_iter_rest", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_next_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    // Where a chain leaves the iterator it walked, which is as far as it read
    // rather than at the end.
    rt("ts_iter_seek_back", "void", &["ptr", "i64"], Flag::NOUNWIND),
    // The count `take` and `drop` were given. A NaN or a negative is a
    // `RangeError` in node's own words, so this one throws.
    rt("ts_iter_limit", "i64", &["double"], Flag::NONE),
];
