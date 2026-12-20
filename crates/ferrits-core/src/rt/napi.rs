//! Node-API, which is an addon linked into the program rather than opened.
//!
//! Only the helpers a wrapper is written out of are here. The other side of
//! `runtime/napi.c` is the 60-odd `napi_*` symbols a published addon resolves
//! against this program, and none of those is called by anything the compiler
//! emits: they are the addon's calls inward, so they are not in this table and
//! `abi-check` has nothing to hold them against. What holds them instead is
//! the addon itself, which fails to link without one it imports and prints the
//! name of one it cannot `dlsym`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The scope a wrapper takes around one call. Opening it is reading a
    // counter and closing it is the walk back to that mark, which is what a
    // handle costs here where an engine pays a write barrier and a root.
    rt("ts_napi_scope_open", "i64", &[], Flag::NOUNWIND),
    rt("ts_napi_scope_close", "void", &["i64"], Flag::NOUNWIND),
    // Registration, once, before the program's first statement, and the one
    // resolve per export that follows it.
    rt("ts_napi_register", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_napi_export", "ptr", &["ptr", "ptr", "i64"], Flag::NONE),
    // The conversions, each named by what this compiler holds rather than by
    // what Node-API calls it: the signature in the `.d.ts` decides which of
    // these a crossing gets, and it decides it while compiling.
    rt("ts_napi_from_number", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_napi_from_bool", "ptr", &["i32"], Flag::NOUNWIND),
    rt("ts_napi_from_string", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_undefined", "ptr", &[], Flag::NOUNWIND),
    rt("ts_napi_null", "ptr", &[], Flag::NOUNWIND),
    // A value under none of a union's members, refused by what `typeof` calls
    // it. It never returns, which is what lets the block it ends be
    // `unreachable` rather than a predecessor of the join.
    rt("ts_napi_no_member", "void", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_to_number", "double", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_to_bool", "i32", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_to_string", "ptr", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_typeof", "i32", &["ptr"], Flag::NOUNWIND),
    // The call, the construction and the property read. Each can throw: the
    // addon's pending exception becomes this compiler's own here, which is
    // why the wrappers are seeded into `mir::unwinding_bodies`.
    rt("ts_napi_call", "ptr", &["ptr", "i64", "ptr", "i64"], Flag::NONE),
    rt("ts_napi_call_on", "ptr", &["ptr", "ptr", "i64", "ptr", "i64"], Flag::NONE),
    rt("ts_napi_construct", "ptr", &["ptr", "i64", "ptr", "i64"], Flag::NONE),
    rt("ts_napi_get", "ptr", &["ptr", "ptr", "i64"], Flag::NONE),
    rt("ts_napi_get_of", "ptr", &["ptr", "ptr", "i64"], Flag::NONE),
    // The other direction for an object: one the compiler fills a field at a
    // time, from the layout it is converting.
    rt("ts_napi_object", "ptr", &[], Flag::NOUNWIND),
    rt("ts_napi_set", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // The same for an array, whose slots are named by index. What the compiler
    // emits around these is a loop, so an element of any type the boundary
    // carries goes through the conversion that type already has.
    rt("ts_napi_array", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_napi_set_index", "void", &["ptr", "i64", "ptr"], Flag::NOUNWIND),
    rt("ts_napi_array_len", "double", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_index", "ptr", &["ptr", "i64", "i64"], Flag::NONE),
    // Bytes, which cross without a copy: a `Buffer`, a typed array and an
    // `ArrayBuffer` are one `TsArray` on both sides of this boundary, so what
    // an addon reads is the program's own payload and what it writes it wrote
    // into an allocation this runtime made.
    // An addon's object as a value a program holds, which is the counted
    // object under the handle: a handle dies with its scope and a local does
    // not.
    rt("ts_napi_take", "ptr", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_handle", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_obj_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_obj_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_from_bytes", "ptr", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_napi_to_bytes", "ptr", &["ptr", "i32", "i64"], Flag::NONE),
    // A `Date` and a `bigint`, each of which has a type here already: a date
    // crosses as the milliseconds it holds and a bigint by its count.
    rt("ts_napi_from_date", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_to_date", "ptr", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_from_bigint", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_to_bigint", "ptr", &["ptr", "i64"], Flag::NONE),
    // A record, which is a `Map<string, T>` here and an object with those keys
    // there. Both ends are a walk the compiler emits, exactly as an array's
    // is, so these are the slots rather than the conversion.
    rt("ts_napi_set_of", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_napi_props", "double", &["ptr", "i64"], Flag::NONE),
    rt("ts_napi_prop_key", "ptr", &["ptr", "i64", "i64"], Flag::NONE),
    rt("ts_napi_prop_at", "ptr", &["ptr", "i64", "i64"], Flag::NONE),
    rt("ts_napi_dict_len", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_dict_key", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_napi_dict_val", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    // A function of the program's, as one the addon can call. The thunk is
    // written by the emitter and the closure travels in Node-API's own `data`
    // pointer, so there is one of these rather than a pool.
    rt("ts_napi_from_fn", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_napi_cb_data", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_napi_cb_arg", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    // The asynchronous half, which is `runtime/napi_async.c` and marked LOOP
    // because that file owns the loop: a promise an addon settles is settled
    // in a turn like any other. The conversion is a function the emitter
    // wrote, passed here, because what the promise carries is decided by the
    // declaration and cannot be decided by this side.
    rt("ts_napi_promise", "ptr", &["ptr", "ptr", "ptr", "i64"], Flag::LOOP),
    // An `AbortSignal` the addon can watch, which is `tsi_signal_watch` and so
    // is the loop's business and this unit's.
    rt("ts_napi_from_signal", "ptr", &["ptr"], Flag::LOOP),
];
