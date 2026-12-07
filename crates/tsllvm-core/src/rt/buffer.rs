//! Node's `Buffer`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // What the bytes are, rather than what a decode of them would be.
    // `isUtf8` is `tsi_utf8_measure`, which is the question every decode here
    // already asks: a second scan would be a second opinion about what UTF-8
    // is.
    rt("ts_buf_is_utf8", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_buf_is_ascii", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_buf_is_encoding", "i32", &["ptr"], Flag::NOUNWIND),
    // A length that is not an integer or is negative is a `RangeError`, and an
    // encoding node does not have is a `TypeError`, so most of these throw.
    rt("ts_buf_alloc", "ptr", &["double", "double"], Flag::NONE),
    rt("ts_buf_alloc_unsafe", "ptr", &["double"], Flag::NONE),
    rt("ts_buf_from_str", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_buf_to_str", "ptr", &["ptr", "ptr", "double", "double"], Flag::NONE),
    rt("ts_buf_byte_length", "i64", &["ptr", "ptr"], Flag::NONE),
    rt("ts_buf_concat", "ptr", &["ptr", "double", "i32"], Flag::NONE),
    rt("ts_buf_equals", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    // `indexOf`, `lastIndexOf` and `includes`, one helper per kind of value
    // sought. The string's throws for an encoding it does not know.
    rt("ts_buf_index_of_str", "double", &["ptr", "ptr", "double", "ptr", "i32"], Flag::NONE),
    rt("ts_buf_index_of_bytes", "double", &["ptr", "ptr", "double", "i32"], Flag::NOUNWIND),
    rt("ts_buf_index_of_byte", "double", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_buf_compare", "i64", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_buf_copy", "i64", &["ptr", "ptr", "double", "double", "double"], Flag::NOUNWIND),
    rt("ts_buf_write", "i64", &["ptr", "ptr", "double", "double", "ptr"], Flag::NONE),
    // The length has to divide the width or node throws.
    rt("ts_buf_swap", "ptr", &["ptr", "i64"], Flag::NONE),
    rt("ts_buf_inspect", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_buf_to_json", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // An offset outside the buffer is a `RangeError`, so both throw.
    rt("ts_buf_write_num", "i64", &["ptr", "double", "double", "i64", "i32"], Flag::NONE),
    rt("ts_buf_write_big", "i64", &["ptr", "double", "ptr", "i64", "i32"], Flag::NONE),
    rt("ts_buf_read_var", "double", &["ptr", "double", "double", "i32", "i32"], Flag::NONE),
    rt("ts_buf_write_var", "i64", &["ptr", "double", "double", "double", "i32", "i32"], Flag::NONE),
    rt("ts_buf_copy_bytes_from", "ptr", &["ptr", "double", "double"], Flag::NONE),
];
