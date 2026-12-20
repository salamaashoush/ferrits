//! Perceus reference-counting helpers for `Ty::NativeHandle` (`ferrits_ext`).

use super::*;

pub static MEMBERS: &[Rt] = &[
    rt("ts_ext_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ext_drop", "void", &["ptr"], Flag::NOUNWIND),
];
