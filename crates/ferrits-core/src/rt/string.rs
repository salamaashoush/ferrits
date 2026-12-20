//! `String.prototype`, the number formatting behind it, and the two `util`
//! helpers that work on a string.

use super::{Flag, Rt, f, f3, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_str_require_implicit", "void", &["i32"], Flag::NONE),
    rt("ts_str_concat", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // The pieces of a template literal or an `a + b + c` chain, as a stack
    // array the emitter fills. One call where folding pairwise was k-1.
    rt("ts_str_concat_n", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    // `acc = acc + x`, where the first piece is the target being written.
    rt("ts_str_append_n", "ptr", &["ptr", "i64"], Flag::NONE),
    // A question about a string answers a number and keeps nothing, so a
    // borrow of the string stays open across it: `k.length` on a key read
    // out of a table is the case that made every turn count.
    rt("ts_str_eq", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    // `new String(v)` and what reads one: a view of the primitive with a flag
    // in its header, and the record of the properties a program hangs on it,
    // which the write half makes when it has none and throws for a primitive.
    rt("ts_string_object", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_string_is_object", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_loose_eq", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_string_primitive", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_string_props", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_string_props_for", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_string_props_attach", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_num_to_str", "ptr", &["double"], Flag::NOUNWIND),
    // Throws a RangeError for a radix outside 2..36, exactly as node does, so
    // it is the one string helper that unwinds.
    rt("ts_num_to_radix", "ptr", &["double", "double"], Flag::NONE),
    rt("ts_num_to_exponential", "ptr", &["double", "double", "i32"], Flag::NONE),
    rt("ts_num_to_precision", "ptr", &["double", "double", "i32"], Flag::NONE),
    // `undefined` outside the string, so it answers a boxed double or null
    // rather than a number.
    rt("ts_str_code_point_at", "double", &["ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_int_to_str", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_bool_to_str", "ptr", &["i32"], Flag::NOUNWIND),
    // The two `String` statics that build a string out of numbers. Both take
    // any number of arguments, so both take the array the call site builds.
    rt("ts_str_from_char_code", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_lone", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_from_code_point", "ptr", &["ptr"], Flag::NONE),
    rt("ts_str_is_well_formed", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_to_well_formed", "ptr", &["ptr"], Flag::NOUNWIND),
    // `util`'s two string helpers. `styleText` throws on a format name it does
    // not have, which is the one thing about it that can fail.
    rt("ts_strip_vt", "ptr", &["ptr"], Flag::NOUNWIND),
    // `util.parseEnv`, whose rules are node's and are written out beside the
    // parser. It reads a string and builds a map, and reaches nothing else.
    rt("ts_parse_env", "ptr", &["ptr"], Flag::NOUNWIND),
    // The format arrives as an `unknown`, one style name or a list of them,
    // there being no spelling for `string | string[]` in a `'static` table.
    // After the text come `validateStream`, the stream it asks or null for
    // `process.stdout`, and the program's own printer for a value that is not
    // a name, null where the format's type admits nothing else.
    rt("ts_style_text", "ptr", &["ptr", "ptr", "i32", "ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_str_slice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_substring", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_substr", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_at", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_index", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_index_of", "i64", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_last_index_of", "i64", &["ptr", "ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_starts_with", "i32", &["ptr", "ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_ends_with", "i32", &["ptr", "ptr", "double", "i32"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_includes", "i32", &["ptr", "ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_upper", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_lower", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_trim", "ptr", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_str_repeat", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_str_pad", "ptr", &["ptr", "double", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_str_replace", "ptr", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_str_char_code_at", "double", &["ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_char_at", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_cmp", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_u16_len", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_chars", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_to_num", "double", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_array_key_index", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_array_num_index", "i64", &["double"], f(Flag::NOUNWIND, Flag::PURE)),
    rt("ts_array_key_property", "void", &["ptr"], f3(Flag::NORETURN, Flag::COLD, Flag::NOUNWIND)),
    rt("ts_parse_int", "double", &["ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_parse_float", "double", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_str_split", "ptr", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_new_lit", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_num_to_fixed", "ptr", &["double", "double"], Flag::NOUNWIND),
    // `normalize`, which is ICU's normaliser and so lives in
    // `runtime/intl.c`: that is the file that has ICU. Not `NOUNWIND`, a form
    // outside the four being the `RangeError` node throws.
    rt("ts_str_normalize", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_str_canonical", "ptr", &["ptr", "i32"], Flag::NONE),
    rt("ts_str_raw", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_raw_str", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_html", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
];
