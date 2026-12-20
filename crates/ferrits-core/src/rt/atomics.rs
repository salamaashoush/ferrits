//! `Atomics`, of which one member needs no threads.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // A non-integer argument is a `TypeError` in node's own words, so this one
    // throws. `given` is whether the caller wrote an argument at all, which a
    // default cannot stand in for: `pause(undefined)` is allowed and
    // `pause(NaN)` is not.
    rt("ts_atomics_pause", "void", &["double", "i32"], Flag::NONE),
    // The six read-modify-writes under one helper: they differ only in the
    // builtin they reach, and the operation is a constant the call site wrote.
    // The kind beside it is the element's width and signedness, which the
    // receiver's type decided while compiling.
    //
    // None of these is `NOUNWIND`: an index outside the view is a `RangeError`
    // in node's own words and this raises the same one.
    rt("ts_atomics_rmw", "double", &["ptr", "double", "double", "i32", "i32"], Flag::NONE),
    rt("ts_atomics_load", "double", &["ptr", "double", "i32"], Flag::NONE),
    rt("ts_atomics_store", "double", &["ptr", "double", "double", "i32"], Flag::NONE),
    rt(
        "ts_atomics_compare_exchange",
        "double",
        &["ptr", "double", "double", "double", "i32"],
        Flag::NONE,
    ),
    rt("ts_atomics_is_lock_free", "i32", &["double"], Flag::NOUNWIND),
    // The parking pair. `wait` blocks the calling thread, so it leaves nothing
    // on the loop and is not a `LOOP` helper: what it holds up is the thread
    // itself.
    rt("ts_atomics_wait", "ptr", &["ptr", "double", "double", "double", "i32"], Flag::NONE),
    rt("ts_atomics_wait_async_try", "ptr", &["ptr", "double", "double", "double", "i32"], Flag::NONE),
    rt("ts_atomics_wait_async_pool", "ptr", &["ptr", "double", "double", "double", "i32"], Flag::NONE),
    rt("ts_atomics_notify", "double", &["ptr", "double", "double", "i32"], Flag::NONE),
];
