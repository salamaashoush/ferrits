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
    //
    // The worker, then what it is handed, then the thread: `workerData` is
    // copied between the first and the last by the helper its type picks,
    // exactly as a message is.
    rt("ts_worker_new", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The same for a file the program names by a value, found by its path
    // among the rows the emitter wrote, which `ts_set_worker_files` hands
    // over before the program's first statement.
    rt("ts_worker_new_at", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_set_worker_files", "void", &["ptr", "i64"], Flag::LOOP),
    // A file written as a string, which node resolves against the working
    // directory and refuses unless it says it is a path.
    rt("ts_worker_path", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_worker_data_num", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_data_bool", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_data_str", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The copy can throw `DataCloneError`, and the thread can fail to start.
    rt("ts_worker_data_obj", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_worker_run", "void", &["ptr"], Flag::LOOP),
    // `workerData` as the worker reads it: the `unknown` cell a message of
    // that value would have been delivered as.
    rt("ts_worker_data", "ptr", &[], f(f(Flag::NOUNWIND, Flag::LOOP), Flag::UNKNOWN)),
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
    rt("ts_port_has_ref", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_start", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A port is the conversation and which end this value stands for, and it
    // has a count of its own: it never crosses a port, so unlike the worker
    // underneath it only one thread ever holds one.
    rt("ts_port_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Both ends stop, and both hear `close`, which was measured against node
    // rather than assumed.
    rt("ts_port_close", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_on_close", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The synchronous drain, which is the second consumer of the list the loop
    // drains. Two helpers rather than one with a tag: the compiler knows which
    // shape a port carries, and `null` is a message a `string | null` may be,
    // so a return value cannot tell a number from a pointer.
    // Told once before the program's first statement, by the emitter, where
    // the program reaches any of the three below.
    rt("ts_port_want_inbox", "void", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_receive", "ptr", &["ptr"], f(f(Flag::NOUNWIND, Flag::LOOP), Flag::UNKNOWN)),
    rt("ts_port_has_message", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A channel is a conversation with no thread under it, and its two ends
    // are ports like any other.
    // `environmentData`, which is a per-thread table and not a shared one: a
    // worker gets a snapshot taken where `new Worker` ran, which is node's
    // semantics and was measured rather than assumed.
    rt("ts_env_data_set", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_env_data_get", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_channel_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_channel_port", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_current_name", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_thread_name", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_post", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_post", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    // And for a `boolean`, which is neither a double nor a pointer: what
    // differs is the listener's own parameter, and calling a closure through
    // the wrong one reads the value out of the wrong register.
    rt("ts_worker_post_bool", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_post_bool", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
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
    // Five, the last being the transfer list: a buffer in it is handed over
    // rather than copied, which is a move the memo already knows how to
    // express. It throws where a buffer is shared or already detached, so
    // neither of these claims `NOUNWIND`.
    rt("ts_worker_post_obj", "void", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_port_post_obj", "void", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_worker_on_message", "void", &["ptr", "ptr", "double", "ptr"], f(f(Flag::NOUNWIND, Flag::LOOP), Flag::UNKNOWN)),
    rt("ts_worker_on_exit", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_on_error", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `online`, which the worker posts through the same queue as a message
    // just before its own body runs, so it cannot arrive after one.
    rt("ts_worker_on_online", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_on_message", "void", &["ptr", "ptr", "double", "ptr"], f(f(Flag::NOUNWIND, Flag::LOOP), Flag::UNKNOWN)),
    rt("ts_port_add_message", "void", &["ptr", "ptr", "double", "ptr"], f(f(Flag::NOUNWIND, Flag::LOOP), Flag::UNKNOWN)),
    rt("ts_port_get_onmessage", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_set_onmessageerror", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_port_get_onmessageerror", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `parentPort`, which is null on the main thread and is how a program asks
    // which end of the conversation it is on without a flag of its own.
    rt("ts_worker_parent_port", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_terminate", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_cpu_usage", "ptr", &["ptr", "double", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_heap_stats", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_post_to_thread", "ptr", &["double", "ptr", "double"], Flag::LOOP),
    rt("ts_worker_thread_id", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `isMainThread` and `threadId`, which were constants while a program
    // could not make a worker and are a thread-local read now that it can.
    rt("ts_worker_is_main", "i32", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_worker_current_id", "double", &[], f(Flag::NOUNWIND, Flag::LOOP)),
];
