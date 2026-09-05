//! `Symbol`, none of which exists.
//!
//! A symbol is a value with no representation here: every property key is a
//! string, and the well-known symbols are how iteration and disposal are
//! spelled in the specification rather than how they are implemented.

use super::*;

members! {
    "Symbol" {
        opt0 for(Str) -> Str = Lower::Todo;
        fn keyFor(Str) -> Str = Lower::Todo;
    }
}
