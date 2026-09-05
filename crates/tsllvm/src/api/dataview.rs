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
        prop buffer() -> ArrayBuffer = Lower::Rt("ts_bytes_buffer", &[Recv]);
        prop byteLength() -> Num = Lower::Rt("ts_bytes_byte_length", &[Recv]);
        prop byteOffset() -> Num = Lower::Rt("ts_bytes_byte_offset", &[Recv]);

        // One byte has no byte order, which is why these four take no flag and
        // every pair below does. The width is a constant the table supplies
        // and the source never wrote, as `TsPrim` numbers it.
        fn getInt8(Num) -> Num = Lower::Rt("ts_view_get_int", &[Recv, At(0), Const(I(0)), Const(I(1))]);
        fn getUint8(Num) -> Num = Lower::Rt("ts_view_get_int", &[Recv, At(0), Const(I(1)), Const(I(1))]);
        fn setInt8(Num, Num) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(0)), Const(I(1))]);
        fn setUint8(Num, Num) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(1)), Const(I(1))]);

        // Big-endian by default, which is the one default in this whole
        // surface that is not the machine's own order.
        opt1 getInt16(Num, Bool) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, At(0), Const(I(3)), AtOr(1, B(false))]);
        opt1 getUint16(Num, Bool) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, At(0), Const(I(4)), AtOr(1, B(false))]);
        opt1 getInt32(Num, Bool) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, At(0), Const(I(5)), AtOr(1, B(false))]);
        opt1 getUint32(Num, Bool) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, At(0), Const(I(6)), AtOr(1, B(false))]);
        opt1 getFloat32(Num, Bool) -> Num =
            Lower::Rt("ts_view_get", &[Recv, At(0), Const(I(7)), AtOr(1, B(false))]);
        opt1 getFloat64(Num, Bool) -> Num =
            Lower::Rt("ts_view_get", &[Recv, At(0), Const(I(8)), AtOr(1, B(false))]);

        opt2 setInt16(Num, Num, Bool) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(3)), AtOr(2, B(false))]);
        opt2 setUint16(Num, Num, Bool) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(4)), AtOr(2, B(false))]);
        opt2 setInt32(Num, Num, Bool) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(5)), AtOr(2, B(false))]);
        opt2 setUint32(Num, Num, Bool) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(6)), AtOr(2, B(false))]);
        opt2 setFloat32(Num, Num, Bool) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(7)), AtOr(2, B(false))]);
        opt2 setFloat64(Num, Num, Bool) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(8)), AtOr(2, B(false))]);

        // The four whose value is a `bigint` rather than a `number`. Eight
        // bytes do not fit a double exactly, so these are not the pair above
        // at a wider width: the value is a counted object at both ends.
        opt1 getBigInt64(Num, Bool) -> BigInt =
            Lower::Rt("ts_view_get_big", &[Recv, At(0), Const(I(9)), AtOr(1, B(false))]);
        opt1 getBigUint64(Num, Bool) -> BigInt =
            Lower::Rt("ts_view_get_big", &[Recv, At(0), Const(I(10)), AtOr(1, B(false))]);
        opt2 setBigInt64(Num, BigInt, Bool) -> Void =
            Lower::Rt("ts_view_set_big", &[Recv, At(0), At(1), Const(I(9)), AtOr(2, B(false))]);
        opt2 setBigUint64(Num, BigInt, Bool) -> Void =
            Lower::Rt("ts_view_set_big", &[Recv, At(0), At(1), Const(I(10)), AtOr(2, B(false))]);
    
        // Binary16 read through a view, which is the same helper every other
        // width goes through and the same tag `Float16Array` carries.
        opt1 getFloat16(Num, Bool) -> Num =
            Lower::Rt("ts_view_get", &[Recv, At(0), Const(I(12)), AtOr(1, B(false))]);
        opt2 setFloat16(Num, Num, Bool) -> Void =
            Lower::Rt("ts_view_set", &[Recv, At(0), At(1), Const(I(12)), AtOr(2, B(false))]);
}
}
