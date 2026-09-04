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
    rt("ts_par_run", "void", &["ptr", "ptr", "ptr", "ptr", "double", "double"], Flag::NONE),
];
