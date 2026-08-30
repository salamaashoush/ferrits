//! `JSON.stringify`, as a writer the compiler drives.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `JSON.stringify`, as a writer the compiler drives. Nothing here walks a
    // value: the layout is the compiler's and what these do is append bytes,
    // which is why there is no `ts_json_stringify(value)` to be found.
    rt("ts_json_begin", "ptr", &["double", "ptr"], Flag::NOUNWIND),
    rt("ts_json_str", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_num", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_json_bool", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_json_null", "void", &["ptr"], Flag::NOUNWIND),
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
];
