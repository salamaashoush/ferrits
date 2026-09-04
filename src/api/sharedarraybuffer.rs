//! `SharedArrayBuffer`: bytes more than one thread reads and writes at once.
//!
//! The same `TsBuffer` as an `ArrayBuffer` with one flag set, because that is
//! what it is: a run of malloc'd bytes and a counted header. What the flag
//! decides is in `runtime/arraybuffer.h`, and it is three things rather than a
//! variation on the ordinary buffer. The count is atomic, both threads holding
//! a reference. The views are not registered, because the bytes can never
//! move. And every member that moves bytes refuses.
//!
//! A type of its own rather than a flag on `ArrayBuffer` for the reason node
//! has two: the surfaces differ, `Worker.postMessage` takes this one and not
//! the other, and a program meaning to share memory should have to say so.
//!
//! **Fixed length.** `growable` is the one way a shared buffer's bytes may
//! move, and a growing buffer with views on two threads is a list one thread
//! walks while another appends. `grow` and `maxByteLength`'s growable half are
//! declared and not built, so a program asking for one is told which.

use super::*;

members! {
    "SharedArrayBuffer.prototype" {
        prop byteLength() -> Num = Lower::Rt("ts_buffer_byte_length", &[Recv]);
        // Its own length, which is what node answers for a buffer that is not
        // growable, and the same rule `ArrayBuffer.maxByteLength` follows.
        prop maxByteLength() -> Num = Lower::Rt("ts_buffer_max_byte_length", &[Recv]);
        // False, and true is the case that is not built. A constant rather
        // than a read, because nothing here can make one.
        prop growable() -> Bool = Lower::Const(B(false));

        // A copy, and a shared one: node's `slice` answers a
        // `SharedArrayBuffer`, so the new bytes are shared even though nothing
        // else holds them yet.
        opt0 slice(Num, Num) -> Self =
            Lower::Rt("ts_buffer_slice_shared", &[Recv, AtOr(0, I(0)), AtOr(1, F(f64::INFINITY))]);

        // The one member left, and the whole of what fixed length costs.
        fn grow(Num) -> Void = Lower::Todo;
    }
}
