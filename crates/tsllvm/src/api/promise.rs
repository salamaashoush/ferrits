//! `Promise`, both halves.
//!
//! The statics answer a promise whose type comes from what they were handed,
//! which no signature here can spell: "a promise of the element type of the
//! array in argument zero" is not a type, it is a function of one. Each names
//! that function with `from`, and the arity is still the table's.

use super::*;

members! {
    "Promise" {
        fn all(_) -> _ from all_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn race(_) -> _ from race_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn any(_) -> _ from any_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn allSettled(_) -> _ from all_settled_ty = Lower::Custom(crate::build::lower::promise::statik);
        // `opt0`, because `Promise.resolve()` is `Promise<void>` and is how a
        // turn is yielded without a value. The lowering has always handled the
        // empty case; the table said one argument was required, so the only
        // way to write it was `Promise.resolve(0)`.
        opt0 resolve(_) -> _ from resolve_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn reject(_) -> _ from reject_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn withResolvers() -> _ from with_resolvers_ty = Lower::Custom(crate::build::lower::promise::statik);
        // ES2025, and the one addition that is a wrapper rather than a new
        // shape: it runs its callback now and catches a synchronous throw.
        //
        // `rest` because the arguments after the callback are handed to it,
        // and a parameter list cannot say "whatever that function takes".
        rest try(_) -> _ from try_ty = Lower::Custom(crate::build::lower::promise::statik);
    }

    "Promise.prototype" {
        fn then(Str) -> Str = Lower::Custom(crate::build::lower::promise::reaction);
        fn catch(Str) -> Str = Lower::Custom(crate::build::lower::promise::reaction);
        fn finally(Str) -> Str = Lower::Custom(crate::build::lower::promise::reaction);
    }
}

/// What `Promise.try(f)` answers, which is what `f` answers wrapped once.
///
/// Once and not twice: a callback that already answers a promise has its own
/// returned, which is what makes `Promise.try(async () => 5)` a
/// `Promise<number>` rather than a promise of a promise. That is also the
/// behaviour, not just the type: an `async` callback that throws rejects its
/// own promise rather than throwing synchronously, and that promise is the
/// answer.
fn try_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(first) = r.args().first() else {
        return Err("`Promise.try` needs a function".into());
    };
    let Ty::Fn(f) = first.inner() else {
        return Err(format!("`Promise.try` takes a function, not a `{first}`"));
    };
    Ok(match f.ret.inner() {
        Ty::Promise(_) => f.ret.clone(),
        other => Ty::Promise(Box::new(other.clone())),
    })
}

/// The value an array of promises holds, or the message saying the argument
/// was not one. `Promise.all([p, q])` and `Promise.all([1, 2])` are both
/// legal, the second being an array of values already settled.
fn element(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    let Some(t) = r.args().first() else {
        return Err(format!("`Promise.{what}` needs an array of promises"));
    };
    let Ty::Array(inner) = t.inner() else {
        return Err(format!("`Promise.{what}` needs an array of promises"));
    };
    Ok(match inner.inner() {
        Ty::Promise(v) => (**v).clone(),
        other => other.clone(),
    })
}

fn all_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let e = element(r, "all")?;
    Ok(Ty::Promise(Box::new(Ty::Array(Box::new(e)))))
}

fn race_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(element(r, "race")?)))
}

fn any_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    // It rejects with an `AggregateError`, so a program that declares an
    // `Error` of its own has nothing for one to extend.
    if !r.has_class("AggregateError") {
        return Err("`Promise.any` rejects with an `AggregateError`, and this program declares \
                    an `Error` of its own, so there is no `Error` to extend"
            .into());
    }
    Ok(Ty::Promise(Box::new(element(r, "any")?)))
}

fn all_settled_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let e = element(r, "allSettled")?;
    let u = r.settled_union(e);
    Ok(Ty::Promise(Box::new(Ty::Array(Box::new(u)))))
}

fn resolve_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(r.args().first().cloned().unwrap_or(Ty::Void))))
}

/// Nothing ever comes back out of a rejection, so there is no value type to
/// name. `never` is assignable to whatever the context wanted.
fn reject_ty(_: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(Ty::Never)))
}

fn with_resolvers_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(t) = r.type_args().first().cloned() else {
        return Err("`Promise.withResolvers` needs its value type written out, as in \
                    `Promise.withResolvers<number>()`: there is no argument to infer it from"
            .into());
    };
    use crate::infer::Field;
    use crate::ty::{FnTy, Repr};
    let resolve = Ty::Fn(Box::new(FnTy::new(vec![t.clone()], Ty::Void)));
    let reject = Ty::Fn(Box::new(FnTy::new(vec![Ty::Class("Error".into())], Ty::Void)));
    let fields = vec![
        Field { name: "promise".into(), ty: Ty::Promise(Box::new(t)), repr: Repr::F64 },
        Field { name: "reject".into(), ty: reject, repr: Repr::F64 },
        Field { name: "resolve".into(), ty: resolve, repr: Repr::F64 },
    ];
    Ok(Ty::Shape(r.intern_shape(fields)))
}
