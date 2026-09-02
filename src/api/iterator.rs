//! The ES2025 iterator helpers, which are lazy by specification.
//!
//! That makes them fusion by specification too: a chain over an iterator is
//! one pass whether or not the optimiser notices, which is the opposite of the
//! array methods where fusion is an optimisation. `src/build/fuse.rs` is the
//! one mechanism behind both, and the difference between them is written
//! there: an array chain fuses only where the callbacks cannot notice one
//! another, because unfused is what an array's methods mean, and an iterator
//! chain always fuses, because fused is what an iterator's mean.
//!
//! So `take` really does stop the callbacks in front of it, and a `filter`
//! that rejects really does keep the `map` after it from running. What the
//! loop costs is the snapshot the source hands over: an `Iter` here is a dense
//! array the runtime already built, so a chain is one walk of it and no
//! closure is allocated for a callback written at the call.
//!
//! `map`, `flatMap`, `reduce` and `find` are absent from this table for the
//! same reason they are absent from `Array.prototype`'s: their result type
//! comes from a callback, so they are typed after what decides them rather
//! than from a line here.

use super::*;

members! {
    "Iterator.prototype" {
        fn filter((Fn(Elem, Num) -> Bool)) -> Self =
            Lower::Custom(crate::build::lower::iter::helper);
        fn take(Num) -> Self = Lower::Custom(crate::build::lower::iter::helper);
        fn drop(Num) -> Self = Lower::Custom(crate::build::lower::iter::helper);
        fn toArray() -> [Elem] = Lower::Custom(crate::build::lower::iter::helper);
        fn forEach((Fn(Elem, Num) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::iter::helper);
        fn some((Fn(Elem, Num) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::iter::helper);
        fn every((Fn(Elem, Num) -> Bool)) -> Bool =
            Lower::Custom(crate::build::lower::iter::helper);
    }
}
