//! `JSON.stringify`, as a writer the compiler drives.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `JSON.stringify`, as a writer the compiler drives. Nothing here walks a
    // value: the layout is the compiler's and what these do is append bytes,
    // which is why there is no `ts_json_stringify(value)` to be found.
    rt("ts_json_begin", "ptr", &["double", "ptr"], Flag::NOUNWIND),
    rt("ts_json_active", "ptr", &[], Flag::NOUNWIND),
    rt("ts_json_str", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // A raw value's text, written out as it stands: no quoting and no reading
    // of it as a number, which is the whole of what `JSON.rawJSON` is for.
    rt("ts_json_raw", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // The same value on the way in, which is where the text is checked: an
    // object, an array or anything with whitespace round it is a `SyntaxError`
    // naming itself, so it can throw.
    rt("ts_json_raw_new", "ptr", &["ptr"], Flag::NONE),
    rt("ts_json_num", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_json_bool", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_json_null", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_absent", "void", &[], Flag::NONE),
    // A `Date`, which node reaches through `Date.prototype.toJSON`: the ISO
    // string, and `null` for an instant that is not one. Written at the type
    // the way a `Buffer`'s form is, because that is where a document's shape
    // is decided.
    rt("ts_json_date", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_key", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_key_str", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // The compact form: the name arrives with its punctuation attached, so
    // the writer decides no separator at all.
    rt("ts_json_lit_num", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_json_lit_bool", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_json_lit_str", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_lit_key", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // A name and its value together, which is what a layout's field is and
    // what two calls made into two of everything.
    rt("ts_json_field_num", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_json_field_bool", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_json_field_str", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_index", "void", &["ptr", "double"], Flag::NOUNWIND),
    // A whole array of scalars in one call, which is what knowing the element
    // type buys: the open, every element and the close together.
    rt("ts_json_arr_f64", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_i64", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_str", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_obj_open", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_obj_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_open", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_end", "ptr", &["ptr"], Flag::NOUNWIND),
    // What a writer stops on. A type that can hold itself is the one kind of
    // value that can hold itself in fact, so only its writer keeps the path,
    // and a `BigInt` has no document at all. Both are node's `TypeError`.
    rt("ts_json_enter", "void", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_json_leave", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_at", "void", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_json_bigint", "void", &["ptr"], Flag::COLD),
    rt("ts_json_date_unknown", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    // The reader, which is the one call here that walks a value rather than a
    // layout: nothing knows a document's shape until it has been read. It
    // throws on anything that is not JSON, so it is the only member of this
    // table that can unwind.
    rt("ts_json_parse", "ptr", &["ptr"], Flag::UNKNOWN),
    rt("ts_json_parse_sources", "ptr", &["ptr"], Flag::UNKNOWN),
    rt("ts_json_src_at", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_json_src_get", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_json_src_str", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    // `JSON.parse` at a type: the cursor the emitted reader drives, a call a
    // token. Every one can throw, the document being whatever it is.
    rt("ts_json_read_begin", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_read_end", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_json_read_str", "ptr", &["ptr"], Flag::NONE),
    rt("ts_json_read_num", "double", &["ptr"], Flag::NONE),
    rt("ts_json_read_bool", "i32", &["ptr"], Flag::NONE),
    rt("ts_json_read_null", "i32", &["ptr"], Flag::NONE),
    rt("ts_json_read_arr", "i32", &["ptr"], Flag::NONE),
    rt("ts_json_read_arr_next", "i32", &["ptr"], Flag::NONE),
    rt("ts_json_read_name", "ptr", &["ptr", "i32"], Flag::NONE),
    rt("ts_json_read_key", "i32", &["ptr", "ptr", "i32", "i32"], Flag::NONE),
    rt("ts_json_read_open", "i32", &["ptr", "ptr", "i32", "i32"], Flag::UNKNOWN),
    rt("ts_json_read_rest", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_name_index", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_spread_source", "i32", &["ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_json_read_kind", "i32", &["ptr"], Flag::NONE),
    rt("ts_json_read_tag", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_json_read_tag_num", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_json_read_arr_rest", "void", &["ptr", "i32"], Flag::NONE),
    rt("ts_json_read_unknown", "ptr", &["ptr"], Flag::UNKNOWN),
    rt("ts_json_read_missing", "void", &["ptr"], Flag::COLD),
    // And the way back out. Every other type is walked where the call is,
    // the layout being known there; an `unknown` holds an array of them and a
    // record of them, so the walk has no end at compile time and is a loop at
    // run time instead.
    // The third is the writer the builder emits for a described box, which
    // runs the program's own code and so may throw.
    rt("ts_json_unknown", "void", &["ptr", "ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_json_unwritten", "i32", &["ptr", "ptr"], Flag::UNKNOWN),
];
