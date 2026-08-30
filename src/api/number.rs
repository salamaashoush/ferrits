//! `Number`.
//!
//! The receiver is the only one here that is not a pointer. A `number` may be
//! held as an integer and every helper takes it as a double, so `Recv` widens
//! it rather than each entry saying so.

use super::*;

members! {
    // The statics. Each takes a number here rather than the string the
    // standard says `parseInt` and `parseFloat` take, which is what this
    // compiler has always done and what `lower::number::statik` reads.
    "Number" {
        fn isInteger(Num) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        fn isFinite(Num) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        fn isNaN(Num) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        fn isSafeInteger(Num) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        // Both take a string, which the arm this replaced typed as a number
        // and then never checked, and both are a plain call: the radix
        // `parseInt` takes was being dropped because the lowering asked the
        // table for one argument and then read a second that was never there.
        fn parseFloat(Str) -> Num = Lower::Rt("ts_parse_float", &[At(0)]);
        opt1 parseInt(Str, Num) -> Num = Lower::Rt("ts_parse_int", &[At(0), AtOr(1, F(0.0))]);
    }

    "Number.prototype" {
        opt0 toFixed(Num) -> Str =
            Lower::Rt("ts_num_to_fixed", &[Recv, AtOr(0, F(0.0))]);
        // The radix is read. Dropping it and answering base ten was a wrong
        // answer wearing a comment that called it a safe one: `(255).toString(16)`
        // is "ff" and was 255.
        opt0 toString(Num) -> Str =
            Lower::Rt("ts_num_to_radix", &[Recv, AtOr(0, F(10.0))]);

        // Leaving the digits off is not the same as passing zero: without one
        // `toExponential` uses as many as the value needs and `toPrecision`
        // answers what `String` does, so `Have` carries which.
        opt0 toExponential(Num) -> Str =
            Lower::Rt("ts_num_to_exponential", &[Recv, AtOr(0, F(0.0)), Have(0)]);
        opt0 toPrecision(Num) -> Str =
            Lower::Rt("ts_num_to_precision", &[Recv, AtOr(0, F(0.0)), Have(0)]);

        // Not `String`: node's groups by thousands, rounds to three fraction
        // digits and writes a negative zero with its sign, so `(1234567)`
        // is "1,234,567" and `(1/3)` is "0.333". That is `Intl.NumberFormat`
        // over the host's locale, which this has none of, and answering
        // something close would be a divergence in ordinary digits rather
        // than in an edge case. Declared so a program asking is told.
        fn toLocaleString() -> Str = Lower::Todo;

        // A number is already itself.
        fn valueOf() -> Num = Lower::Custom(crate::build::lower::number::value_of);
    }
}
