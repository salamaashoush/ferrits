//! `node:buffer`. A `Buffer` is a `Uint8Array` at run time and a surface of
//! its own to the type checker.
//!
//! It is a variant rather than `TypedArray(Prim::U8)` because the two surfaces
//! differ in both directions. `readUInt32BE` is a `Buffer`'s and not a typed
//! array's, `toBase64` is the other way round, `toString()` answers the
//! decoded text here and `"[object Uint8Array]"` there, and `console.log`
//! writes `<Buffer 01 02>` for one and `Uint8Array(2) [ 1, 2 ]` for the other.
//! Answering either where node answers the other is a divergence.
//!
//! The chain is `Buffer.prototype`, then `Uint8Array.prototype`, then the
//! shared `%TypedArray%.prototype`, which is the one the specification has and
//! is what `api::inherited` spells out. Everything not named here comes
//! from one of the other two: `subarray`, `slice`, `fill`, `indexOf` and the
//! callback methods are all a typed array's and need nothing of their own.
//!
//! The `read`/`write` pairs are a `DataView`'s accessors under node's older
//! names, so they lower to the same helpers: the offset is unaligned either
//! way and the byte order is in the name here instead of in a flag. The width
//! is the `TsPrim` tag `runtime/rt.h` numbers.

use super::*;

/// What `buf.write(s, ...)` takes after the string: an offset and a length,
/// each a number, up to an encoding.
fn buf_write_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let mut encoded = false;
    for (i, t) in r.args().iter().enumerate().skip(1) {
        let is_str = matches!(t.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_));
        if encoded || (!is_str && !t.is_num()) || (is_str && i > 3) || (!is_str && i == 3) {
            return Err("`write` takes the string, then an offset and a length, then an encoding".into());
        }
        encoded = is_str;
    }
    Ok(Ty::Num)
}

/// `indexOf`'s value is a string, a `Uint8Array` or a byte, and what follows
/// it an offset and an encoding, or the encoding alone.
fn buf_search_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {}
        Some(t) if t.is_num() => {}
        Some(Ty::TypedArray(crate::ty::Prim::U8 | crate::ty::Prim::U8B)) => {}
        Some(other) => {
            return Err(format!(
                "`indexOf` on a `Buffer` looks for a string, a `Uint8Array` or a byte, and this is a `{other}`"
            ))
        }
        None => return Err("`indexOf` needs the value to look for".into()),
    }
    for (i, t) in r.args().iter().enumerate().skip(1) {
        let is_str = matches!(t.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_));
        if !(is_str || (i == 1 && t.is_num())) {
            return Err("`indexOf` takes the value, then a byte offset, then an encoding".into());
        }
    }
    Ok(Ty::Num)
}

fn buf_includes_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    buf_search_ty(r).map(|_| Ty::Bool)
}

members! {
    "buffer" {
        // The two node reports, and they are node's numbers rather than this
        // allocator's: a program reads them to size a chunk before it asks
        // for one, so answering something larger would be a promise this
        // cannot keep and something smaller would refuse what node allows.
        // `kMaxLength` is what a `Buffer` may be and `kStringMaxLength` what
        // `toString` may answer, and they differ by a factor of sixteen
        // because V8's string is the tighter of the two.
        prop kMaxLength() -> Num = Lower::Const(I(9007199254740991));
        prop kStringMaxLength() -> Num = Lower::Const(I(536870888));
        // What the bytes are, rather than what a decode of them would be.
        fn isUtf8(Bytes) -> Bool = Lower::Rt("ts_buf_is_utf8", &[At(0)]);
        fn isAscii(Bytes) -> Bool = Lower::Rt("ts_buf_is_ascii", &[At(0)]);
    }

    "Buffer" {
        // Zeroed, and `allocUnsafe` is the same allocation under the other
        // name: node's is uninitialised because it comes off a pool, and every
        // payload here arrives zeroed from the allocator, so the two answer
        // the same bytes.
        opt1 alloc(Num, Num) -> Buffer = Lower::Rt("ts_buf_alloc", &[At(0), AtOr(1, I(0))]);
        fn allocUnsafe(Num) -> Buffer = Lower::Rt("ts_buf_alloc_unsafe", &[At(0)]);
        // Node's is `allocUnsafe` without its pool, and this one has no pool.
        fn allocUnsafeSlow(Num) -> Buffer = Lower::Rt("ts_buf_alloc_unsafe", &[At(0)]);
        // Four sources, and which of them it is comes from the argument's
        // type rather than from a flag: a string at an encoding, a list of
        // numbers each taken modulo 256, another view whose elements are
        // converted the same way, and an `ArrayBuffer`, which is the one that
        // shares rather than copies. The parameters are `_` because one line
        // cannot say four argument lists; the lowering is what checks each.
        opt1 from(_, _, _) -> Buffer = Lower::Custom(crate::build::lower::buffer::from);
        // Node takes any `Uint8Array`s, a `Buffer` being one.
        opt1 concat([Bytes], Num) -> Buffer =
            Lower::Rt("ts_buf_concat", &[At(0), AtOr(1, I(0)), Have(1)]);
        // Answered from the argument's type rather than from the value: a
        // `Buffer` and a `Uint8Array` are one object at run time and nothing
        // there could tell them apart.
        fn isBuffer(Bytes) -> Bool = Lower::Custom(crate::build::lower::buffer::is_buffer);
        fn isEncoding(Str) -> Bool = Lower::Rt("ts_buf_is_encoding", &[At(0)]);
        // The encoded length of a string, which is not its `length` for
        // anything outside ASCII and is what a caller sizes a buffer with.
        opt1 byteLength(Str, BufEnc) -> Num =
            Lower::Rt("ts_buf_byte_length", &[At(0), AtOr(1, S("utf8"))]);
        fn compare(Buffer, Buffer) -> Num = Lower::Rt("ts_buf_compare", &[At(0), At(1)]);
    }

    "Buffer.prototype" {
        opt0 toString(BufEnc, Num, Num) -> Str =
            Lower::Rt("ts_buf_to_str", &[Recv, AtOr(0, S("utf8")), AtOr(1, I(0)), AtOrLen(2)]);
        // Node's three spellings: `(s, encoding)`, `(s, offset, encoding)` and
        // `(s, offset, length, encoding)`, which one being what the arguments
        // after the string are: numbers until the encoding.
        opt1 write(Str, _, _, _) -> Num from buf_write_ty =
            Lower::Custom(crate::build::lower::buffer::write);
        fn equals(Buffer) -> Bool = Lower::Rt("ts_buf_equals", &[Recv, At(0)]);
        // node's `bidirectionalIndexOf`: the bytes of a string in an encoding,
        // of a view, or one byte, searched from an offset either way.
        opt1 indexOf(_, _, _) -> Num from buf_search_ty =
            Lower::Custom(crate::build::lower::buffer::index_of);
        opt1 lastIndexOf(_, _, _) -> Num from buf_search_ty =
            Lower::Custom(crate::build::lower::buffer::last_index_of);
        opt1 includes(_, _, _) -> Bool from buf_includes_ty =
            Lower::Custom(crate::build::lower::buffer::includes);
        fn compare(Buffer) -> Num = Lower::Rt("ts_buf_compare", &[Recv, At(0)]);
        opt1 copy(Buffer, Num, Num, Num) -> Num =
            Lower::Rt("ts_buf_copy", &[Recv, At(0), AtOr(1, I(0)), AtOr(2, I(0)), AtOrLen(3)]);
        // Declared and not built, and the reason is the record rather than the
        // walk. It answers `{ type: "Buffer", data: number[] }`, whose first
        // field is named `type`, which `records!` cannot spell because it
        // takes an `ident` and `type` is a Rust keyword, and whose second is
        // an array of numbers, which no record here has: a record's fields are
        // scalars and one nested record.
        //
        // What a program actually reaches this through is
        // `JSON.stringify(buf)`, and that answers node's shape:
        // `src/build/lower/json.rs` writes it where the type is known, which
        // is the same place it decides everything else about a document.
        opt0 toJSON() -> Str = Lower::Todo;

        // One byte has no byte order, which is why these four take no suffix.
        opt1 readUInt8(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(1)), Const(I(1))]);
        opt1 readInt8(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(0)), Const(I(1))]);
        opt1 writeUInt8(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num",
            &[Recv, AtOr(1, I(0)), At(0), Const(I(1)), Const(I(1))],
        );
        opt1 writeInt8(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num",
            &[Recv, AtOr(1, I(0)), At(0), Const(I(0)), Const(I(1))],
        );

        opt1 readUInt16BE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(4)), Const(I(0))]);
        opt1 readUInt16LE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(4)), Const(I(1))]);
        opt1 readInt16BE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(3)), Const(I(0))]);
        opt1 readInt16LE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(3)), Const(I(1))]);
        opt1 readUInt32BE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(6)), Const(I(0))]);
        opt1 readUInt32LE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(6)), Const(I(1))]);
        opt1 readInt32BE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(5)), Const(I(0))]);
        opt1 readInt32LE(Num) -> Num =
            Lower::Rt("ts_view_get_int", &[Recv, AtOr(0, I(0)), Const(I(5)), Const(I(1))]);
        opt1 readFloatBE(Num) -> Num =
            Lower::Rt("ts_view_get", &[Recv, AtOr(0, I(0)), Const(I(7)), Const(I(0))]);
        opt1 readFloatLE(Num) -> Num =
            Lower::Rt("ts_view_get", &[Recv, AtOr(0, I(0)), Const(I(7)), Const(I(1))]);
        opt1 readDoubleBE(Num) -> Num =
            Lower::Rt("ts_view_get", &[Recv, AtOr(0, I(0)), Const(I(8)), Const(I(0))]);
        opt1 readDoubleLE(Num) -> Num =
            Lower::Rt("ts_view_get", &[Recv, AtOr(0, I(0)), Const(I(8)), Const(I(1))]);

        opt1 writeUInt16BE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(4)), Const(I(0))]);
        opt1 writeUInt16LE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(4)), Const(I(1))]);
        opt1 writeInt16BE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(3)), Const(I(0))]);
        opt1 writeInt16LE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(3)), Const(I(1))]);
        opt1 writeUInt32BE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(6)), Const(I(0))]);
        opt1 writeUInt32LE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(6)), Const(I(1))]);
        opt1 writeInt32BE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(5)), Const(I(0))]);
        opt1 writeInt32LE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(5)), Const(I(1))]);
        opt1 writeFloatBE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(7)), Const(I(0))]);
        opt1 writeFloatLE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(7)), Const(I(1))]);
        opt1 writeDoubleBE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(8)), Const(I(0))]);
        opt1 writeDoubleLE(Num, Num) -> Num = Lower::Rt(
            "ts_buf_write_num", &[Recv, AtOr(1, I(0)), At(0), Const(I(8)), Const(I(1))]);

        // The four whose value is a `bigint`, which are the same accessors at
        // a width a double cannot hold exactly.
        opt1 readBigInt64BE(Num) -> BigInt =
            Lower::Rt("ts_view_get_big", &[Recv, AtOr(0, I(0)), Const(I(9)), Const(I(0))]);
        opt1 readBigInt64LE(Num) -> BigInt =
            Lower::Rt("ts_view_get_big", &[Recv, AtOr(0, I(0)), Const(I(9)), Const(I(1))]);
        opt1 readBigUInt64BE(Num) -> BigInt =
            Lower::Rt("ts_view_get_big", &[Recv, AtOr(0, I(0)), Const(I(10)), Const(I(0))]);
        opt1 readBigUInt64LE(Num) -> BigInt =
            Lower::Rt("ts_view_get_big", &[Recv, AtOr(0, I(0)), Const(I(10)), Const(I(1))]);
        opt1 writeBigInt64BE(BigInt, Num) -> Num = Lower::Rt(
            "ts_buf_write_big", &[Recv, AtOr(1, I(0)), At(0), Const(I(9)), Const(I(0))]);
        opt1 writeBigInt64LE(BigInt, Num) -> Num = Lower::Rt(
            "ts_buf_write_big", &[Recv, AtOr(1, I(0)), At(0), Const(I(9)), Const(I(1))]);
        opt1 writeBigUInt64BE(BigInt, Num) -> Num = Lower::Rt(
            "ts_buf_write_big", &[Recv, AtOr(1, I(0)), At(0), Const(I(10)), Const(I(0))]);
        opt1 writeBigUInt64LE(BigInt, Num) -> Num = Lower::Rt(
            "ts_buf_write_big", &[Recv, AtOr(1, I(0)), At(0), Const(I(10)), Const(I(1))]);

        // In place, and the length has to divide the width or node throws.
        fn swap16() -> Self = Lower::Rt("ts_buf_swap", &[Recv, Const(I(2))]);
        fn swap32() -> Self = Lower::Rt("ts_buf_swap", &[Recv, Const(I(4))]);
        fn swap64() -> Self = Lower::Rt("ts_buf_swap", &[Recv, Const(I(8))]);
    }
}

/// The encodings node's `Buffer` takes, which the table spells `BufEnc`.
///
/// Exposed because `Buffer.from` is a `Custom` lowering and still has to check
/// its second argument against the same list: two copies of it is how an
/// encoding gets accepted in one place and refused in the other.
pub fn enc_ty() -> Ty {
    t!(&Ty::Void, BufEnc)
}
