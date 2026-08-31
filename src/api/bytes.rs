//! `Uint8Array`, and the typed arrays that will join it.
//!
//! Every method here is a `memset`, a `memcpy` or a `memchr` with its range
//! clamped the way `Array.prototype.slice` clamps, so the table can spell all
//! of them and none needs a lowering of its own.

use super::*;

members! {
    // `Uint8Array`'s own, ahead of what it shares. The ES2026 base64 and hex
    // pairs are a byte array's and not every width's: `%TypedArray%.prototype`
    // has none of them, and declaring them there would accept
    // `new Float64Array(2).toHex()`, which `tsc` rejects.
    "Uint8Array" {
        fn fromHex(Str) -> Bytes = Lower::Rt("ts_bytes_from_hex", &[At(0)]);
        opt1 fromBase64(Str, Opts) -> Bytes =
            Lower::Custom(crate::build::lower::bytes::from_base64);
    }

    "Uint8Array.prototype" {
        fn toHex() -> Str = Lower::Rt("ts_bytes_to_hex", &[Recv]);
        // The two options are independent: `base64url` still pads unless
        // `omitPadding` says otherwise. Both select behaviour rather than
        // being carried into it, so both are read at the call.
        opt0 toBase64(Opts) -> Str = Lower::Custom(crate::build::lower::bytes::method);
    }

    // What the `BigInt64Array` pair answers ahead of the shared surface. Only
    // the members that take or give back an element are here; everything that
    // moves bytes without reading them is the shared one's and works unchanged.
    "BigIntArray.prototype" {
        opt1 fill(Elem, Num, Num) -> Self =
            Lower::Rt("ts_bytes_fill_big", &[Recv, At(0), AtOr(1, I(0)), AtOrLen(2), RecvWidth]);
        opt1 indexOf(Elem, Num) -> Num =
            Lower::Rt("ts_bytes_index_of_big", &[Recv, At(0), AtOr(1, I(0)), RecvWidth]);
        opt1 includes(Elem, Num) -> Bool =
            Lower::Rt("ts_bytes_includes_big", &[Recv, At(0), AtOr(1, I(0)), RecvWidth]);
        opt1 lastIndexOf(Elem, Num) -> Num =
            Lower::Rt("ts_bytes_last_index_of_big", &[Recv, At(0), AtOrLen(1), RecvWidth]);
        opt0 join(Str) -> Str =
            Lower::Rt("ts_bytes_join_big", &[Recv, AtOr(0, S(",")), RecvWidth]);
        fn toString() -> Str =
            Lower::Rt("ts_bytes_join_big", &[Recv, Const(S(",")), RecvWidth]);
        fn with(Num, Elem) -> Self =
            Lower::Rt("ts_bytes_with_big", &[Recv, At(0), At(1), RecvWidth]);
    }

    "TypedArray.prototype" {
        // `fill(v)` is `fill(v, 0, this.length)`, which is what the two length
        // forms are for. The store truncates, so 300 fills with 44.
        opt1 fill(Num, Num, Num) -> Self =
            Lower::Rt("ts_bytes_fill", &[Recv, At(0), AtOr(1, I(0)), AtOrLen(2), RecvWidth]);
        opt1 set(Self, Num) -> Void =
            Lower::Rt("ts_bytes_set", &[Recv, At(0), AtOr(1, I(0))]);
        opt0 slice(Num, Num) -> Self =
            Lower::Rt("ts_bytes_slice", &[Recv, AtOr(0, I(0)), AtOrLen(1)]);
        opt1 indexOf(Num, Num) -> Num =
            Lower::Rt("ts_bytes_index_of", &[Recv, At(0), AtOr(1, I(0)), RecvWidth]);
        opt1 includes(Num, Num) -> Bool =
            Lower::Rt("ts_bytes_includes", &[Recv, At(0), AtOr(1, I(0)), RecvWidth]);

        // What the view is a view of, and where in it. A typed array that was
        // never asked owns its payload outright, so reading `.buffer` is what
        // makes the buffer rather than every array carrying one.
        prop buffer() -> ArrayBuffer = Lower::Rt("ts_bytes_buffer", &[Recv]);
        prop byteOffset() -> Num = Lower::Rt("ts_bytes_byte_offset", &[Recv]);
        prop byteLength() -> Num = Lower::Rt("ts_bytes_byte_length", &[Recv]);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Rt("ts_bytes_per_element", &[Recv]);

        // The other half of `slice`, and the whole reason the alias sets had to
        // change: this answers a second view over the same bytes where `slice`
        // answers a copy.
        opt0 subarray(Num, Num) -> Self =
            Lower::Rt("ts_bytes_subarray", &[Recv, AtOr(0, I(0)), AtOrLen(1)]);

        // The one that is not a call. `at` answers `number | undefined`, which
        // is a pointer to a boxed double rather than a register, so the range
        // test is a branch and only the branch that has an element allocates.
        // A negative index counts back from the end, which is the whole
        // difference between this and `b[i]`.
        fn at(Num) -> (Opt<Elem>) = Lower::Custom(crate::build::lower::bytes::method);

        // Overlapping by design, which is why it is a `memmove` and not a
        // `set` of a `slice`.
        opt2 copyWithin(Num, Num, Num) -> Self =
            Lower::Rt("ts_bytes_copy_within", &[Recv, At(0), AtOr(1, I(0)), AtOrLen(2)]);
        fn reverse() -> Self = Lower::Rt("ts_bytes_reverse", &[Recv]);
        fn toReversed() -> Self = Lower::Rt("ts_bytes_to_reversed", &[Recv]);

        // Numeric by default, which is the one place a typed array's `sort`
        // differs from an ordinary array's: `[10, 9].sort()` leaves them and
        // `new Int32Array([10, 9]).sort()` does not.
        opt0 sort((Fn(Num, Num) -> Num)) -> Self =
            Lower::Custom(crate::build::lower::bytes::method);
        opt0 toSorted((Fn(Num, Num) -> Num)) -> Self =
            Lower::Custom(crate::build::lower::bytes::method);

        // The default start is the last element rather than the first, and
        // `AtOrLen` hands the length for the runtime to step back from.
        opt1 lastIndexOf(Num, Num) -> Num =
            Lower::Rt("ts_bytes_last_index_of", &[Recv, At(0), AtOrLen(1), RecvWidth]);

        opt0 join(Str) -> Str = Lower::Rt("ts_bytes_join", &[Recv, AtOr(0, S(",")), RecvWidth]);
        // `toString` is `join(",")` with the separator taken away rather than
        // defaulted, which is why it is the same helper and not the same line.
        fn toString() -> Str = Lower::Rt("ts_bytes_join", &[Recv, Const(S(",")), RecvWidth]);

        fn with(Num, Num) -> Self = Lower::Rt("ts_bytes_with", &[Recv, At(0), At(1), RecvWidth]);

        // The callback-taking half. Every one of these has a result the table
        // can spell, which is what an ordinary array's cannot: `map` there
        // answers an array of whatever the callback returned, and here it
        // answers one of the receiver's own width, the callback having had to
        // return a number. `reduce` is the one left out, its accumulator being
        // the callback's to decide, and it is typed beside `Array`'s.
        fn forEach((Fn(Elem, Num) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::bytes::method);
        fn map((Fn(Elem, Num) -> Elem)) -> Self =
            Lower::Custom(crate::build::lower::bytes::method);
        fn filter((Fn(Elem, Num) -> Bool)) -> Self =
            Lower::Custom(crate::build::lower::bytes::method);
        fn some((Fn(Elem, Num) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::bytes::method);
        fn every((Fn(Elem, Num) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::bytes::method);
        fn find((Fn(Elem, Num) -> Bool)) -> (Opt<Elem>) =
            Lower::Custom(crate::build::lower::bytes::method);
        fn findIndex((Fn(Elem, Num) -> Bool)) -> Num =
            Lower::Custom(crate::build::lower::bytes::method);
        fn findLast((Fn(Elem, Num) -> Bool)) -> (Opt<Elem>) =
            Lower::Custom(crate::build::lower::bytes::method);
        fn findLastIndex((Fn(Elem, Num) -> Bool)) -> Num =
            Lower::Custom(crate::build::lower::bytes::method);
    }
}
