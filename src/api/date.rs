//! `Date`, of which only `now` exists.
//!
//! The rest is listed rather than omitted because a program that reaches one
//! should be told which member is missing. Temporal is the better answer for
//! most of this and is a surface of its own when it comes.

use super::*;

members! {
    "Date" {
        fn now() -> Num = Lower::Custom;
        fn parse(Str) -> Num = Lower::Todo;
        fn UTC(Num, Num) -> Num = Lower::Todo;
    }

    "Date.prototype" {
        fn getTime() -> Num = Lower::Todo;
        fn toISOString() -> Str = Lower::Todo;
        fn getFullYear() -> Num = Lower::Todo;
        fn getMonth() -> Num = Lower::Todo;
        fn getDate() -> Num = Lower::Todo;
        fn getHours() -> Num = Lower::Todo;
        fn getMinutes() -> Num = Lower::Todo;
        fn getSeconds() -> Num = Lower::Todo;
    }
}
