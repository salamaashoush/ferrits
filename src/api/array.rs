//! `Array`.
//!
//! Every lowering is `Custom`, and for a reason worth stating: a chain of
//! adapters is one loop rather than one per link, which is decided before the
//! receiver is even lowered. `push` grows the payload, `join` computes an
//! element kind, and `sort` calls back into the program. None of that is a
//! call with rearranged arguments.
//!
//! What the table holds is the signature, which is where an arity disagreeing
//! with the lowering used to hide. `map`, `reduce`, `reduceRight`, `find`,
//! `findLast`, `flat` and `flatMap` are absent because their result type comes
//! from a callback or from a literal depth, so they have to be typed after what
//! decides them rather than from a table. `splice` and `toSpliced` are absent
//! for a different reason: their first two parameters are numbers and the rest
//! are elements, which one line here cannot say.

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

        // `at` and `a[i]` are not the same read: a negative index counts from
        // the end here, and the answer is `T | undefined` because the bounds
        // are checked rather than left to the payload.
        fn at(Num) -> (Opt<Elem>) = Lower::Custom(crate::build::lower::array::method);

        fn indexOf(Elem) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn lastIndexOf(Elem) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn includes(Elem) -> Bool = Lower::Custom(crate::build::lower::array::method);

        opt0 join(Str) -> Str = Lower::Custom(crate::build::lower::array::method);
        opt0 slice(Num, Num) -> Self = Lower::Custom(crate::build::lower::array::method);
        fn concat(Self) -> Self = Lower::Custom(crate::build::lower::array::method);
        fn reverse() -> Self = Lower::Custom(crate::build::lower::array::method);
        fn fill(Elem) -> Self = Lower::Custom(crate::build::lower::array::method);

        // ES2023's change-by-copy four. Each is the copy the name promises
        // plus the operation beside it, so `sort` and `toSorted` are one
        // lowering apart and cannot disagree about the ordering.
        fn toReversed() -> Self = Lower::Custom(crate::build::lower::array::method);
        opt0 toSorted((Fn(Elem, Elem) -> Num)) -> Self =
            Lower::Custom(crate::build::lower::array::method);
        // The one index in this surface that raises rather than clamping, which
        // is what node does: `[1, 2, 3].with(5, 9)` is a `RangeError`.
        fn with(Num, Elem) -> Self = Lower::Custom(crate::build::lower::array::method);

        opt1 copyWithin(Num, Num, Num) -> Self =
            Lower::Custom(crate::build::lower::array::method);

        // `values` hands the payload itself to the iterator rather than a copy
        // of it, which is both cheaper and what node does: an array pushed to
        // while one is open yields what was pushed.
        fn values() -> (Iter<Elem>) = Lower::Custom(crate::build::lower::array::method);
        fn keys() -> (Iter<Num>) = Lower::Custom(crate::build::lower::array::method);
        fn entries() -> (Iter<(Tuple<Num, Elem>)>) =
            Lower::Custom(crate::build::lower::array::method);

        fn forEach((Fn(Elem, Num) -> Void)) -> Void = Lower::Custom(crate::build::lower::array::method);
        fn filter((Fn(Elem, Num) -> Bool)) -> Self = Lower::Custom(crate::build::lower::array::method);
        fn findIndex((Fn(Elem, Num) -> Bool)) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn findLastIndex((Fn(Elem, Num) -> Bool)) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn some((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
        fn every((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
        opt0 sort((Fn(Elem, Elem) -> Num)) -> Self = Lower::Custom(crate::build::lower::array::method);
    }
}
