//! `node:module`.
//!
//! The compile cache, which a compiled program answers as switched off.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_module_enable_compile_cache", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_module_flush_compile_cache", "void", &[], Flag::NOUNWIND),
    rt("ts_module_compile_cache_dir", "ptr", &[], Flag::NOUNWIND),
];
