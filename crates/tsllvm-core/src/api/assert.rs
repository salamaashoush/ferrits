//! `node:assert`.
//!
//! Every member here compares two values and throws where they differ, and the
//! comparison is emitted where the call is: the types are known there, so a
//! `strictEqual` on two numbers is one `fcmp` and a `deepStrictEqual` on a
//! shape is that shape's fields in order, with nothing at run time asking a
//! value what it is. `src/build/lower/assert.rs` is the walk and
//! `JSON.stringify` is the precedent for it.
//!
//! The second argument of `throws` is `_` for the reason `Opts` is `unknown`
//! elsewhere: node overloads the position between an error matcher and the
//! message, so what is written there is a question for the lowering, which has
//! the expression in front of it and refuses a form it cannot build by name.

use super::*;

pub(super) fn comparison(r: &mut dyn Ret) -> Result<Ty, String> {
    if r.args().iter().take(2).any(|ty| ty.is_opt() || matches!(ty.inner(), Ty::Unknown | Ty::Sum(_))) {
        for ty in r.args().iter().take(2) {
            if !r.compatible(ty, &Ty::Unknown) {
                return Err(format!("comparison cannot represent `{ty}` as unknown"));
            }
        }
    }
    Ok(Ty::Void)
}

members! {
    "assert" {
        // `ok(value)` is `assert(value)`, and node's message quotes the source
        // of the call. That is a compile-time constant here, which is the one
        // place this can be more exact than an engine reading its own stack.
        opt1 ok(_, Str) -> Void = Lower::Custom(crate::build::lower::assert::truthy);
        opt0 fail(Str) -> Never = Lower::Custom(crate::build::lower::assert::fail);
        fn ifError(_) -> Void = Lower::Custom(crate::build::lower::assert::if_error);

        // `==` and `===` are two operators rather than one with a flag, so
        // each pair is its own lowering arm and the loose one refuses a pair
        // of types JavaScript's coercion would decide at run time.
        opt2 equal(_, _, Str) -> Void from comparison = Lower::Custom(crate::build::lower::assert::compare);
        opt2 notEqual(_, _, Str) -> Void from comparison = Lower::Custom(crate::build::lower::assert::compare);
        opt2 strictEqual(_, _, Str) -> Void from comparison = Lower::Custom(crate::build::lower::assert::compare);
        opt2 notStrictEqual(_, _, Str) -> Void from comparison = Lower::Custom(crate::build::lower::assert::compare);

        // One walk with a flag and a sense. `util.isDeepStrictEqual` is the
        // same walk answering a boolean instead of throwing, and it is the
        // same function on purpose: the list of what counts as equal lived in
        // two places once, in `crypto`, and the two disagreed.
        opt2 deepEqual(_, _, Str) -> Void = Lower::Custom(crate::build::lower::assert::deep);
        opt2 notDeepEqual(_, _, Str) -> Void = Lower::Custom(crate::build::lower::assert::deep);
        opt2 deepStrictEqual(_, _, Str) -> Void = Lower::Custom(crate::build::lower::assert::deep);
        opt2 notDeepStrictEqual(_, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::deep);
        opt2 partialDeepStrictEqual(_, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::deep);

        opt2 r#match(Str, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::matches);
        opt2 doesNotMatch(Str, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::matches);

        opt1 throws((Fn() -> Void), _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::throws);
        opt1 doesNotThrow((Fn() -> Void), _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::throws);
        opt1 rejects(_, _, Str) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::assert::rejects);
        opt1 doesNotReject(_, _, Str) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::assert::rejects);

        // Node's own `AssertionError`, which a failure here is one of: the
        // throw goes through `tsi_throw_named`, so what a program catches is
        // an `Error` whose `name` is `AssertionError` and whose `message` is
        // node's. Constructing one, and reading `actual`, `expected`,
        // `operator` and `code` off one, are what is missing, and both want
        // the class to be a value.
        prop AssertionError() -> _ = Lower::Refused(
            "a failed assertion throws an `Error` named `AssertionError`; the class \
             itself is not a value here, so `actual`, `expected` and `operator` are \
             not on it. `e.name` and `e.message` are",
        );
        prop Assert() -> _ = Lower::Refused(
            "`Assert` is the constructor behind `assert.strict`, and a class is not \
             a value here. `assert.strict.equal(a, b)` reaches the same surface",
        );
        prop strict() -> _ = Lower::Refused(
            "`assert.strict` is a namespace here rather than a value: write \
             `assert.strict.equal(a, b)`, which is the same surface",
        );
    }

    // The same nineteen names with the loose four made strict, which is what
    // node's `assert.strict` is. `namespace_of` walks the chain, so nothing
    // registers this: it is reached by being named.
    "assert.strict" {
        opt1 ok(_, Str) -> Void = Lower::Custom(crate::build::lower::assert::truthy);
        opt0 fail(Str) -> Never = Lower::Custom(crate::build::lower::assert::fail);
        fn ifError(_) -> Void = Lower::Custom(crate::build::lower::assert::if_error);
        opt2 equal(_, _, Str) -> Void from comparison = Lower::Custom(crate::build::lower::assert::compare);
        opt2 notEqual(_, _, Str) -> Void from comparison = Lower::Custom(crate::build::lower::assert::compare);
        opt2 strictEqual(_, _, Str) -> Void from comparison = Lower::Custom(crate::build::lower::assert::compare);
        opt2 notStrictEqual(_, _, Str) -> Void from comparison =
            Lower::Custom(crate::build::lower::assert::compare);
        opt2 deepEqual(_, _, Str) -> Void = Lower::Custom(crate::build::lower::assert::deep);
        opt2 notDeepEqual(_, _, Str) -> Void = Lower::Custom(crate::build::lower::assert::deep);
        opt2 deepStrictEqual(_, _, Str) -> Void = Lower::Custom(crate::build::lower::assert::deep);
        opt2 notDeepStrictEqual(_, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::deep);
        opt2 partialDeepStrictEqual(_, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::deep);
        opt2 r#match(Str, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::matches);
        opt2 doesNotMatch(Str, _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::matches);
        opt1 throws((Fn() -> Void), _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::throws);
        opt1 doesNotThrow((Fn() -> Void), _, Str) -> Void =
            Lower::Custom(crate::build::lower::assert::throws);
        opt1 rejects(_, _, Str) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::assert::rejects);
        opt1 doesNotReject(_, _, Str) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::assert::rejects);
    }
}
