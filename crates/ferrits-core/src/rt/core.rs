//! Allocation, reference counting, and the exception path every other file
//! unwinds through.

use super::{Flag, Rt, f, f3, rt, Contents, Keeps, Own};

pub(super) static MEMBERS: &[Rt] = &[
    // Reference counting. Neither can throw, and neither takes ownership of
    // anything beyond the count it adjusts.
    // A store through an index that is not a whole number, which JavaScript
    // answers with a string-keyed property and this compiler does not have.
    rt("ts_frac_index", "void", &["double"], f3(Flag::NOUNWIND, Flag::NORETURN, Flag::COLD)),
    rt("ts_enum_missing", "void", &["double"], f3(Flag::NOUNWIND, Flag::NORETURN, Flag::COLD)),
    // The exception a handler reached by a jump rather than by the unwinder is
    // holding, with the two the emitter knows passed in rather than read back
    // out of the thread-local pair it just stored them in.
    rt("ts_exc_unknown_of", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_str_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_dup", "void", &["ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::AddsElements)),
    rt("ts_array_drop", "void", &["ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_array_frame_release", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_own_rest", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::ADDS_ELEMENTS),
    rt("ts_array_lend", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::ADDS_ELEMENTS),
    rt("ts_iter_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_dup", "void", &["ptr"], Flag::NOUNWIND).own(Own::DEFAULT.keeps(Keeps::Nothing).contents(Contents::AddsValues)),
    rt("ts_map_drop", "void", &["ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_obj_dup", "void", &["ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_closure_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_box_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_obj_release", "i32", &["ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_obj_mark_traced", "void", &["ptr", "ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_obj_promote_if_cyclic", "void", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::COLD)).own(Own::READS),
    rt("ts_free", "void", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_alloc", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_region_new", "ptr", &[], Flag::NOUNWIND).own(Own::READS),
    rt("ts_region_alloc", "ptr", &["ptr", "i64"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_region_adopt", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_region_reset", "void", &["ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_region_free", "void", &["ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_region_dup", "void", &["ptr"], Flag::NOUNWIND).own(Own::READS),
    rt("ts_alloc_raw", "ptr", &["i64", "i32"], Flag::NOUNWIND),
    rt("ts_oob", "void", &["i64", "i64"], f3(Flag::NORETURN, Flag::COLD, Flag::NOUNWIND)),
    // What an assertion that turned out to be false does. It only throws, so
    // it answers nothing and takes nothing: the value stays in the hands that
    // held it and the counting is the counting it already had.
    //
    // Neither `NOUNWIND` nor `NORETURN`, and the second is the surprising one:
    // `unwinds()` reads `NORETURN` as a helper that ends the process, the way
    // `ts_oob` does, and a body calling one keeps `nounwind` and loses the
    // landing pad. This one leaves by throwing, so a `try` around a `!` has to
    // be able to take it. The `Unreachable` after the call is what says control
    // does not come back.
    rt("ts_null_assert", "void", &["i32"], Flag::COLD),
    // `x!.p` where `x` is not there, naming the property the read was after.
    rt("ts_null_read", "void", &["i32", "ptr"], Flag::COLD),
    rt("ts_null_write", "void", &["i32", "ptr"], Flag::COLD),
    rt("ts_null_in", "void", &["i32", "ptr"], Flag::COLD),
    rt("ts_getter_only", "void", &["ptr"], Flag::COLD),
    // A property of a value `tsc` types `any`, read by name off the cell.
    rt("ts_unknown_member", "ptr", &["ptr", "ptr"], Flag::UNKNOWN),
    // Relational comparison on `unknown`/`any` values (-1, 0, 1, or 2 if unordered).
    rt("ts_unknown_cmp", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    // `f!()` where `f` is not there, which node throws off the call.
    rt("ts_not_a_function", "void", &["ptr"], Flag::COLD),
    rt("ts_type_error", "void", &["ptr"], Flag::COLD),
    rt("ts_range_error", "void", &["ptr"], Flag::COLD),
    rt("ts_current_exc", "ptr", &[], Flag::NOUNWIND),
    // The same value as an `unknown`, which is what an unannotated `catch`
    // binds and what lets a program see that a string was thrown. It builds
    // the tag, so a program that reaches it builds an `unknown`.
    rt("ts_current_exc_unknown", "ptr", &[], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    // A `using` disposal that threw with an exception already in flight. Both
    // sides are borrowed and what comes back is the one the scope leaves with.
    // What a handler with no binding does instead of taking the value: see
    // `ts_discard_exc` in `except.c`.
    rt("ts_discard_exc", "void", &[], Flag::NOUNWIND),
    // `String(e)`, which for an error is its name and its message. It reads
    // the message through the offset `ts_set_error_layout` installed, so it
    // works for a subclass without knowing the layout.
    rt("ts_error_to_str", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_error_dom_code", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_error_format", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // It raises, so it is the one helper that must not be `nounwind`: LLVM
    // deletes the unwind edge of an `invoke` whose callee cannot unwind, and
    // deleting this one takes every cleanup pad in the program with it.
    rt("ts_throw", "void", &["ptr", "ptr"], f(Flag::NORETURN, Flag::COLD)),
    rt("ts_exc_release", "void", &["ptr"], Flag::NOUNWIND),
    // The two a WebAssembly build's pads call and no other does. A pad there
    // catches outright rather than continuing an unwind, so a frame that
    // only cleaned up raises the same object again, and the entry's own pad
    // is where an uncaught throw is reported from, `ts_throw` having no way
    // to learn there was no handler.
    rt("ts_exc_rethrow", "void", &["ptr"], f(Flag::NORETURN, Flag::COLD)),
    rt("ts_exc_uncaught", "void", &["ptr"], f3(Flag::NORETURN, Flag::NOUNWIND, Flag::COLD)),
    rt("ts_task_reject_current", "void", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_err_begin", "void", &[], Flag::NOUNWIND),
    rt("ts_err_end", "void", &[], Flag::NOUNWIND),
    rt("ts_init_argv", "void", &["i32", "ptr"], Flag::NOUNWIND),
    // How the program lays out an `Error`: the message's byte offset, the
    // object's size, its vtable if it is polymorphic, and its counting
    // operations. Extending `Error` puts a vtable pointer in front of the
    // message, so neither the offset nor the size is a constant the runtime
    // can know. A size of zero means the program has no `Error` of the
    // expected shape.
    rt("ts_set_named_error_layouts", "void", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_set_error_layout", "void", &["i64", "i64", "i64", "ptr", "ptr", "i64"], Flag::NOUNWIND),
    // The same for `unknown`, whose encoding is a tagged pointer rather than a
    // layout: the `true` and `false` singletons, the six tags `ty::sum_slots`
    // handed out, and the counting operations the emitter wrote for one.
    // Nothing here is a constant the runtime could know, and only a program
    // that reaches a helper building an `unknown` calls it.
    rt("ts_set_unknown_layout", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_closure_new", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_closure_identity", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::UNTOUCHED),
    // A family of functions over one environment: the release every member
    // carries, and one member as a value, which is the closure its slot
    // already holds or a new one. The arguments after the slot are what a
    // new one is made of: its code, its prototype and its header's kind.
    rt("ts_family_env_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_closure_member", "ptr", &["ptr", "i32", "ptr", "i64", "i32"], Flag::NOUNWIND),
    // A class as a value: which class it is, by the entry it carries, and
    // the constructor it extends, borrowed from its environment.
    rt("ts_class_is", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_class_base", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_class_find_home", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_function_property_set", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_fn_define_prop", "void", &["ptr", "ptr", "ptr", "ptr", "i32"], Flag::UNKNOWN),
    rt("ts_require_property_receiver", "void", &["ptr"], Flag::NONE),
    rt("ts_function_property_get", "ptr", &["ptr", "ptr", "i64"], Flag::UNKNOWN),
    rt("ts_function_props_record", "ptr", &["ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_function_property_has", "i32", &["ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_function_property_query", "i32", &["ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_fn_has_properties", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_function_property_keys", "ptr", &["ptr"], Flag::NONE),
    rt("ts_function_property_values", "ptr", &["ptr"], Flag::UNKNOWN),
    rt("ts_function_property_prototype_child", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_function_property_map_child", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_function_property_release_white", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_function_set_statics", "void", &["ptr", "ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_function_property_set_prototype", "void", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::UNKNOWN),
    rt("ts_check_initialized", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_keys_of_nothing", "ptr", &[], Flag::COLD),
    rt("ts_object_prototype", "ptr", &[], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_builtin_prototype", "ptr", &["i64"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_proto_of_unknown", "ptr", &["ptr"], Flag::UNKNOWN),
    // A witness: the value that crossed into a structural type, and letting go
    // of one. Slot zero holds the element operations for that value.
    rt("ts_iface_identity", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::SLOT0),
    rt("ts_unknown_identity", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_iface_value", "ptr", &["ptr"], Flag::NONE).own(Own::SLOT0),
    rt("ts_iface_is_wrapped", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)).own(Own::READS),
    rt("ts_iface_unwrap", "i32", &["ptr", "ptr"], Flag::NOUNWIND).own(Own::DEFAULT),
    rt("ts_iface_drop", "void", &["ptr"], Flag::NOUNWIND),
    // A tagged value compared with one of its members, for the two members
    // whose equality is not their pointer's: a string compares by content and
    // a number lives in a cell whose address is fresh at every widening. The
    // tag is an argument because each sum numbers its members differently.
    rt("ts_sum_eq_str", "i32", &["ptr", "ptr", "i32"], Flag::NOUNWIND).own(Own::UNTOUCHED),
    rt("ts_sum_eq_num", "i32", &["ptr", "double", "i32"], Flag::NOUNWIND),
    rt("ts_num_of_word", "double", &["ptr"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_method_absent", "void", &["ptr"], Flag::COLD),
    rt("ts_sum_eq", "i32", &["ptr", "ptr", "i64", "i64", "i32"], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_set_bigint_desc", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_set_errno_fields", "void", &["ptr", "ptr", "i64"], Flag::NOUNWIND),
    rt("ts_set_error_cause", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_set_error_absent", "void", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_set_error_stack", "void", &["i64"], Flag::NOUNWIND),
    // The array or the record a tagged `unknown` holds. The tag says which of
    // the two shapes it is and nothing about what is inside, so the container
    // is asked; one that reached the `unknown` from a typed value throws,
    // there being no reading of its slots as tagged words.
    rt("ts_unknown_array", "ptr", &["ptr"], Flag::NONE).own(Own::UNTOUCHED),
    rt("ts_unknown_record", "ptr", &["ptr"], Flag::NONE),
    // A described box reaching a walk with no arm for what it holds. The
    // switch over the box's id is what removes this; until then a program
    // stops by name rather than reading the value as a shape it is not.
    rt("ts_unknown_opaque", "void", &[], Flag::COLD),
    rt("ts_constructor_unbuilt", "void", &[], Flag::COLD),
    // An `x as T` on a tagged value whose tag says it is not a `T`.
    rt("ts_unknown_cast", "void", &[], Flag::COLD),
    rt("ts_tuple_lengthened", "void", &["i32", "i32"], Flag::COLD),
    // A layout read by a string held at run time, under a name it has no
    // field for: `undefined`, or a stop where the name is one every object
    // inherits.
    rt("ts_layout_key_absent", "void", &["ptr"], Flag::NONE),
    // A method read `this` through a view its object has no table for, or
    // was called off its object: `ts.view.*` in the emitter is the switch
    // that reaches it.
    rt("ts_view_missing", "void", &["ptr"], Flag::COLD),
    // A `Function` call that left off a parameter whose type has no
    // `undefined` in it.
    rt("ts_fn_missing_arg", "void", &[], Flag::COLD),
    // Runtime iterability check (`Symbol.iterator in v`), Proxy constructor,
    // and dynamic own-property side-table on `Error` instances.
    rt("ts_val_has_iterator", "i32", &["ptr"], f3(Flag::NOUNWIND, Flag::UNKNOWN, Flag::READONLY)),
    rt("ts_is_js_object", "i32", &["ptr"], f3(Flag::NOUNWIND, Flag::UNKNOWN, Flag::READONLY)),
    rt("ts_method_this_set", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_method_this_take", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_prop_get_this", "ptr", &[], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_method_this_clear", "void", &[], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_proxy_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_error_set_prop", "void", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_error_get_prop", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
];
