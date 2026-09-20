//! Typed arrays, at every width.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_bytes_new", "ptr", &["i64", "double"], Flag::NONE),
    rt("ts_bytes_from_typed", "ptr", &["ptr", "i64", "i32", "i32"], Flag::NONE),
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
    // The comparator, or a null for the numeric order a typed array's own
    // `sort` answers with none. It calls the program's closure, so it throws
    // whatever that throws.
    rt("ts_bytes_sort", "ptr", &["ptr", "i64", "ptr"], Flag::NONE),
    rt("ts_bytes_to_sorted", "ptr", &["ptr", "i64", "ptr"], Flag::NONE),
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
    // The bounded halves, which write into a receiver the caller already has
    // and answer a `Transcoded` saying how far they got. Both may throw, so
    // neither is `NOUNWIND`.
    rt("ts_bytes_set_from_hex", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_bytes_set_from_base64", "ptr", &["ptr", "ptr", "i32", "i32"], Flag::NONE),
    // The `BigInt64Array` pair's forms of the members that take or answer an
    // element: the value is a counted pointer rather than a double, and eight
    // bytes of payload do not fit one exactly.
    rt("ts_bytes_fill_big", "ptr", &["ptr", "ptr", "double", "double", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_index_of_big", "i64", &["ptr", "ptr", "double", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_last_index_of_big", "i64", &["ptr", "ptr", "double", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_includes_big", "i32", &["ptr", "ptr", "double", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_with_big", "ptr", &["ptr", "double", "ptr", "i64"], Flag::NONE),
    rt("ts_bytes_sort_big", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_to_sorted_big", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_bytes_join_big", "ptr", &["ptr", "ptr", "i64"], Flag::NOUNWIND),
    // `ToInt64`, which the hardware conversion is not: a double outside an
    // `i64`'s range is poison under `fptosi` and defined in JavaScript, so
    // every store of one that is not already an integer comes through here.
    rt("ts_f64_wrap_i64", "i64", &["double"], f(Flag::NOUNWIND, Flag::PURE)),
    // A typed array holding what a `number[]` holds. The width comes as both
    // the element size, which is what the allocation needs, and the `TsPrim`
    // tag, which is what the store needs: `Int8Array` and `Uint8Array` are one
    // byte each and do not convert alike.
    // The last argument is which representation the source payload is in.
    // Assuming it was a double read an `i64` element as a denormal and stored
    // a zero, which is what `new Uint8Array([1, 2, 255])` answered.
    rt("ts_bytes_from_array", "ptr", &["ptr", "i64", "i32", "i32"], Flag::NOUNWIND),
    // `set` across widths, and from a `number[]`, which is eight-byte doubles
    // and so the `F64` width by another name. The same-width case is a
    // `memmove` and does not come here.
    rt("ts_bytes_set_wide", "void", &["ptr", "ptr", "double", "i32", "i32"], Flag::NOUNWIND),
];
