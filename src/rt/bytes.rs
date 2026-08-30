//! Typed arrays, at every width.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Typed arrays. Every one is a memset, a memcpy or a memchr, and none of
    // them throws: an index outside the array is clamped rather than refused,
    // which is what `Array.prototype.slice` does and what node does here.
    rt("ts_bytes_fill", "ptr", &["ptr", "double", "double", "double", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_set", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_bytes_slice", "ptr", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_index_of", "i64", &["ptr", "double", "double", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_includes", "i32", &["ptr", "double", "double", "i64"], Flag::NOUNWIND),
    // Moving elements rather than converting them, so `elem_size` is the whole
    // of what they need and the width does not reach them.
    rt("ts_bytes_copy_within", "ptr", &["ptr", "double", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_reverse", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_bytes_to_reversed", "ptr", &["ptr"], Flag::NOUNWIND),
    // Reading an element back as a `number`, which is where signedness lives,
    // so these do take the width.
    rt("ts_bytes_sort", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_to_sorted", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_last_index_of", "i64", &["ptr", "double", "double", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_join", "ptr", &["ptr", "ptr", "i64"], Flag::NOUNWIND),
    // The one that refuses rather than clamps: `with` has to answer an array
    // of the same length, so an index outside it has no answer and throws.
    rt("ts_bytes_with", "ptr", &["ptr", "double", "double", "i64"], Flag::NONE),
    rt("ts_bytes_truncate", "void", &["ptr", "i64"], Flag::NOUNWIND),
    // The ES2026 pairs. Text that is not the alphabet is a `SyntaxError`, so
    // the two that read throw and the two that write do not.
    rt("ts_bytes_to_hex", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_bytes_from_hex", "ptr", &["ptr"], Flag::NONE),
    rt("ts_bytes_to_base64", "ptr", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_bytes_from_base64", "ptr", &["ptr", "i32", "i32"], Flag::NONE),
    // `ToInt64`, which the hardware conversion is not: a double outside an
    // `i64`'s range is poison under `fptosi` and defined in JavaScript, so
    // every store of one that is not already an integer comes through here.
    rt("ts_f64_wrap_i64", "i64", &["double"], Flag::NOUNWIND),
];
