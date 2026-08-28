//! `Temporal`, the modern replacement for `Date`.
//!
//! A large surface with a time zone database under it, and the right answer
//! for everything `date.rs` lists as missing. Worth doing after the server
//! rather than before it.

use super::*;

members! {
    "Temporal.Now" {
        fn instant() -> Str = Lower::Todo;
        fn plainDateISO() -> Str = Lower::Todo;
    }

    "Temporal.Instant" {
        fn from(Str) -> Str = Lower::Todo;
        fn fromEpochMilliseconds(Num) -> Str = Lower::Todo;
    }
}
