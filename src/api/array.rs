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
    // The one static declared here. `from`, `of` and `isArray` are not: each
    // accepts every type there is or answers one the receiver cannot describe,
    // so all three are written into `infer` and `build` by hand, which
    // `src/infer/call.rs` says where it does it.
    //
    // `fromAsync` is ES2026 and is a promise of an array built by draining an
    // async iterable. `for await` is built, so what this needs is the drain as
    // a state machine of its own rather than anything new about iteration.
    "Array" {
        opt1 fromAsync(_, _) -> _ = Lower::Todo;
    }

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
        fn filter((Fn(Elem, Num) -> Bool)) -> _ from filter_ty =
            Lower::Custom(crate::build::lower::array::method);
        fn findIndex((Fn(Elem, Num) -> Bool)) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn findLastIndex((Fn(Elem, Num) -> Bool)) -> Num = Lower::Custom(crate::build::lower::array::method);
        fn some((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
        fn every((Fn(Elem, Num) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
        opt0 sort((Fn(Elem, Elem) -> Num)) -> Self = Lower::Custom(crate::build::lower::array::method);
    
        // `join` with a comma, which is what both of these are. The second
        // takes a locale as well, and there is no locale data here.
        fn toString() -> Str = Lower::Todo;
        opt0 toLocaleString(Str, Opts) -> Str = Lower::Refused(
            "it formats each element for a locale, and there is no locale data here; `join` \
             is the same walk without that claim"
        );
}
}

/// `xs.filter(p)`, which is the receiver's own type unless `p` says otherwise.
///
/// A callback declaring `v is T` proves `T` of every element it kept, which is
/// what `tsc` answers and what makes `xs.filter(isStr)` a `string[]` rather
/// than the `(string | number)[]` it was called on. Rejecting that program is a
/// bug in the same way accepting one `tsc` rejects is.
///
/// Only where the proved type is a member of what the array holds. A predicate
/// about something else entirely is not a narrowing of this array, and
/// answering an array of it would be a lie about what the payload contains.
fn filter_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let recv = r.recv().clone();
    let Ty::Array(elem) = recv.inner() else { return Ok(recv) };
    let Some(proved) = r.proves(0) else { return Ok(recv) };
    // Only where the elements are tagged. A class hierarchy is not: a
    // `Derived` sits in a `Base` slot unchanged, so narrowing the array's type
    // would say the payload is something the release reads differently while
    // nothing about the bytes moved.
    let tagged = matches!(elem.inner(), Ty::Sum(_) | Ty::Unknown);
    if !tagged || proved == **elem {
        return Ok(recv);
    }
    Ok(Ty::Array(Box::new(proved)))
}
