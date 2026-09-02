//! Iterators, generators and async generators.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Driving a generator runs the program's own code, so it throws whatever
    // that body throws.
    rt("ts_gen_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_next", "i32", &["ptr"], Flag::LOOP),
    rt("ts_gen_value", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_yield", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // An async generator steps by entering its body, which is the program's
    // own code and throws whatever that throws. `ts_agen_drop` runs the
    // frame's release, which is the compiler's code for the same reason.
    rt("ts_agen_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_step", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_agen_step_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_yield", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_iter_new", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_rest", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_next_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    // Where a chain leaves the iterator it walked, which is as far as it read
    // rather than at the end.
    rt("ts_iter_seek_back", "void", &["ptr", "i64"], Flag::NOUNWIND),
    // The count `take` and `drop` were given. A NaN or a negative is a
    // `RangeError` in node's own words, so this one throws.
    rt("ts_iter_limit", "i64", &["double"], Flag::NONE),
];
