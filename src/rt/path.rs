//! `node:path`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_path_join", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_basename", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_dirname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_extname", "ptr", &["ptr"], Flag::NOUNWIND),
];
