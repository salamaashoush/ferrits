//! The structured clone's runtime half.
//!
//! The walk itself is written by the emitter, one function per layout, because
//! the compiler is the side that knows the fields. What is here is the part no
//! layout decides: the memo that makes two fields holding one object clone to
//! two fields holding one copy, and the three array shapes.
//!
//! Not `worker.c`'s, though `postMessage` is what wanted it: `structuredClone`
//! is a global a program with no threads in it calls, and a unit of its own is
//! what keeps a program that calls neither from linking either.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The memo lives for one clone. `ts_clone_value` is the whole of its life
    // for a caller that wants a copy and nothing else; the emitted walks are
    // handed one and pass it down.
    rt("ts_clone_memo_new", "ptr", &[], Flag::NOUNWIND),
    rt("ts_clone_memo_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_clone_find", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_add", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_value", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // The same with a transfer list, which is a move under another name and is
    // the memo's own mechanism: a buffer in the list is handed over before the
    // walk starts and filed under itself, so the walk finds it and copies
    // nothing. It throws where a buffer is shared or already detached, which
    // is what `tsi_buffer_hand_over` answers those with.
    rt("ts_clone_value_with", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    // A string is shared rather than copied, so this is the one clone that
    // answers what it was given.
    rt("ts_clone_str", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // The three arrays, which differ only in what an element costs: nothing,
    // a share, or a clone of its own.
    rt("ts_clone_plain", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_strs", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_elems", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // The bytes of a buffer, copied; and the bytes of a *shared* one, which
    // are the one thing that crosses without being copied and the one thing
    // that may.
    rt("ts_clone_buffer", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_shared", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // A table, whose key and value each get a walk of their own or none: a
    // number key and a number value are their own words.
    rt("ts_clone_map", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_set", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
];
