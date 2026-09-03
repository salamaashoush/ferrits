//! `node:child_process`'s synchronous half.
//!
//! Each runs a child to completion before it answers, so none of them reaches
//! the loop, and each raises node's own error for a command that failed or is
//! not there, so none of them is `NOUNWIND` either.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_exec_sync", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_exec_sync_text", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_exec_file_sync", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_exec_file_sync_text", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    // The asynchronous two, which hold the callback until the run finishes on
    // a pool thread. Each reaches the loop, and each can still fail to start.
    rt("ts_exec_async", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_exec_file_async", "void", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
];
