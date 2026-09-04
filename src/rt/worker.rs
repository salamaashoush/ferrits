//! `node:worker_threads`, whose helpers are all one unit because a worker is a
//! loop and everything about it can leave work behind.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The `Worker` object, whose count both threads touch. `worker.c` says why
    // that one is atomic and nothing else is.
    rt("ts_worker_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The thread, given the entry point the emitter compiled for it. A worker
    // resolves no module and parses nothing: the specifier was a literal, so
    // the file behind it is a function this binary already has.
    // Two entry points: the module top level, and what lets go of what it
    // bound. The second runs after the worker's loop has drained rather than
    // at the end of the first, because the loop is where the work happens and
    // a binding cleared before it would be freed under the first callback.
    rt("ts_worker_start", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    // `workerData`, which is the one value that crosses without being copied:
    // a `SharedArrayBuffer`'s bytes are what both threads are meant to read
    // and its count is atomic for exactly this.
    rt("ts_worker_data", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // A message, in each direction. The same struct at both ends, so the pair
    // differs only in which loop it posts to.
    // The name `new Worker(f, { name })` gave a thread, answered at both ends
    // as node answers it: `threadName` inside and `w.threadName` outside.
    // Whether a handle keeps the loop it belongs to up. A worker's is the
    // hold `new Worker` took given back and taken again; a port's is an
    // override, its hold following the listener list.
    rt("ts_worker_ref", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_unref", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_ref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_unref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_current_name", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_thread_name", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_post", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_post", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The same two for a string, which is the one counted value that crosses.
    // It is shared rather than copied: a string here is immutable, so what a
    // structured clone would have made is a second one nothing can tell from
    // this, and `ts_share_str` at the send is what makes every later count of
    // it atomic.
    rt("ts_worker_post_str", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_post_str", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // And for everything else, which is *copied*. Four arguments because the
    // copy is the emitter's: the walk for this layout and the counting pair
    // the message releases the result with, neither of which the runtime could
    // write down.
    rt("ts_worker_post_obj", "void", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_post_obj", "void", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_on_message", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_on_exit", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `online`, which the worker posts through the same queue as a message
    // just before its own body runs, so it cannot arrive after one.
    rt("ts_worker_on_online", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_on_message", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `parentPort`, which is null on the main thread and is how a program asks
    // which end of the conversation it is on without a flag of its own.
    rt("ts_worker_parent_port", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_terminate", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_thread_id", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `isMainThread` and `threadId`, which were constants while a program
    // could not make a worker and are a thread-local read now that it can.
    rt("ts_worker_is_main", "i32", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_current_id", "double", &[], f(Flag::NOUNWIND, Flag::LOOP)),
];
