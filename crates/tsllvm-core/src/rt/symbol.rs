//! `symbol`, whose identity is the pointer.

use super::{Flag, Rt, rt, Own};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_symbol_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_symbol_drop", "void", &["ptr"], Flag::NOUNWIND),
    // `Symbol()` and `Symbol(desc)`. The flag is which of the two was
    // written: `Symbol(undefined)` is the first, so an empty description and
    // no description are not the same value.
    rt("ts_symbol_new", "ptr", &["ptr", "i32"], Flag::NOUNWIND),
    // `Symbol.for(key)`, the one place two symbols are the same one.
    rt("ts_symbol_for", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_symbol_well_known", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_symbol_key_for", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_symbol_description", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_symbol_has_description", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_symbol_prop_key", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_symbol_to_string", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::UNTOUCHED),
];
