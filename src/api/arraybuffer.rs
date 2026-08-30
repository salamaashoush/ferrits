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
        // array and every `DataView` and nothing else.
        fn isView(Bytes) -> Bool = Lower::Todo;
    }

    "ArrayBuffer.prototype" {
        prop byteLength() -> Num = Lower::Todo;
        // Zero unless the buffer was made resizable, which is what tells the
        // two apart: `resizable` is `maxByteLength !== undefined` and node
        // answers 0 rather than `undefined` for a fixed-length buffer.
        prop maxByteLength() -> Num = Lower::Todo;
        prop resizable() -> Bool = Lower::Todo;
        prop detached() -> Bool = Lower::Todo;

        // A copy, so it has no aliasing question of its own and is the cheap
        // half of the pair `subarray` is the other end of.
        opt0 slice(Num, Num) -> Self = Lower::Todo;

        // The two that move bytes under a live view. Each has to walk the
        // buffer's view list and rewrite what every one of them cached.
        fn resize(Num) -> Void = Lower::Todo;
        opt0 transfer(Num) -> Self = Lower::Todo;
        opt0 transferToFixedLength(Num) -> Self = Lower::Todo;
    }
}
