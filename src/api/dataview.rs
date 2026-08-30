//! `DataView`: a view that carries no width, so every access names one.
//!
//! Nothing here is built yet.
//!
//! It is not a typed array and is deliberately not spelled as one. `dv[0]` is
//! `undefined` in JavaScript rather than the first byte, and it has no
//! `length` and no iterator, so a type that admitted the subscript would have
//! to answer it with something node does not answer.
//!
//! Two things separate a read here from a read through a typed array. The
//! offset is in bytes and is not required to be aligned, so the load goes
//! through `memcpy` the way `ts_load_ptr` in `runtime/rt.h` already does, and
//! for the same reason: a typed load through a `char *` is a strict-aliasing
//! violation that `-O3` is entitled to reorder. And the byte order is the
//! caller's to name, defaulting to big-endian, which is the one place in this
//! whole surface where the default is not the machine's.
//!
//! `Uint8ClampedArray` has no member here. The clamping is a property of the
//! store a typed array performs, and a `DataView` performs none of them.

use super::*;

members! {
    "DataView.prototype" {
        prop buffer() -> ArrayBuffer = Lower::Todo;
        prop byteLength() -> Num = Lower::Todo;
        prop byteOffset() -> Num = Lower::Todo;

        // One byte has no byte order, which is why these two take no flag and
        // every pair below does.
        fn getInt8(Num) -> Num = Lower::Todo;
        fn getUint8(Num) -> Num = Lower::Todo;
        fn setInt8(Num, Num) -> Void = Lower::Todo;
        fn setUint8(Num, Num) -> Void = Lower::Todo;

        opt1 getInt16(Num, Bool) -> Num = Lower::Todo;
        opt1 getUint16(Num, Bool) -> Num = Lower::Todo;
        opt1 getInt32(Num, Bool) -> Num = Lower::Todo;
        opt1 getUint32(Num, Bool) -> Num = Lower::Todo;
        opt1 getFloat32(Num, Bool) -> Num = Lower::Todo;
        opt1 getFloat64(Num, Bool) -> Num = Lower::Todo;

        opt2 setInt16(Num, Num, Bool) -> Void = Lower::Todo;
        opt2 setUint16(Num, Num, Bool) -> Void = Lower::Todo;
        opt2 setInt32(Num, Num, Bool) -> Void = Lower::Todo;
        opt2 setUint32(Num, Num, Bool) -> Void = Lower::Todo;
        opt2 setFloat32(Num, Num, Bool) -> Void = Lower::Todo;
        opt2 setFloat64(Num, Num, Bool) -> Void = Lower::Todo;

        // The four that answer and take a `bigint` rather than a `number`,
        // which is the whole of why `Ty::BigInt` exists before anything can
        // produce one.
        opt1 getBigInt64(Num, Bool) -> BigInt = Lower::Todo;
        opt1 getBigUint64(Num, Bool) -> BigInt = Lower::Todo;
        opt2 setBigInt64(Num, BigInt, Bool) -> Void = Lower::Todo;
        opt2 setBigUint64(Num, BigInt, Bool) -> Void = Lower::Todo;
    }
}
