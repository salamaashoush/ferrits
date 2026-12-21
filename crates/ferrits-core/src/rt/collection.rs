//! `Map` and `Set`.

use super::{Flag, Rt, f, rt, Contents, Keeps, Own};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_map_new", "ptr", &["i32", "ptr", "ptr"], Flag::NOUNWIND).own(Own::READS.in_region("ts_map_new_in")),
    rt("ts_map_new_in", "ptr", &["ptr", "i32", "ptr", "ptr", "i32"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_map_new_proto", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)).own(Own::UNTOUCHED),
    rt("ts_map_new_view", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)).own(Own::UNTOUCHED),
    rt("ts_map_get_str_unknown", "ptr", &["ptr", "ptr"], Flag::UNKNOWN).own(Own::RUNS),
    rt("ts_map_get_str_unknown_own", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)).own(Own::SLOT0),
    rt("ts_map_can_match_keys", "i64", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::READS),
    rt("ts_array_unbox_f64", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)).own(Own::READS),
    rt("ts_map_view_source", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)).own(Own::SLOT0),
    rt("ts_record_match_inline", "i32", &["ptr", "ptr", "i64", "ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_map_inline_get", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::UNKNOWN)).own(Own::SLOT0),
    rt("ts_map_extend", "void", &["ptr", "ptr"], Flag::NOUNWIND).own(Own::WRITES_VALUES),
    rt("ts_map_slot", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_map_slot_int", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_map_slot_f64", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_map_slot_str", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_map_poison_str", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND).own(Own::WRITES_VALUES),
    rt("ts_map_missed_str", "void", &["ptr", "ptr"], Flag::NONE).own(Own::ADDS_VALUES),
    rt("ts_map_whole", "void", &["ptr"], Flag::NONE).own(Own::ADDS_VALUES),
    rt("ts_map_has_str", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::READS),
    rt("ts_map_is_null_proto", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_set_null_proto", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_set_proto", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::UNKNOWN).own(Own::DEFAULT.keeps(Keeps::Into(&[1])).contents(Contents::WritesValues)),
    rt("ts_map_get_proto", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_proto_has", "i32", &["ptr", "ptr"], Flag::UNKNOWN).own(Own::RUNS),
    rt("ts_map_adopt_values", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_map_adopt_kind", "void", &["ptr", "i32", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_map_slot_sum_int", "ptr", &["ptr", "i64", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_slot_sum_f64", "ptr", &["ptr", "double", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_slot_sum_str", "ptr", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    // The three that read the table's key kind first, for a lookup through a
    // type that does not say it.
    rt("ts_map_slot_any_int", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_map_slot_any_f64", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_map_slot_any_str", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_map_slot_read_number", "i64", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_slot_holds_string", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::READS),
    rt("ts_map_slot_read_string", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_map_values_boxable", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_narrow_values", "i32", &["ptr", "ptr"], Flag::NOUNWIND).own(Own::WRITES_VALUES),
    rt("ts_map_slot_unknown", "i64", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_record_values_unknown", "ptr", &["ptr"], Flag::UNKNOWN),
    rt("ts_map_set_str_unknown", "void", &["ptr", "ptr", "ptr"], Flag::UNKNOWN).own(Own::DEFAULT.keeps(Keeps::Into(&[1, 2])).contents(Contents::WritesValues)),
    rt("ts_map_set_query", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_query", "ptr", &["ptr", "ptr", "ptr", "i64", "ptr"], Flag::NONE),
    rt("ts_map_matches", "i32", &["ptr", "i32", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_map_values_are", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_set_property_get", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_global_record", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_map_property_get", "ptr", &["ptr", "ptr", "i64"], Flag::UNKNOWN).own(Own::RUNS),
    rt("ts_map_set_value", "void", &["ptr", "double", "ptr", "i64"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Into(&[2, 3])).contents(Contents::WritesValues)),
    rt("ts_map_set_int", "void", &["ptr", "i64", "i64"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Into(&[2])).contents(Contents::WritesValues)),
    rt("ts_map_set_f64", "void", &["ptr", "double", "i64"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Into(&[2])).contents(Contents::WritesValues)),
    rt("ts_map_set_str", "void", &["ptr", "ptr", "i64"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Into(&[1, 2])).contents(Contents::WritesValues)),
    rt("ts_map_set_str_hint", "void", &["ptr", "ptr", "i64", "i32"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Into(&[1, 2])).contents(Contents::WritesValues)),
    rt("ts_map_is_empty", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::READS),
    rt("ts_map_insert", "ptr", &["ptr", "double", "ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Into(&[2])).contents(Contents::WritesValues)),
    rt("ts_map_delete", "i32", &["ptr", "double", "ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::WritesValues)),
    rt("ts_map_clear", "void", &["ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::WritesValues)),
    rt("ts_map_size", "double", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::READS),
    rt("ts_map_own_names", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::AddsValues)),
    rt("ts_record_keys", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_record_values", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_record_own_names", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_keys", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::AddsValues)),
    // The same as `unknown`s, and one entry's halves the same way, for a walk
    // over a table whose type said nothing of what it holds: the table says.
    rt("ts_map_keys_unknown", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_map_walk_key_unknown", "i64", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_map_walk_val_unknown", "i64", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_map_values", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::ADDS_VALUES),
    // The walk in place a `for...of` over a table is: the next live position
    // and the three fields of the entry there, each an interior pointer that
    // borrows the table exactly as a lookup's slot does.
    rt("ts_map_walk_open", "void", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::ADDS_VALUES),
    rt("ts_map_walk_close", "void", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::ADDS_VALUES),
    rt("ts_record_walk_open", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_record_walk_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_record_walk_bound", "i64", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_record_walk_key", "ptr", &["ptr", "ptr", "ptr", "i64"], Flag::NOUNWIND),
    rt("ts_record_order_open", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_record_step_next", "i64", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_record_step_key", "ptr", &["ptr", "ptr", "i64"], Flag::NOUNWIND),
    rt("ts_record_step_val", "ptr", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_map_walk_next", "i64", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_walk_kn", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_walk_ks", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_map_walk_val", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::READONLY)),
    // The seven set operations the 2025 standard adds. Each answers a fresh
    // set and changes neither argument, so each is a counted value the caller
    // owns and none of them can throw.
    rt("ts_set_union", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_set_intersection", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_set_difference", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_set_symmetric_difference", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_set_is_subset_of", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_set_is_superset_of", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_set_is_disjoint_from", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    // Whether a string array holds a string, which `module.isBuiltin` asks
    // of a name that was not written out. An array `includes` is emitted as a
    // loop, the comparison depending on the element type; this is the one
    // element type C ever has to ask about.
    rt("ts_str_array_has", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    // `Object.fromEntries(map)`: the same table under the other type, a
    // `Dict` and a `Map<string, V>` being one runtime object. The entries and
    // the index are copied rather than rebuilt, a string key hashing by value.
    rt("ts_dict_from_map", "ptr", &["ptr"], Flag::NOUNWIND),
    // Symbol-keyed properties on a record (`TsMap`), stored in a lazily
    // allocated side table keyed by `TsSymbol *` pointer identity.
    rt("ts_dict_get_sym", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_dict_set_sym", "void", &["ptr", "ptr", "i64"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Into(&[1, 2])).contents(Contents::WritesValues)),
    rt("ts_dict_set_sym_unknown", "void", &["ptr", "ptr", "ptr"], Flag::UNKNOWN).own(Own::DEFAULT.keeps(Keeps::Into(&[1, 2])).contents(Contents::WritesValues)),
    rt("ts_dict_has_sym", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::READS),
    rt("ts_dict_del_sym", "i32", &["ptr", "ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::WritesValues)),
    rt("ts_dict_own_symbols", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::AddsValues)),
];
