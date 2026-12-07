//! `Uint8Array`, and the typed arrays that will join it.
//!
//! Every method here is a `memset`, a `memcpy` or a `memchr` with its range
//! clamped the way `Array.prototype.slice` clamps, so the table can spell all
//! of them and none needs a lowering of its own.
//!
//! The statics are per width and cannot be shared, because `from` and `of`
//! answer the type they were called on and a static has no receiver to read
//! that off. `BYTES_PER_ELEMENT` is a number the compiler knows, so it is a
//! constant rather than a call.

use super::*;

/// What the two `setFrom` members answer: how much of the input was consumed
/// and how many bytes reached the receiver.
fn transcoded_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "Transcoded")
}

members! {
    // `Uint8Array`'s own, ahead of what it shares. The ES2026 base64 and hex
    // pairs are a byte array's and not every width's: `%TypedArray%.prototype`
    // has none of them, and declaring them there would accept
    // `new Float64Array(2).toHex()`, which `tsc` rejects.
    "Uint8Array" {
        fn fromHex(Str) -> Bytes = Lower::Rt("ts_bytes_from_hex", &[At(0)]);
        opt1 fromBase64(Str, Opts) -> Bytes =
            Lower::Custom(crate::build::lower::bytes::from_base64);
        opt1 from([Num], _) -> Bytes =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> Bytes = Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(1));
    }

    "Int8Array" {
        opt1 from([Num], _) -> (Prim<I8>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<I8>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(1));
    }
    "Uint8ClampedArray" {
        opt1 from([Num], _) -> (Prim<U8C>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<U8C>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(1));
    }
    "Int16Array" {
        opt1 from([Num], _) -> (Prim<I16>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<I16>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(2));
    }
    "Uint16Array" {
        opt1 from([Num], _) -> (Prim<U16>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<U16>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(2));
    }
    "Int32Array" {
        opt1 from([Num], _) -> (Prim<I32>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<I32>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(4));
    }
    "Uint32Array" {
        opt1 from([Num], _) -> (Prim<U32>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<U32>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(4));
    }
    "Float16Array" {
        opt1 from([Num], _) -> (Prim<F16>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<F16>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(2));
    }
    "Float32Array" {
        opt1 from([Num], _) -> (Prim<F32>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<F32>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(4));
    }
    "Float64Array" {
        opt1 from([Num], _) -> (Prim<F64>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<F64>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(8));
    }
    "BigInt64Array" {
        opt1 from([BigInt], _) -> (Prim<I64>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<I64>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(8));
    }
    "BigUint64Array" {
        opt1 from([BigInt], _) -> (Prim<U64>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        rest of() -> (Prim<U64>) =
            Lower::Custom(crate::build::lower::bytes::static_from);
        prop BYTES_PER_ELEMENT() -> Num = Lower::Const(I(8));
    }

    "Uint8Array.prototype" {
        fn toHex() -> Str = Lower::Rt("ts_bytes_to_hex", &[Recv]);
        // The two options are independent: `base64url` still pads unless
        // `omitPadding` says otherwise. Both select behaviour rather than
        // being carried into it, so both are read at the call.
        opt0 toBase64(Opts) -> Str = Lower::Custom(crate::build::lower::bytes::method);
        // The other direction of the same pair, decoding into the receiver
        // rather than answering a new array. Bounded, so each answers how much
        // of the input it consumed and how many bytes it wrote.
        fn setFromHex(Str) -> _ from transcoded_ty =
            Lower::Rt("ts_bytes_set_from_hex", &[Recv, At(0)]);
        // `Ops` cannot carry this one: the options are read at the call the
        // way `fromBase64`'s are, so the lowering is where the two constants
        // they become are made.
        opt1 setFromBase64(Str, Opts) -> _ from transcoded_ty =
            Lower::Custom(crate::build::lower::bytes::set_from_base64);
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
        // node takes any array-like here, not only a view of the same width,
        // and converts each element the way a store at the receiver's width
        // converts. `Self` alone accepted only the one case that is a
        // `memmove`, so `new Int32Array(4).set([9, 8])` was a type error.
        opt1 set(_, Num) -> _ from set_ty =
            Lower::Custom(crate::build::lower::bytes::set);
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
        fn forEach((Fn(Elem, Num, Self) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::bytes::method);
        fn map((Fn(Elem, Num, Self) -> Elem)) -> Self =
            Lower::Custom(crate::build::lower::bytes::method);
        fn filter((Fn(Elem, Num, Self) -> Bool)) -> Self =
            Lower::Custom(crate::build::lower::bytes::method);
        fn some((Fn(Elem, Num, Self) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::bytes::method);
        fn every((Fn(Elem, Num, Self) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::bytes::method);
        fn find((Fn(Elem, Num, Self) -> Bool)) -> (Opt<Elem>) =
            Lower::Custom(crate::build::lower::bytes::method);
        fn findIndex((Fn(Elem, Num, Self) -> Bool)) -> Num =
            Lower::Custom(crate::build::lower::bytes::method);
        fn findLast((Fn(Elem, Num, Self) -> Bool)) -> (Opt<Elem>) =
            Lower::Custom(crate::build::lower::bytes::method);
        fn findLastIndex((Fn(Elem, Num, Self) -> Bool)) -> Num =
            Lower::Custom(crate::build::lower::bytes::method);
    }
}

/// What `set` takes, which the declared parameter cannot say: a view of any
/// width or a `number[]`, and one line of table cannot spell a union. The
/// receiver's own width is checked by the lowering, which has it.
fn set_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::TypedArray(_)) => Ok(Ty::Void),
        Some(Ty::Array(e)) if e.is_num() => Ok(Ty::Void),
        Some(other) => Err(format!(
            "`set` reads from a typed array or a `number[]`, and this is a `{other}`"
        )),
        None => Err("`set` needs something to read from".into()),
    }
}
