//! `Uint8Array`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Typed arrays. Every one is a memset, a memcpy or a memchr, and none of
    // them throws: an index outside the array is clamped rather than refused,
    // which is what `Array.prototype.slice` does and what node does here.
    rt("ts_bytes_fill", "ptr", &["ptr", "double", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_set", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_bytes_slice", "ptr", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_index_of", "i64", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_includes", "i32", &["ptr", "double", "double"], Flag::NOUNWIND),
];
