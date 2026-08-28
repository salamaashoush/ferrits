//! `RegExp`, none of which exists.
//!
//! No C engine implements ECMAScript's semantics, so this is a decision rather
//! than a gap to fill in passing: PCRE2 with its compatibility flags is close
//! and differs in ways the conformance suite would find, and an engine written
//! against the specification is the honest alternative. Until then a regular
//! expression is a compile error naming itself.

use super::*;

members! {
    "RegExp" {
        fn escape(Str) -> Str = Lower::Todo;
    }

    "RegExp.prototype" {
        fn test(Str) -> Bool = Lower::Todo;
        fn exec(Str) -> [Str] = Lower::Todo;
    }
}
