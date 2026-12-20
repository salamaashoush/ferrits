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

use std::sync::Arc;
use super::*;

/// The members of `Array.prototype` the table leaves out, for the reasons
/// above. They are still names an array has, and `name in list` asks about
/// the object rather than about what this compiler lowers.
pub const UNTABLED: &[&str] =
    &["find", "findLast", "flat", "flatMap", "map", "reduce", "reduceRight", "splice", "toSpliced"];

mod tabled {
    use std::sync::Arc;
    use super::super::*;
    use super::{filter_ty, from_async_ty};

    members! {
        // The one static declared here. `from`, `of` and `isArray` are not: each
        // accepts every type there is or answers one the receiver cannot describe,
        // so all three are written into `infer` and `build` by hand, which
        // `src/infer/call.rs` says where it does it.
        //
        // `fromAsync` is ES2026 and is a promise of an array built by draining an
        // async iterable. The drain is a coroutine of its own rather than code in
        // the caller: the member answers a promise from synchronous code, so
        // inlining the `for await` would move every wait into the caller's turn.
        "Array" {
            fn isArray(Unknown) -> Bool = Lower::Args(crate::build::lower::array::is_array);
            opt1 fromAsync(_, _) -> _ from from_async_ty =
                Lower::Custom(crate::build::lower::array::from_async);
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

            // Each takes where to start as well: counted from the end where it is
            // negative, and for `lastIndexOf` the last index looked at.
            opt1 indexOf(Elem, Num) -> Num = Lower::Custom(crate::build::lower::array::method);
            opt1 lastIndexOf(Elem, Num) -> Num = Lower::Custom(crate::build::lower::array::method);
            opt1 includes(Elem, Num) -> Bool = Lower::Custom(crate::build::lower::array::method);

            opt0 join(Str) -> Str = Lower::Custom(crate::build::lower::array::method);
            // Either end may be written as `undefined`, which is the end left
            // off: `xs.slice(at, end < 0 ? undefined : end)`.
            opt0 slice((Opt<Num>), (Opt<Num>)) -> Self = Lower::Custom(crate::build::lower::array::method);
            rest concat(Self) -> Self = Lower::Custom(crate::build::lower::array::method);
            fn reverse() -> Self = Lower::Custom(crate::build::lower::array::method);
            opt1 fill(Elem, (Opt<Num>), (Opt<Num>)) -> Self = Lower::Custom(crate::build::lower::array::method);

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

            fn forEach((Fn(Elem, Num, Self) -> Void)) -> Void = Lower::Custom(crate::build::lower::array::method);
            fn filter((Fn(Elem, Num, Self) -> Bool)) -> _ from filter_ty =
                Lower::Custom(crate::build::lower::array::method);
            fn findIndex((Fn(Elem, Num, Self) -> Bool)) -> Num = Lower::Custom(crate::build::lower::array::method);
            fn findLastIndex((Fn(Elem, Num, Self) -> Bool)) -> Num = Lower::Custom(crate::build::lower::array::method);
            fn some((Fn(Elem, Num, Self) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
            fn every((Fn(Elem, Num, Self) -> Bool)) -> Bool = Lower::Custom(crate::build::lower::array::method);
            opt0 sort((Fn(Elem, Elem) -> Num)) -> Self = Lower::Custom(crate::build::lower::array::method);

            // `join` with a comma, which is what both of these are. The second
            // calls `toLocaleString` on each element, so what it answers depends on
            // the element type.
            fn toString() -> Str value crate::build::lower::array::proto_to_string_value =
                Lower::Custom(crate::build::lower::array::method);
            opt0 toLocaleString(_, Opts) -> Str = Lower::Custom(crate::build::lower::array::method);
        }
    }
}

const ITERATOR_MEMBER: Member = Member {
    surface: "Array.prototype",
    name: "@@iterator",
    params: |_: &Ty| vec![],
    ret: |r: &Ty| {
        if matches!(r, Ty::Void) {
            Ty::Iter(Arc::new(Ty::Unknown))
        } else {
            Ty::Iter(Arc::new(elem_of(r)))
        }
    },
    return_inferred: false,
    min: 0,
    is_variadic: false,
    is_rest: false,
    is_property: false,
    is_setter: false,
    ret_from: None,
    params_from: None,
    tuple_args: &[],
    bag: None,
    lower: Lower::Custom(crate::build::lower::array::method),
    value: Some(crate::build::lower::array::proto_values_value),
};

const fn copy_member(m: &Member) -> Member {
    Member {
        surface: m.surface,
        name: m.name,
        params: m.params,
        ret: m.ret,
        return_inferred: m.return_inferred,
        min: m.min,
        is_variadic: m.is_variadic,
        is_rest: m.is_rest,
        is_property: m.is_property,
        is_setter: m.is_setter,
        ret_from: m.ret_from,
        params_from: m.params_from,
        tuple_args: m.tuple_args,
        bag: m.bag,
        lower: m.lower,
        value: m.value,
    }
}

const ALL_LEN: usize = tabled::MEMBERS.len() + 1;
const ALL: [Member; ALL_LEN] = {
    let mut out = [const { copy_member(&ITERATOR_MEMBER) }; ALL_LEN];
    let mut i = 0;
    while i < tabled::MEMBERS.len() {
        out[i] = copy_member(&tabled::MEMBERS[i]);
        i += 1;
    }
    out[tabled::MEMBERS.len()] = copy_member(&ITERATOR_MEMBER);
    out
};

pub static MEMBERS: &[Member] = &ALL;
pub static SURFACES: &[&str] = tabled::SURFACES;

/// `Array.fromAsync(src)`, and `Array.fromAsync(src, map)`.
///
/// Every step is awaited, so what a source of promises drains to is what they
/// settle with: `Promise<T>[]` and `AsyncGenerator<T>` both answer `T[]`. A
/// mapper decides the element instead, and its own result is awaited on the
/// same rule, which is what makes an `async` mapper answer `U[]` rather than
/// `Promise<U>[]`.
///
/// The five async sources are the ones `for await` already walks, which is one
/// list in `Builder::async_steps` rather than one per consumer: a stream, a
/// readline interface, a `Readable` and a directory collect the same way an
/// async generator does.
fn from_async_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let Some(src) = args.first() else {
        return Err("`Array.fromAsync` needs a source to drain".into());
    };
    let stepped = match src.inner() {
        Ty::AsyncGen(t) | Ty::ReadableStream(t) | Ty::Array(t) => settled(t),
        Ty::Readline => Ty::Str,
        Ty::Dir => Ty::Dirent,
        other => {
            return Err(format!(
                "`Array.fromAsync` drains an async source or an array, and `{other}` is \
                 neither"
            ));
        }
    };
    let elem = match args.get(1) {
        None => stepped,
        Some(m) => match m.inner() {
            Ty::Fn(f) => settled(&f.ret),
            other => {
                return Err(format!(
                    "`Array.fromAsync`'s second argument maps each value, and `{other}` is not \
                     a function"
                ));
            }
        },
    };
    Ok(Ty::Promise(Arc::new(Ty::Array(Arc::new(elem)))))
}

/// What awaiting a value of this type answers with.
fn settled(t: &Ty) -> Ty {
    match t.inner() {
        Ty::Promise(v) => (**v).clone(),
        _ => t.clone(),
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
    //
    // A discriminated union is: each element's header says which layout it is,
    // so an array of some of its members is the same payload read as fewer of
    // them, which is what `shapes.filter(isTall)` has to be for `s.h` to be
    // read off what it answers.
    let tagged = matches!(elem.inner(), Ty::Sum(_) | Ty::Unknown | Ty::Union(_));
    // A pointer that may be absent is the same word as one that is not, so
    // an array of the one is an array of the other once the absent are gone.
    let present = elem.is_opt() && proved == *elem.inner() && crate::own::table::runtime_counts(&proved);
    // Never widen an element type to `unknown`/`any` from an uninstantiated
    // generic predicate (e.g. `Predicate.isNotUndefined` before instantiation).
    if matches!(proved.inner(), Ty::Unknown | Ty::Any) || !(tagged || present) || proved == **elem {
        return Ok(recv);
    }
    Ok(Ty::Array(Arc::new(proved)))
}
