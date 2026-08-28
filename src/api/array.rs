//! `Array`.
//!
//! Every lowering is `Custom`, and for a reason worth stating: a chain of
//! adapters is one loop rather than one per link, which is decided before the
//! receiver is even lowered. `push` grows the payload, `join` computes an
//! element kind, and `sort` calls back into the program. None of that is a
//! call with rearranged arguments.
//!
//! What the table holds is the signature, which is where an arity disagreeing
//! with the lowering used to hide. `map`, `reduce`, `find` and `flatMap` are
//! absent because their result type comes from the callback, so they have to
//! be typed after it rather than from a table.

use super::*;

members! {
    "Array.prototype" {
        fn push(Elem) -> Num = Lower::Custom;
        // The lib types these as `T | undefined`, and they are.
        fn pop() -> (Opt<Elem>) = Lower::Custom;
        fn shift() -> (Opt<Elem>) = Lower::Custom;
        fn unshift(Elem) -> Num = Lower::Custom;

        fn indexOf(Elem) -> Num = Lower::Custom;
        fn lastIndexOf(Elem) -> Num = Lower::Custom;
        fn includes(Elem) -> Bool = Lower::Custom;

        opt0 join(Str) -> Str = Lower::Custom;
        opt0 slice(Num, Num) -> Self = Lower::Custom;
        fn concat(Self) -> Self = Lower::Custom;
        fn reverse() -> Self = Lower::Custom;
        fn fill(Elem) -> Self = Lower::Custom;

        fn forEach((Fn(Elem, Num) -> Void)) -> Void = Lower::Custom;
        fn filter((Fn(Elem, Num) -> Bool)) -> Self = Lower::Custom;
        fn findIndex((Fn(Elem, Num) -> Bool)) -> Num = Lower::Custom;
        fn some((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom;
        fn every((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom;
        opt0 sort((Fn(Elem, Elem) -> Num)) -> Self = Lower::Custom;
    }
}
