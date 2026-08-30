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
        // Variadic, as they are in JavaScript: `push(a, b)` appends both. The
        // lowering already walked every argument; only the arity said one.
        rest push(Elem) -> Num = Lower::Custom(crate::build::lower::array::method);
        // The lib types these as `T | undefined`, and they are.
        fn pop() -> (Opt<Elem>) = Lower::Custom(crate::build::lower::array::method);
        fn shift() -> (Opt<Elem>) = Lower::Custom(crate::build::lower::array::method);
        rest unshift(Elem) -> Num = Lower::Custom(crate::build::lower::array::method);

        fn indexOf(Elem) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn lastIndexOf(Elem) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn includes(Elem) -> Bool = Lower::Custom(crate::build::lower::array::method);

        opt0 join(Str) -> Str = Lower::Custom(crate::build::lower::array::method);
        opt0 slice(Num, Num) -> Self = Lower::Custom(crate::build::lower::array::method);
        fn concat(Self) -> Self = Lower::Custom(crate::build::lower::array::method);
        fn reverse() -> Self = Lower::Custom(crate::build::lower::array::method);
        fn fill(Elem) -> Self = Lower::Custom(crate::build::lower::array::method);

        fn forEach((Fn(Elem, Num) -> Void)) -> Void = Lower::Custom(crate::build::lower::array::method);
        fn filter((Fn(Elem, Num) -> Bool)) -> Self = Lower::Custom(crate::build::lower::array::method);
        fn findIndex((Fn(Elem, Num) -> Bool)) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn some((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
        fn every((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
        opt0 sort((Fn(Elem, Elem) -> Num)) -> Self = Lower::Custom(crate::build::lower::array::method);
    }
}
