//! `BigInt`: the two statics, which are the only place a `bigint` has a width.
//!
//! Everything else about the type is operators and literals rather than a
//! surface, which is why this file is two lines: `runtime/bigint.c` is where
//! the type actually is.

use super::*;

members! {
    "BigInt" {
        // The bits argument comes first, which is node's order and not the
        // one a reader guesses: `BigInt.asIntN(8, 255n)` is `-1n`.
        fn asIntN(Num, BigInt) -> BigInt =
            Lower::Rt("ts_bigint_as_int_n", &[At(0), At(1)]);
        fn asUintN(Num, BigInt) -> BigInt =
            Lower::Rt("ts_bigint_as_uint_n", &[At(0), At(1)]);
    }
}
