//! `ArrayBuffer`, and the views over it.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // A length that is not an integer, is negative, or is past what node's own
    // `kMaxLength` allows is a `RangeError` rather than an allocation that
    // fails further in, so the constructor throws.
    rt("ts_buffer_new", "ptr", &["double", "double", "i32"], Flag::NONE),
    // `new SharedArrayBuffer(n)`, which is the same bytes with the flag that
    // makes its count atomic, its views unregistered and its length fixed.
    rt("ts_buffer_new_shared", "ptr", &["double", "double", "i32"], Flag::NONE),
    rt("ts_buffer_slice_shared", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_buffer_growable", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_buffer_grow", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_buffer_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_buffer_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_buffer_byte_length", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_buffer_max_byte_length", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_buffer_resizable", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_buffer_detached", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_buffer_slice", "ptr", &["ptr", "double", "double"], Flag::NONE),
    // Both refuse a detached buffer and `resize` refuses a fixed-length one,
    // which is a `TypeError` in node rather than a no-op.
    rt("ts_buffer_resize", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_buffer_transfer", "ptr", &["ptr", "double", "i32", "i32"], Flag::NONE),
    // The same detach with the bytes handed over rather than copied, which is
    // what a `postMessage` transfer list asks for. Internal, `runtime/clone.c`
    // being its only caller.
    // (declared in `arraybuffer.h` as `tsi_buffer_hand_over`)
    // An offset that does not divide the width, or a length past the end, is a
    // `RangeError`.
    rt("ts_buffer_view", "ptr", &["ptr", "i64", "double", "double", "i32"], Flag::NONE),
    rt("ts_bytes_buffer", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_bytes_byte_offset", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_bytes_byte_length", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_bytes_per_element", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_bytes_subarray", "ptr", &["ptr", "double", "double"], Flag::NOUNWIND),
    // An offset outside the view is a `RangeError` here where an indexed read
    // of a typed array answers `undefined`, so both of these throw.
    rt("ts_view_get", "double", &["ptr", "double", "i64", "i32"], Flag::NONE),
    rt("ts_view_get_int", "i64", &["ptr", "double", "i64", "i32"], Flag::NONE),
    rt("ts_view_set", "void", &["ptr", "double", "double", "i64", "i32"], Flag::NONE),
    rt("ts_view_get_big", "ptr", &["ptr", "double", "i64", "i32"], Flag::NONE),
    rt("ts_view_set_big", "void", &["ptr", "double", "ptr", "i64", "i32"], Flag::NONE),
];
