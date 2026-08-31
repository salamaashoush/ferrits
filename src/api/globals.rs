//! The free functions, which are called without naming anything first.
//!
//! `String` and `Number` are here as functions rather than as the constructors
//! they also are: `String(x)` converts and `new String(x)` is a boxed object
//! nothing here builds.

use super::*;

members! {
    "" {
        opt1 parseInt(Str, Num) -> Num = Lower::Custom(crate::build::lower::globals::call);
        fn parseFloat(Str) -> Num = Lower::Custom(crate::build::lower::globals::call);
        fn isNaN(Num) -> Bool = Lower::Custom(crate::build::lower::globals::call);
        fn isFinite(Num) -> Bool = Lower::Custom(crate::build::lower::globals::call);
        fn String(Num) -> Str = Lower::Custom(crate::build::lower::globals::call);
        fn Number(Str) -> Num = Lower::Custom(crate::build::lower::globals::call);
        // The conversion, which refuses a number that is not an integer: there
        // is no rounding here and `BigInt(1.5)` is a `RangeError` in node.
        fn BigInt(Num) -> BigInt = Lower::Rt("ts_bigint_from_f64", &[At(0)]);
        fn setTimeout((Fn() -> Void), Num) -> Void = Lower::Custom(crate::build::lower::globals::call);
        fn queueMicrotask((Fn() -> Void)) -> Void = Lower::Custom(crate::build::lower::globals::call);

        opt1 setInterval((Fn() -> Void), Num) -> Num = Lower::Todo;
        fn clearTimeout(Num) -> Void = Lower::Todo;
        fn clearInterval(Num) -> Void = Lower::Todo;
        fn structuredClone(Str) -> Str = Lower::Todo;

        // One helper per direction, and a flag for which of the two members it
        // is. The pair differs only in whether the reserved characters are
        // structure or text, which is one bit at the call and a table shared
        // by both ends in `runtime/encoding.c`.
        fn encodeURIComponent(Str) -> Str =
            Lower::Rt("ts_uri_encode", &[At(0), Const(B(true))]);
        fn encodeURI(Str) -> Str =
            Lower::Rt("ts_uri_encode", &[At(0), Const(B(false))]);
        fn decodeURIComponent(Str) -> Str =
            Lower::Rt("ts_uri_decode", &[At(0), Const(B(true))]);
        fn decodeURI(Str) -> Str =
            Lower::Rt("ts_uri_decode", &[At(0), Const(B(false))]);

        // Named for the direction they go rather than for what they read like:
        // `btoa` encodes and `atob` decodes.
        fn btoa(Str) -> Str = Lower::Rt("ts_base64_encode", &[At(0)]);
        fn atob(Str) -> Str = Lower::Rt("ts_base64_decode", &[At(0)]);
    }
}
