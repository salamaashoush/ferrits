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

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The memo lives for one clone, on the stack of the call that makes it.
    // The emitted walks are handed one and pass it down, and these two are the
    // whole of what is reached from outside `runtime/clone.c`.
    rt("ts_clone_find", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_function", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // `ferrits:threads`' publication: the marks and the walks no layout
    // decides, beside the clone a published value no longer needs.
    rt("ts_published", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_published_head", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_publish_mark", "i32", &["ptr"], Flag::NOUNWIND),
    // Throws node's `TypeError` where the walk met a value it may not
    // publish, once every mark it made is undone.
    rt("ts_publish_value", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_publish_refuse", "void", &["ptr"], Flag::NOUNWIND),
    // The stores into a type the program publishes, each throwing node's
    // frozen-object `TypeError` where the object is a published one.
    // Each reads a header and throws or does nothing, which is a lookup as
    // `READONLY` means it: before every store into anything a published type
    // reaches, they made half of a checker's bodies "may do anything" to the
    // effects analysis and ended every borrow held across them.
    rt("ts_publish_guard", "void", &["ptr", "ptr"], Flag::READONLY),
    rt("ts_publish_guard_head", "void", &["ptr", "ptr"], Flag::READONLY),
    rt("ts_publish_guard_index", "void", &["ptr", "double"], Flag::READONLY),
    rt("ts_publish_guard_grow", "void", &["ptr"], Flag::READONLY),
    rt("ts_publish_guard_shrink", "void", &["ptr"], Flag::READONLY),
    rt("ts_publish_str", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_publish_bigint", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_publish_elems", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_publish_map", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_publish_set", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_add", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // Each entry takes the root's counting operations as well, which is what
    // lets go of a copy the walk could not finish: a value under an `unknown`
    // may be one no walk copies, which is `DataCloneError` once the walk is
    // over and outside every emitted frame.
    rt("ts_clone_value", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    // The same with a transfer list, which is a move under another name and is
    // the memo's own mechanism: a buffer in the list is handed over before the
    // walk starts and filed under itself, so the walk finds it and copies
    // nothing. It throws where a buffer is shared or already detached, which
    // is what `tsi_buffer_hand_over` answers those with.
    rt("ts_clone_value_with", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    // The same walk for a copy that stays on this thread, which is every
    // `structuredClone`. What differs is the leaf: a string and a bigint are
    // *shared* for a send, because two threads then hold them, and a copy the
    // caller keeps needs no atomic count at all. Four times the walk over a
    // `string[]`, and one flag on the memo rather than a second family of
    // emitted walks.
    rt("ts_copy_value", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    // A string is shared rather than copied, so this is the one clone that
    // answers what it was given.
    rt("ts_clone_str", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // A `boolean | undefined`, which is a cell of its own where it is there:
    // a second cell holding the same word.
    rt("ts_clone_box", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // An `unknown`, whose shape is read off the value: the tag, what a
    // container says its slots hold, and for a described box the walk the
    // emitter files under the box's id in `@tsi_desc_clone`.
    rt("ts_clone_unknown", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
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
    // A `Date` is the instant it holds, and a `RegExp` its source and its
    // flags with `lastIndex` back at zero. Both are through the memo, so two
    // fields holding one of them hold one copy.
    rt("ts_clone_date", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_clone_regexp", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // A `bigint` is immutable, so it is shared rather than copied and this
    // answers what it was given, exactly as the string above does.
    rt("ts_clone_bigint", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // A typed array or a `DataView` that views a buffer, which copies the
    // buffer and views the copy at the same offset. An array that owns its
    // payload falls through to `ts_clone_plain`.
    rt("ts_clone_view", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // A `Blob`, whose bytes are copied. Immutable, so sharing one would be
    // observationally the copy but for `===`, which node answers false on.
    rt("ts_clone_blob", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // An `Error`, which is the one class a message may hold: node's clone
    // drops the prototype, and `message` and `name` are the shape that
    // survives it.
    rt("ts_clone_error", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // A view, as the value behind it copied by its own walk under a new
    // witness over the same table.
    rt("ts_clone_iface", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
];
