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
    rt("ts_ffi_suffix", "ptr", &[], Flag::NOUNWIND),
    rt("ts_ffi_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ffi_drop", "void", &["ptr"], Flag::NOUNWIND),
];
