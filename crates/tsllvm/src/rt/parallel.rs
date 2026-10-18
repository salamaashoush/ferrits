//! `tsllvm:parallel`, whose two helpers are a unit of their own so that the
//! `LOOP` flag stays off them.
//!
//! A call returns with every slice finished, so there is no completion to
//! drain: a program that writes `parMap` must not gain an event loop it would
//! otherwise not have, and `Flag::LOOP` is a property of a unit rather than of
//! a helper. That is the same reason `napi_async.c` is separate.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // How many ways a call splits, read before the call so that a partials
    // array is exactly as long as the number of slices that write into it.
    rt("ts_par_width", "double", &[], Flag::NOUNWIND),
    // The kernel the emitter wrote for this call site, the closure it calls,
    // the two arrays, the element count and where the range began. Not `NOUNWIND`: the kernel runs the
    // program's own code, and a helper that calls back into it has to say so or
    // the landing pad around the call is deleted.
    rt(
        "ts_par_run",
        "void",
        &["ptr", "ptr", "ptr", "ptr", "double", "double", "double"],
        Flag::NONE,
    ),
    // The fork-join half. Two thunks, two closures and somewhere to put each
    // answer: `join` pushes the second, runs the first, and either takes the
    // second back or waits for it by stealing on its behalf.
    rt(
        "ts_par_join",
        "void",
        &["ptr", "ptr", "ptr", "ptr", "ptr", "ptr"],
        Flag::NONE,
    ),
    // `parFilter`'s second pass, which needs a second array: where each slice
    // starts writing. Through the same splitter as the count that filled it.
    rt(
        "ts_par_scatter",
        "void",
        &["ptr", "ptr", "ptr", "ptr", "ptr", "double", "double"],
        Flag::NONE,
    ),
    // A scope, which is `join` for a number of tasks not known while
    // compiling. It owns them, because `spawn` returns before its task runs.
    rt("ts_par_scope_open", "ptr", &[], Flag::NONE),
    rt("ts_par_scope_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_par_scope_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_par_scope_spawn", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_par_scope_close", "void", &["ptr"], Flag::NONE),
    // The landing pad the compiler writes into every kernel and every thunk.
    // An exception raised on a pool thread has no handler above it, so this is
    // the handler: it takes the error out of the raise's two globals, and the
    // three helpers above raise it again on the thread that started the call.
    rt("ts_par_caught", "void", &[], Flag::NOUNWIND),
    // What hands a value to the threads: its count becomes the encoding's
    // negative half and every later dup and drop of it is atomic. One way
    // only, and only for the two shapes a parallel body may read.
    // `parSort` with the order the program wrote. It sorts the *indices*,
    // which is what lets one sort serve a width and a pointer both, and it
    // raises whatever the comparator raised once its own buffers are back.
    rt("ts_par_sort_by", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_share_str", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_share_array", "void", &["ptr"], Flag::NOUNWIND),
    // The deep half of the same question. `ts_share_array` reaches an array's
    // elements through `eops` and no further, which is exact for a string and
    // blind past one, so what a record holds is a walk the emitter writes and
    // these three are what it is made of: the mark on a value the compiler
    // laid out, the mark on one the runtime laid out, and the loop over an
    // array's elements.
    rt("ts_share_mark", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_share_head", "i32", &["ptr"], Flag::NOUNWIND),
    // The mark on an object of a class that lives for the program, whose
    // count is persistent from the start and so cannot be the mark.
    rt("ts_share_lifetime", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_share_elems", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // The one call from outside a walk, which is a trampoline: the walk is a
    // symbol the emitter wrote and the MIR cannot call one through an address.
    rt("ts_share_value", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // A parallel merge sort over a typed array, in place. The elements are
    // lifted to doubles for the same reason the sequential sort lifts them:
    // every width round-trips exactly through one, so a single comparison
    // serves thirteen. Answers the array, which is what `sort` does.
    rt("ts_par_sort", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    // The pool's width, its stack size and its name, all three settled before
    // the first parallel call. Answers whether it was in time.
    rt("ts_par_configure", "i32", &["double", "double", "ptr"], Flag::NOUNWIND),
];
