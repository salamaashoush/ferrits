//! `node:path`.
//!
//! Nothing here reads the filesystem, so nothing here can fail: a path is a
//! string operation and `resolve` is the one that looks at anything outside
//! the program, which is the working directory.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Four entry points each, picked by the arity at the call: up to three
    // segments go straight in and anything longer packs them into an array,
    // which is the one allocation the short forms do not make.
    rt("ts_path_join1", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_join2", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_path_join3", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_path_join", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_resolve1", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_resolve2", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_path_resolve3", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_path_resolve", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_basename", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_path_dirname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_extname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_normalize", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_is_absolute", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_path_relative", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_path_parse", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_path_format", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
];
