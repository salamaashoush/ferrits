//! `JSON`, which does not exist yet.
//!
//! Listed so the gap is visible and a program reaching it is told which member
//! is missing rather than that `JSON` is not a name.
//!
//! When it is built, `stringify` over a value whose shape the checker knows is
//! straight-line code with no property enumeration and a size computed from the
//! layout, and `parse` into a known type writes fields directly rather than
//! building a document first. That is the largest identical-output-much-faster
//! win the type information buys, and neither half is started.

use super::*;

members! {
    "JSON" {
        opt1 stringify(Str, Str, Num) -> Str = Lower::Todo;
        fn parse(Str) -> Str = Lower::Todo;
    }
}
