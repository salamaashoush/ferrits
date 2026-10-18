//! `node:child_process`'s synchronous half.
//!
//! Each runs a child to completion before it answers, so none of them reaches
//! the loop, and each raises node's own error for a command that failed or is
//! not there, so none of them is `NOUNWIND` either.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_exec_sync", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_exec_sync_text", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_exec_file_sync", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_exec_file_sync_text", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    // `spawnSync`, answering the run as a record rather than raising: the
    // directory, the input, the three routes, and the tables for the record
    // and for its `output` list.
    rt("ts_spawn_sync", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32", "ptr", "ptr"], Flag::NONE),
    rt("ts_spawn_sync_text", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32", "ptr", "ptr"], Flag::NONE),
    // The asynchronous two, which hold the callback until the run finishes on
    // a pool thread. Each reaches the loop, and each can still fail to start.
    rt("ts_exec_async", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_exec_file_async", "void", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::LOOP),

    // `spawn`, whose child the loop watches: the streams are read where the
    // poller says there is something to read and the exit arrives as an event.
    // Starting one registers a descriptor and a handler, so it reaches the
    // loop, and it can still refuse an argument list nothing could hold.
    rt("ts_spawn_child", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_spawn_child_with", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32"], Flag::LOOP),
    rt("ts_child_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_child_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Registering a listener neither throws nor reaches the loop; what it may
    // do is release the closure it replaces.
    rt("ts_child_on_spawn", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_child_on_exit", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_child_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_child_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_child_stdout", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_child_stderr", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_child_stdin", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_child_pid", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_child_killed", "i32", &["ptr"], Flag::NOUNWIND),
    // `null` until it has exited and null for one a signal took, which is the
    // absent-number payload `rt.h` names rather than a boxed double.
    rt("ts_child_exit_code", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_child_signal_code", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_child_kill", "i32", &["ptr", "ptr"], Flag::UNKNOWN),
];
