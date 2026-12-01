//! `node:ffi`, which is three calls and no marshalling.
//!
//! Nothing here runs at a call. A signature this compiler read is emitted as
//! an LLVM `call` through the address `ts_ffi_sym` answered, with the argument
//! types the signature named, so what a call costs is the instruction and not
//! a helper. `src/api/ffi.rs` is the surface these are behind.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_ffi_open", "ptr", &["ptr"], Flag::NONE),
    rt("ts_ffi_close", "void", &["ptr"], Flag::NOUNWIND),
    // Resolved at the `dlopen` rather than at the call, so a name the library
    // does not have stops the program where the program named it.
    rt("ts_ffi_sym", "ptr", &["ptr", "ptr"], Flag::NONE),
    // The same address as a number, which is what `getSymbol` and `dlsym`
    // answer: a `pointer` crosses as a `bigint` and this is what goes in one.
    rt("ts_ffi_addr", "i64", &["ptr", "ptr"], Flag::NONE),

    // Reading and writing through an address, which is what a `pointer`
    // crossing as a `bigint` points at. Nothing here checks anything and node
    // checks nothing either: the address came from C and only the program
    // knows what is behind it.
    rt("ts_ffi_get_i8", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_u8", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_i16", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_u16", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_i32", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_u32", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_i64", "i64", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_u64", "i64", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_f32", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_get_f64", "double", &["i64", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_i8", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_u8", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_i16", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_u16", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_i32", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_u32", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_i64", "void", &["i64", "double", "i64"], Flag::NOUNWIND),
    rt("ts_ffi_set_u64", "void", &["i64", "double", "i64"], Flag::NOUNWIND),
    rt("ts_ffi_set_f32", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    rt("ts_ffi_set_f64", "void", &["i64", "double", "double"], Flag::NOUNWIND),
    // C's memory as this runtime's and back, both by copy. A view over C's
    // would be a payload the allocator never issued, and every count and every
    // `--stats` figure is written against memory this runtime owns.
    rt("ts_ffi_to_bytes", "ptr", &["i64", "double"], Flag::NONE),
    rt("ts_ffi_to_string", "ptr", &["i64"], Flag::NONE),
    rt("ts_ffi_export_bytes", "void", &["ptr", "i64", "double"], Flag::NONE),
    rt("ts_ffi_export_string", "void", &["ptr", "i64", "double"], Flag::NONE),
    // A TypeScript closure C can call, which is a thunk the emitter wrote
    // and a slot it reads. There is no `void *` on this side of the boundary
    // for the environment, so the thunk's own identity is what carries it.
    // An address as a value: a `bigint`, or `null` where it is zero. Node's
    // own declaration says `bigint | null` for a `pointer` answer and it is
    // right to, `malloc` being able to fail.
    rt("ts_ffi_ptr_value", "ptr", &["i64"], Flag::NONE),
    rt("ts_ffi_register", "i64", &["ptr", "ptr"], Flag::NONE),
    rt("ts_ffi_unregister", "void", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_ffi_suffix", "ptr", &[], Flag::NOUNWIND),
    rt("ts_ffi_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ffi_drop", "void", &["ptr"], Flag::NOUNWIND),
];
