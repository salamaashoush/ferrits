//! `String`.
//!
//! Every one of these was a signature in one file and a match arm in another,
//! with nothing tying them. They were the first surface moved onto the table,
//! and they moved needing only one thing it could not already say: `slice` and
//! `substring` pass the runtime a flag for whether the end was given at all,
//! which `Have` is.

use super::*;

members! {
    "String.prototype" {
        fn toUpperCase() -> Str = Lower::Rt("ts_str_upper", &[Recv]);
        fn toLowerCase() -> Str = Lower::Rt("ts_str_lower", &[Recv]);

        // One helper, two flags: which ends to trim.
        fn trim() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(true)), Const(B(true))]);
        fn trimStart() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(true)), Const(B(false))]);
        fn trimEnd() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(false)), Const(B(true))]);

        // The fourth argument says whether an end was written at all, which is
        // not the same as it being zero: `slice(2)` runs to the end and
        // `slice(2, 0)` is empty.
        opt1 slice(Num, Num) -> Str =
            Lower::Rt("ts_str_slice", &[Recv, At(0), AtOr(1, F(0.0)), Have(1)]);
        opt1 substring(Num, Num) -> Str =
            Lower::Rt("ts_str_substring", &[Recv, At(0), AtOr(1, F(0.0)), Have(1)]);

        opt1 indexOf(Str, Num) -> Num =
            Lower::Rt("ts_str_index_of", &[Recv, At(0), AtOr(1, F(0.0))]);
        fn lastIndexOf(Str) -> Num = Lower::Rt("ts_str_last_index_of", &[Recv, At(0)]);
        fn includes(Str) -> Bool = Lower::Rt("ts_str_includes", &[Recv, At(0)]);
        fn startsWith(Str) -> Bool = Lower::Rt("ts_str_starts_with", &[Recv, At(0)]);
        fn endsWith(Str) -> Bool = Lower::Rt("ts_str_ends_with", &[Recv, At(0)]);

        fn split(Str) -> [Str] = Lower::Rt("ts_str_split", &[Recv, At(0)]);
        fn repeat(Num) -> Str = Lower::Rt("ts_str_repeat", &[Recv, At(0)]);
        fn concat(Str) -> Str = Lower::Rt("ts_str_concat", &[Recv, At(0)]);
        fn localeCompare(Str) -> Num = Lower::Rt("ts_str_cmp", &[Recv, At(0)]);

        // `charAt` and `at` differ on a negative index in JavaScript, and
        // neither is reachable with one here: the checker types the argument
        // as a number and the runtime clamps. They share a helper because they
        // shared one before.
        fn charAt(Num) -> Str = Lower::Rt("ts_str_char_at", &[Recv, At(0)]);
        fn at(Num) -> Str = Lower::Rt("ts_str_char_at", &[Recv, At(0)]);
        fn charCodeAt(Num) -> Num = Lower::Rt("ts_str_char_code_at", &[Recv, At(0)]);
        // Not the same helper as `charCodeAt`, which is what it used to be:
        // outside the basic plane one answers a surrogate and the other the
        // code point, and outside the string one answers NaN and the other
        // `undefined`, which is why this one is optional.
        fn codePointAt(Num) -> (Opt<Num>) =
            Lower::Rt("ts_str_code_point_at", &[Recv, At(0)]);

        fn replace(Str, Str) -> Str =
            Lower::Rt("ts_str_replace", &[Recv, At(0), At(1), Const(B(false))]);
        fn replaceAll(Str, Str) -> Str =
            Lower::Rt("ts_str_replace", &[Recv, At(0), At(1), Const(B(true))]);

        // The pad defaults to a space, which the table interns like any other
        // literal the source never wrote.
        opt1 padStart(Num, Str) -> Str =
            Lower::Rt("ts_str_pad", &[Recv, At(0), AtOr(1, S(" ")), Const(B(true))]);
        opt1 padEnd(Num, Str) -> Str =
            Lower::Rt("ts_str_pad", &[Recv, At(0), AtOr(1, S(" ")), Const(B(false))]);
    }
}
