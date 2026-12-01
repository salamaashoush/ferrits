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

use std::sync::Arc;
use super::*;

/// The element of the first argument, as an iterator of it.
///
/// `Iterator.concat` and `Iterator.from` both answer in terms of what they were
/// handed rather than of a receiver, there being none, which is what a `from`
/// rule is for. An empty `concat` has no argument to read and so no element
/// type; node answers an iterator of nothing, and here that is a sentence
/// rather than a guess.
fn iter_of_elem(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(first) = r.args().first().cloned() else {
        // `Iterator.concat<number>()` is the empty iterator, and the type
        // written at the call is the only thing that says of what.
        return match r.type_args().first() {
            Some(t) => Ok(Ty::Iter(Arc::new(t.clone()))),
            None => Err("this needs an iterable, or a type argument saying what it iterates".into()),
        };
    };
    let elem = match first.inner() {
        Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) => (**e).clone(),
        other => {
            return Err(format!("`{other}` is not an iterable this compiler can concatenate"));
        }
    };
    Ok(Ty::Iter(Arc::new(elem)))
}

members! {
    // The two entry points. `from` is where a program reaches the helpers at
    // all, and `concat` is ES2026's Iterator Sequencing.
    //
    // Both answer an iterator whose element comes from the argument rather
    // than from a receiver, there being none, which is what the `from` rule
    // beside them is for.
    "Iterator" {
        rest concat(_) -> _ from iter_of_elem =
            Lower::Custom(crate::build::lower::iter::concat);
        fn from(_) -> _ from iter_of_elem =
            Lower::Custom(crate::build::lower::iter::from);
        // Joint Iteration, which is ES2027 and which node 26.8.1 does not
        // have either. What a step holds is one value per source, so the type
        // is a position per argument and no line here can say it: `tc_zip` in
        // `src/infer/call.rs` reads it off the argument as it is written, the
        // way `Array.of` and `Object.is` are read, and this is the lowering it
        // answers for.
        fn zip(_) -> _ = Lower::Custom(crate::build::lower::iter::zip);
        fn zipKeyed(_) -> _ = Lower::Custom(crate::build::lower::iter::zip);
    }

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
    
        // Later helpers than the seven above, each of which is another shape
        // of walk over the same snapshot. `chunks` and `windows` are the
        // Iterator Chunking proposal and are not in any edition yet; `includes`
        // and `join` are the array members under their own names.
        fn includes(Elem) -> Bool = Lower::Todo;
        opt0 join(Str) -> Str = Lower::Todo;
        fn chunks(Num) -> (Iter<[Elem]>) = Lower::Todo;
        fn windows(Num) -> (Iter<[Elem]>) = Lower::Todo;
}
}
