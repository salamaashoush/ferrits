//! `Uint8Array`, and the typed arrays that will join it.
//!
//! Every method here is a `memset`, a `memcpy` or a `memchr` with its range
//! clamped the way `Array.prototype.slice` clamps, so the table can spell all
//! of them and none needs a lowering of its own.

use super::*;

members! {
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

        // The one that is not a call. `at` answers `number | undefined`, which
        // is a pointer to a boxed double rather than a register, so the range
        // test is a branch and only the branch that has an element allocates.
        // A negative index counts back from the end, which is the whole
        // difference between this and `b[i]`.
        fn at(Num) -> (Opt<Num>) = Lower::Custom(crate::build::lower::bytes::method);
    }
}
