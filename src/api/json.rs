//! `JSON`.
//!
//! `stringify` is the half the type information pays for. The checker knows
//! the layout of what it was handed, so the call lowers to a flat sequence of
//! appends: the field names are constants, the order is the layout's, and
//! nothing at run time asks a value what it is. There is no document built
//! first and no dispatch per value, which is the difference between this and
//! every other implementation of it.
//!
//! What that costs is that the argument's type has to be one the checker can
//! walk. A `Map`, a `Set`, a promise or a function each answer something the
//! standard defines and nobody means, so each is refused by name rather than
//! quietly written as `{}`.
//!
//! Neither the signature nor the lowering is a line here: what `stringify`
//! takes is any type at all and what it does with one depends on which, so
//! both halves are in `infer.rs` and `build.rs` the way `Array.from`'s are.
//!
//! `parse` is the other half and is not built. It answers a value whose type
//! is not known ahead of time, which is exactly what this compiler refuses to
//! have; the honest version answers a declared shape and refuses anything
//! else, and that wants deciding before the code.

use super::*;

members! {
    "JSON" {
        opt1 stringify(Str, Str, Num) -> Str = Lower::Custom(crate::build::lower::json::stringify);
        fn parse(Str) -> Str = Lower::Todo;
    }
}
