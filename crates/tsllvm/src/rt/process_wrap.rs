//! node's `process_wrap` handle, in `runtime/child.c`.
//!
//! Spawning registers the reaper's descriptor, so it reaches the loop. None of
//! these calls a program's function, so none unwinds but the signal's name,
//! which can be one no platform has, and a descriptor that is not a pipe.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_process_new", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_process_spawn", "double", &["ptr", "ptr", "ptr", "ptr", "ptr", "i32", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_process_stdio", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_process_pid", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_process_kill", "double", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_process_signal", "double", &["ptr"], Flag::NONE),
    rt("ts_process_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_process_ref", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_process_unref", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_process_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_process_drop", "void", &["ptr"], Flag::NOUNWIND),
];
