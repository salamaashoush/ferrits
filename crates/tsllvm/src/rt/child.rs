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
    // `spawnSync`, answering the run as a record rather than raising: the
    // directory, the input, the three routes, and the tables for the record
    // and for its `output` list.
    rt("ts_spawn_sync", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32", "ptr", "ptr"], Flag::NONE),
    rt("ts_spawn_sync_text", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32", "ptr", "ptr"], Flag::NONE),
];
