//! `ferrits:pty`, over `posix_openpt` and a fork.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The one that can throw, which is where a program can do something about
    // the failure: no pseudoterminal was free, or the child would not start.
    rt("ts_pty_open", "ptr", &["ptr", "ptr", "double", "double", "ptr", "ptr"], Flag::NONE),
    // The rest cannot. A descriptor that is not one answers nothing rather
    // than failing, because a pane whose child has gone is a state a program
    // is already in the middle of handling.
    rt("ts_pty_read", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_pty_write", "double", &["double", "ptr"], Flag::NOUNWIND),
    rt("ts_pty_resize", "void", &["double", "double", "double"], Flag::NOUNWIND),
    rt("ts_pty_alive", "i32", &["double"], Flag::NOUNWIND),
    rt("ts_pty_signal", "void", &["double", "double"], Flag::NOUNWIND),
    rt("ts_pty_close", "void", &["double", "double"], Flag::NOUNWIND),
];
