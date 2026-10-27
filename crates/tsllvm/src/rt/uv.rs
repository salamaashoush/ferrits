//! node's `internalBinding("uv")`, in `runtime/sys.c`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_uv_errname", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_uv_errno_exception", "ptr", &["double", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_uv_spawn_exception", "ptr", &["double", "ptr", "ptr"], Flag::NOUNWIND),
];
