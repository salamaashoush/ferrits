//! The ES2025 iterator helpers, which are lazy by specification.
//!
//! That makes them fusion by specification too: a chain over an iterator is
//! one pass whether or not the optimiser notices, which is the opposite of the
//! array methods where fusion is an optimisation.

use super::*;

members! {
    "Iterator.prototype" {
        fn map(Str) -> Str = Lower::Todo;
        fn filter(Str) -> Str = Lower::Todo;
        fn take(Num) -> Str = Lower::Todo;
        fn drop(Num) -> Str = Lower::Todo;
        fn flatMap(Str) -> Str = Lower::Todo;
        fn reduce(Str) -> Str = Lower::Todo;
        fn toArray() -> [Str] = Lower::Todo;
        fn forEach(Str) -> Void = Lower::Todo;
        fn some(Str) -> Bool = Lower::Todo;
        fn every(Str) -> Bool = Lower::Todo;
        fn find(Str) -> Str = Lower::Todo;
    }
}
