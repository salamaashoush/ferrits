//! `Map` and `Set`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_map_new", "ptr", &["i32", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_map_extend", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_map_slot", "ptr", &["ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_map_insert", "ptr", &["ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_map_delete", "i32", &["ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_map_clear", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_size", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_keys", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_values", "ptr", &["ptr"], Flag::NOUNWIND),
];
