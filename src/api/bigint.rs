//! `BigInt`: the two statics, which are the only place a `bigint` has a width.
//!
//! Everything else about the type is operators and literals rather than a
//! surface, which is why this file is two lines: `runtime/bigint.c` is where
//! the type actually is.

use super::*;

members! {
    // A boolean is one machine bit here, so neither of these is a lookup on a
    // wrapper object: `toString` is the two literal strings and `valueOf` is
    // the bit itself. Declared rather than built because `String(b)` and the
    // template form already say both, and a member nobody needs is still a
    // member a program may write.
    "Boolean.prototype" {
        fn toString() -> Str = Lower::Todo;
        fn valueOf() -> Bool = Lower::Todo;
    }

    "BigInt.prototype" {
        opt0 toString(Num) -> Str = Lower::Todo;
        fn valueOf() -> _ = Lower::Todo;
        opt0 toLocaleString(Str, Opts) -> Str = Lower::Refused(
            "it groups the digits of a value a double cannot hold, and the formatter here \
             takes one; `Number.prototype.toLocaleString` is the built half and is exact \
             below 2^53"
        );
    }

    "BigInt" {
        // The bits argument comes first, which is node's order and not the
        // one a reader guesses: `BigInt.asIntN(8, 255n)` is `-1n`.
        fn asIntN(Num, BigInt) -> BigInt =
            Lower::Rt("ts_bigint_as_int_n", &[At(0), At(1)]);
        fn asUintN(Num, BigInt) -> BigInt =
            Lower::Rt("ts_bigint_as_uint_n", &[At(0), At(1)]);
    }
}
