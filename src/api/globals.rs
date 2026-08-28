//! The free functions, which are called without naming anything first.
//!
//! `String` and `Number` are here as functions rather than as the constructors
//! they also are: `String(x)` converts and `new String(x)` is a boxed object
//! nothing here builds.

use super::*;

members! {
    "" {
        opt1 parseInt(Str, Num) -> Num = Lower::Custom;
        fn parseFloat(Str) -> Num = Lower::Custom;
        fn isNaN(Num) -> Bool = Lower::Custom;
        fn isFinite(Num) -> Bool = Lower::Custom;
        fn String(Num) -> Str = Lower::Custom;
        fn Number(Str) -> Num = Lower::Custom;
        fn setTimeout((Fn() -> Void), Num) -> Void = Lower::Custom;
        fn queueMicrotask((Fn() -> Void)) -> Void = Lower::Custom;

        opt1 setInterval((Fn() -> Void), Num) -> Num = Lower::Todo;
        fn clearTimeout(Num) -> Void = Lower::Todo;
        fn clearInterval(Num) -> Void = Lower::Todo;
        fn structuredClone(Str) -> Str = Lower::Todo;
        fn encodeURIComponent(Str) -> Str = Lower::Todo;
        fn decodeURIComponent(Str) -> Str = Lower::Todo;
        fn encodeURI(Str) -> Str = Lower::Todo;
        fn decodeURI(Str) -> Str = Lower::Todo;
        fn atob(Str) -> Str = Lower::Todo;
        fn btoa(Str) -> Str = Lower::Todo;
    }
}
