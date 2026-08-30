//! `node:buffer`. A `Buffer` is a `Uint8Array` at run time and a surface of
//! its own to the type checker.
//!
//! Nothing here is built yet.
//!
//! It is a variant rather than `TypedArray(Prim::U8)` because the two surfaces
//! differ in both directions. `readUInt32BE` is a `Buffer`'s and not a typed
//! array's, `toString()` answers the decoded text here and `"[object
//! Uint8Array]"` there, and `console.log` prints `<Buffer 01 02>` for one and
//! `Uint8Array(2) [ 1, 2 ]` for the other. Answering either where node answers
//! the other is a divergence, so the distinction has to survive to run time
//! and the `kind` word is what carries it.
//!
//! The `read`/`write` pairs are a `DataView`'s accessors under node's older
//! names, so they lower to the same helpers rather than a second set: the
//! offset is unaligned either way and the byte order is in the name here
//! instead of in a flag.

use super::*;

members! {
    "buffer" {
        // `node:buffer` exports the constructor and the two limits, which is
        // the whole of the module beyond `Blob` and `atob`.
        prop kMaxLength() -> Num = Lower::Todo;
        prop kStringMaxLength() -> Num = Lower::Todo;
        fn isUtf8(Bytes) -> Bool = Lower::Todo;
        fn isAscii(Bytes) -> Bool = Lower::Todo;
    }

    "Buffer" {
        // Zeroed, which is what separates it from `allocUnsafe` and is why
        // node has both.
        opt1 alloc(Num, Num) -> Buffer = Lower::Todo;
        fn allocUnsafe(Num) -> Buffer = Lower::Todo;
        // `from` is four overloads in node: a string with an encoding, an
        // array of octets, another buffer, and an `ArrayBuffer` with an
        // offset. Only the string form is spelled here; the rest are their own
        // lines when they are built, because a signature that admitted all
        // four would say nothing true about any of them.
        opt1 from(Str, BufEnc) -> Buffer = Lower::Todo;
        opt1 concat([Buffer], Num) -> Buffer = Lower::Todo;
        fn isBuffer(Bytes) -> Bool = Lower::Todo;
        fn isEncoding(Str) -> Bool = Lower::Todo;
        // The encoded length of a string, which is not its `length` for
        // anything outside ASCII and is what a caller sizes a buffer with.
        opt1 byteLength(Str, BufEnc) -> Num = Lower::Todo;
        fn compare(Buffer, Buffer) -> Num = Lower::Todo;
    }

    "Buffer.prototype" {
        opt0 toString(BufEnc, Num, Num) -> Str = Lower::Todo;
        opt1 write(Str, Num, Num, BufEnc) -> Num = Lower::Todo;
        fn equals(Buffer) -> Bool = Lower::Todo;
        fn compare(Buffer) -> Num = Lower::Todo;
        opt1 copy(Buffer, Num, Num, Num) -> Num = Lower::Todo;
        opt0 subarray(Num, Num) -> Self = Lower::Todo;
        opt0 toJSON() -> Str = Lower::Todo;

        // The accessors. Unaligned and with the byte order in the name, which
        // is the whole difference from a `DataView`'s.
        opt1 readUInt8(Num) -> Num = Lower::Todo;
        opt1 readInt8(Num) -> Num = Lower::Todo;
        opt1 readUInt16BE(Num) -> Num = Lower::Todo;
        opt1 readUInt16LE(Num) -> Num = Lower::Todo;
        opt1 readInt16BE(Num) -> Num = Lower::Todo;
        opt1 readInt16LE(Num) -> Num = Lower::Todo;
        opt1 readUInt32BE(Num) -> Num = Lower::Todo;
        opt1 readUInt32LE(Num) -> Num = Lower::Todo;
        opt1 readInt32BE(Num) -> Num = Lower::Todo;
        opt1 readInt32LE(Num) -> Num = Lower::Todo;
        opt1 readFloatBE(Num) -> Num = Lower::Todo;
        opt1 readFloatLE(Num) -> Num = Lower::Todo;
        opt1 readDoubleBE(Num) -> Num = Lower::Todo;
        opt1 readDoubleLE(Num) -> Num = Lower::Todo;
        opt1 readBigInt64BE(Num) -> BigInt = Lower::Todo;
        opt1 readBigInt64LE(Num) -> BigInt = Lower::Todo;
        opt1 readBigUInt64BE(Num) -> BigInt = Lower::Todo;
        opt1 readBigUInt64LE(Num) -> BigInt = Lower::Todo;

        opt1 writeUInt8(Num, Num) -> Num = Lower::Todo;
        opt1 writeInt8(Num, Num) -> Num = Lower::Todo;
        opt1 writeUInt16BE(Num, Num) -> Num = Lower::Todo;
        opt1 writeUInt16LE(Num, Num) -> Num = Lower::Todo;
        opt1 writeInt16BE(Num, Num) -> Num = Lower::Todo;
        opt1 writeInt16LE(Num, Num) -> Num = Lower::Todo;
        opt1 writeUInt32BE(Num, Num) -> Num = Lower::Todo;
        opt1 writeUInt32LE(Num, Num) -> Num = Lower::Todo;
        opt1 writeInt32BE(Num, Num) -> Num = Lower::Todo;
        opt1 writeInt32LE(Num, Num) -> Num = Lower::Todo;
        opt1 writeFloatBE(Num, Num) -> Num = Lower::Todo;
        opt1 writeFloatLE(Num, Num) -> Num = Lower::Todo;
        opt1 writeDoubleBE(Num, Num) -> Num = Lower::Todo;
        opt1 writeDoubleLE(Num, Num) -> Num = Lower::Todo;
        opt1 writeBigInt64BE(BigInt, Num) -> Num = Lower::Todo;
        opt1 writeBigInt64LE(BigInt, Num) -> Num = Lower::Todo;
        opt1 writeBigUInt64BE(BigInt, Num) -> Num = Lower::Todo;
        opt1 writeBigUInt64LE(BigInt, Num) -> Num = Lower::Todo;

        // In place, and the length has to divide the width or node throws.
        fn swap16() -> Self = Lower::Todo;
        fn swap32() -> Self = Lower::Todo;
        fn swap64() -> Self = Lower::Todo;
    }
}
