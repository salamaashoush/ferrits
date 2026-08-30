//! `ArrayBuffer`: the bytes a view is a view of.
//!
//! Nothing here is built yet. The whole surface is declared so that a program
//! reaching one is told which member is missing rather than finding the type
//! absent, which is the working loop `CLAUDE.md` describes.
//!
//! It is resizable and transferable, which is the decision that shapes the
//! runtime rather than a corner of the surface. A view cannot cache a pointer
//! into something that moves unless it is told when it moves, so the buffer
//! holds a list of its live views and rewrites their `data` and `len` itself.
//! Everything then costs what `resize` costs, which is rare, and `a[i]` stays
//! one load and a GEP.
//!
//! `transfer` detaches, and a detached view reads as length zero. That falls
//! out of the bounds test that already exists, so indexed access needs no case
//! for it; a method does, because `fill` on a detached array is a `TypeError`
//! in node rather than a no-op.

use super::*;

members! {
    "ArrayBuffer" {
        // Whether the value is a view over a buffer, which is every typed
        // array and every `DataView` and nothing else. The type checker has
        // already refused anything that is not one, so this is the answer the
        // parameter's type gives.
        fn isView(Bytes) -> Bool = Lower::Rt("ts_buffer_is_view", &[At(0)]);
    }

    "ArrayBuffer.prototype" {
        prop byteLength() -> Num = Lower::Rt("ts_buffer_byte_length", &[Recv]);
        // Its own length unless the buffer was made resizable, which is what
        // tells the two apart: node answers a number for both and `resizable`
        // is the question that separates them.
        prop maxByteLength() -> Num = Lower::Rt("ts_buffer_max_byte_length", &[Recv]);
        prop resizable() -> Bool = Lower::Rt("ts_buffer_resizable", &[Recv]);
        prop detached() -> Bool = Lower::Rt("ts_buffer_detached", &[Recv]);

        // A copy, so it has no aliasing question of its own and is the cheap
        // half of the pair `subarray` is the other end of. The default end is
        // an infinity rather than the length, which the runtime clamps: a
        // buffer is not an array and reading its length through `RValue::Len`
        // would be a pun on two layouts that happen to agree.
        opt0 slice(Num, Num) -> Self =
            Lower::Rt("ts_buffer_slice", &[Recv, AtOr(0, I(0)), AtOr(1, F(f64::INFINITY))]);

        // The two that move bytes under a live view. Each walks the buffer's
        // view list and rewrites what every one of them cached, which is what
        // keeps an element read one load and a GEP rather than a chase through
        // the buffer on every access.
        fn resize(Num) -> Void = Lower::Rt("ts_buffer_resize", &[Recv, At(0)]);
        opt0 transfer(Num) -> Self =
            Lower::Rt("ts_buffer_transfer", &[Recv, AtOr(0, I(0)), Const(I(0)), Have(0)]);
        opt0 transferToFixedLength(Num) -> Self =
            Lower::Rt("ts_buffer_transfer", &[Recv, AtOr(0, I(0)), Const(I(1)), Have(0)]);
    }
}
