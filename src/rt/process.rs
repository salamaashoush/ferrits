//! `process`.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_argv", "ptr", &[], Flag::NOUNWIND),
    rt("ts_env", "ptr", &[], Flag::NOUNWIND),
    rt("ts_exit", "void", &["double"], f(Flag::NORETURN, Flag::NOUNWIND)),
    rt("ts_cwd", "ptr", &[], Flag::NOUNWIND),
    rt("ts_platform", "ptr", &[], Flag::NOUNWIND),
];
