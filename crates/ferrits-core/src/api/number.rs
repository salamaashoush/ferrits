//! `Number`.
//!
//! The receiver is the only one here that is not a pointer. A `number` may be
//! held as an integer and every helper takes it as a double, so `Recv` widens
//! it rather than each entry saying so.

use super::*;

members! {
    // The statics. The four tests take anything, which is what TypeScript
    // declares them as, `(number: unknown) => boolean`: a value that is not a
    // number answers false, and `lower::number::statik` decides which by the
    // argument's type where it is written.
    "Number" {
        fn isInteger(Unknown) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        fn isFinite(Unknown) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        fn isNaN(Unknown) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        fn isSafeInteger(Unknown) -> Bool = Lower::Custom(crate::build::lower::number::statik);
        // Both take a string. The arm this replaced typed the argument as a
        // number and never checked it, so every caller handed it a string and
        // nothing said so; the declaration says it now. Both are a plain call,
        // radix included, which is what the arm was doing by hand.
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
        // digits and writes a negative zero with its sign, so `(1234567)` is
        // "1,234,567" and `(1/3)` is "0.333". That is `Intl.NumberFormat` over
        // the host's locale, and it is the same options bag read the same way,
        // at the call. One formatter on the stack rather than an object node
        // builds and throws away.
        opt0 toLocaleString(_, Opts) -> Str =
            Lower::Custom(crate::build::lower::intl::number_to_locale);

        // A number is already itself.
        fn valueOf() -> Num value crate::build::lower::object::number_value_of_value =
            Lower::Custom(crate::build::lower::number::value_of);
    }
}
