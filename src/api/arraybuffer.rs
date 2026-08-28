//! `ArrayBuffer` and `DataView`, neither of which exists.
//!
//! A view over a buffer is the first aliasing this runtime would have, and the
//! TBAA tags in `emit.rs` currently claim an array payload is unaliased. That
//! is a decision to take before writing either, not during.

use super::*;

members! {
    "ArrayBuffer" {
        fn isView(Str) -> Bool = Lower::Todo;
    }

    "ArrayBuffer.prototype" {
        opt0 slice(Num, Num) -> Str = Lower::Todo;
    }

    "DataView.prototype" {
        fn getUint8(Num) -> Num = Lower::Todo;
        fn setUint8(Num, Num) -> Void = Lower::Todo;
        fn getUint32(Num) -> Num = Lower::Todo;
        fn setUint32(Num, Num) -> Void = Lower::Todo;
        fn getFloat64(Num) -> Num = Lower::Todo;
        fn setFloat64(Num, Num) -> Void = Lower::Todo;
    }
}
