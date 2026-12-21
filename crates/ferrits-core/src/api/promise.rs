//! `Promise`, both halves.
//!
//! The statics answer a promise whose type comes from what they were handed,
//! which no signature here can spell: "a promise of the element type of the
//! array in argument zero" is not a type, it is a function of one. Each names
//! that function with `from`, and the arity is still the table's.

use std::sync::Arc;
use super::*;

members! {
    "Promise" {
        fn all(_) -> _ tuples [0] from all_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn race(_) -> _ from race_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn any(_) -> _ from any_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn allSettled(_) -> _ from all_settled_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn allKeyed(_) -> _ from all_keyed_ty = Lower::Custom(crate::build::lower::promise::statik);
        fn allSettledKeyed(_) -> _ from all_settled_keyed_ty = Lower::Custom(crate::build::lower::promise::statik);
        // `opt0`, because `Promise.resolve()` is `Promise<void>` and is how a
        // turn is yielded without a value. The lowering has always handled the
        // empty case; the table said one argument was required, so the only
        // way to write it was `Promise.resolve(0)`.
        opt0 resolve(_) -> _ hint resolve_params from resolve_ty = Lower::Custom(crate::build::lower::promise::statik);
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
        // The second callback is the one a rejection reaches.
        opt1 then(Str, Str) -> Str = Lower::Custom(crate::build::lower::promise::reaction);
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
        other => Ty::Promise(Arc::new(other.clone())),
    })
}

/// The value an iterable of promises holds, or the message saying the
/// argument was not one. `Promise.all([p, q])` and `Promise.all([1, 2])` are
/// both legal, the second being an array of values already settled, and so is
/// `Promise.all(set)`: the standard takes any iterable.
fn element(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    let Some(t) = r.args().first() else {
        return Err(format!("`Promise.{what}` needs an iterable of promises"));
    };
    let (Ty::Array(inner) | Ty::Set(inner) | Ty::Iter(inner) | Ty::Gen(inner, ..)) = t.inner() else {
        return Err(format!("`Promise.{what}` needs an iterable of promises"));
    };
    Ok(match inner.inner() {
        Ty::Promise(v) => (**v).clone(),
        other => other.clone(),
    })
}

fn all_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    if let Some(Ty::Tuple(items)) = r.args().first().map(Ty::inner) {
        let mut values = crate::ty::TupleTy::default();
        for (index, item) in items.iter().enumerate() {
            let value = match item.inner() { Ty::Promise(value) => (**value).clone(), _ => item.clone() };
            let promise = Ty::Promise(Arc::new(value.clone()));
            if !r.compatible(&promise, &Ty::Promise(Arc::new(Ty::Unknown))) {
                return Err(format!("`Promise.all` cannot retain a `{value}` result"));
            }
            values.push(if value == Ty::Void { Ty::Undef } else { value }, items.is_optional(index));
        }
        return Ok(Ty::Promise(Arc::new(Ty::Tuple(values))));
    }
    let e = element(r, "all")?;
    let e = settled_union(r, e);
    Ok(Ty::Promise(Arc::new(Ty::Array(Arc::new(e)))))
}

/// An element that is a promise of some members and a value of others,
/// `string | Promise<string>`, as each settles: what a promise fulfils with
/// and every other member as it is. Each promise's value is converted into
/// that union as it settles, which is the view registered for it.
fn settled_union(r: &mut dyn Ret, element: Ty) -> Ty {
    let Some(members) = r.tagged_members(element.inner()) else { return element };
    if !members.iter().any(|m| matches!(m, Ty::Promise(_))) {
        return element;
    }
    let mut settled: Vec<Ty> = Vec::new();
    for m in &members {
        let value = match m {
            Ty::Promise(v) => (**v).clone(),
            other => other.clone(),
        };
        for v in r.tagged_members(&value).unwrap_or_else(|| vec![value.clone()]) {
            if !settled.contains(&v) {
                settled.push(v);
            }
        }
    }
    let out = if settled.len() == 1 { settled.pop().expect("one member") } else { r.intern_sum(settled) };
    for m in &members {
        let value = match m {
            Ty::Promise(v) => (**v).clone(),
            other => other.clone(),
        };
        r.compatible(&Ty::Promise(Arc::new(value)), &Ty::Promise(Arc::new(out.clone())));
    }
    out
}

fn race_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(element(r, "race")?)))
}

fn any_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    // It rejects with an `AggregateError`, so a program that declares an
    // `Error` of its own has nothing for one to extend.
    if !r.has_class("AggregateError") {
        return Err("`Promise.any` rejects with an `AggregateError`, and this program declares \
                    an `Error` of its own, so there is no `Error` to extend"
            .into());
    }
    // Each reason is read out of an `unknown` into the `errors` it collects.
    r.compatible(&Ty::Class("Error".into()), &Ty::Unknown);
    Ok(Ty::Promise(Arc::new(element(r, "any")?)))
}

fn all_settled_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    r.compatible(&Ty::Class("Error".into()), &Ty::Unknown);
    let e = element(r, "allSettled")?;
    let u = r.settled_union(e);
    Ok(Ty::Promise(Arc::new(Ty::Array(Arc::new(u)))))
}

/// Unwrap one keyed entry's value type: a `Promise<T>` yields `T`, a union
/// containing promises settles each member, and any other value yields itself.
/// `void` becomes `undefined`, matching `Promise.all` on tuples and Bun's
/// `Promise.allKeyed({ v: Promise.resolve() })`.
fn keyed_value(r: &mut dyn Ret, ty: &Ty, what: &str) -> Result<Ty, String> {
    let raw = match ty.inner() {
        Ty::Promise(v) => {
            let v = (**v).clone();
            if ty.is_opt() { v.opt() } else { v }
        }
        Ty::Sum(_) => settled_union(r, ty.clone()),
        _ => ty.clone(),
    };
    let val = if raw == Ty::Void { Ty::Undef } else { raw };
    let promise = Ty::Promise(Arc::new(val.clone()));
    if !r.compatible(&promise, &Ty::Promise(Arc::new(Ty::Unknown))) {
        return Err(format!("`Promise.{what}` cannot retain a `{val}` result"));
    }
    // Non-promise values are wrapped via `resolved_promise(..., Promise<Unknown>)`,
    // and union members may be individually converted to `Unknown`.
    let held = ty.inner().clone();
    for m in r.tagged_members(&held).unwrap_or_else(|| vec![ty.clone()]) {
        match m.inner() {
            Ty::Promise(_) => {
                let _ = r.compatible(&m, &Ty::Promise(Arc::new(Ty::Unknown)));
            }
            _ => {
                let _ = r.compatible(&m, &Ty::Unknown);
            }
        }
    }
    let _ = r.compatible(&val, &Ty::Unknown);
    Ok(val)
}

/// `Promise.allKeyed(obj)` (TC39 `proposal-await-dictionary`, shipped in Bun 1.5):
/// resolves to a null-prototype object mapping each own enumerable key in `obj`
/// to its awaited value, preserving key order.
fn all_keyed_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(arg) = r.args().first().cloned() else {
        return Err("`Promise.allKeyed` needs an object".into());
    };
    use crate::infer::Field;
    use crate::ty::Repr;
    match arg.inner().clone() {
        Ty::Shape(shape) => {
            let keys = r.keys_of(shape);
            let fields = r.fields_of(shape);
            let mut out_fields = Vec::with_capacity(keys.len());
            for key in &keys {
                let Some(f) = fields.iter().find(|f| f.name == *key) else { continue };
                let val = keyed_value(r, &f.ty, "allKeyed")?;
                out_fields.push(Field {
                    optional: f.optional,
                    name: f.name.clone(),
                    ty: val,
                    repr: Repr::F64,
                });
            }
            let out_shape = r.intern_row(out_fields);
            Ok(Ty::Promise(Arc::new(Ty::Shape(out_shape))))
        }
        Ty::Dict(val_ty) => {
            let val = keyed_value(r, &val_ty, "allKeyed")?;
            Ok(Ty::Promise(Arc::new(Ty::Dict(Arc::new(val)))))
        }
        other => Err(format!("`Promise.allKeyed` takes an object, not a `{}`", r.show(&other))),
    }
}

/// `Promise.allSettledKeyed(obj)` (TC39 `proposal-await-dictionary`, shipped in Bun 1.5):
/// resolves to a null-prototype object mapping each own enumerable key in `obj`
/// to its `{ status: "fulfilled", value } | { status: "rejected", reason }` outcome.
fn all_settled_keyed_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    r.compatible(&Ty::Class("Error".into()), &Ty::Unknown);
    let Some(arg) = r.args().first().cloned() else {
        return Err("`Promise.allSettledKeyed` needs an object".into());
    };
    use crate::infer::Field;
    use crate::ty::Repr;
    match arg.inner().clone() {
        Ty::Shape(shape) => {
            let keys = r.keys_of(shape);
            let fields = r.fields_of(shape);
            let mut out_fields = Vec::with_capacity(keys.len());
            for key in &keys {
                let Some(f) = fields.iter().find(|f| f.name == *key) else { continue };
                let val = keyed_value(r, &f.ty, "allSettledKeyed")?;
                let outcome = r.settled_union(val);
                out_fields.push(Field {
                    optional: f.optional,
                    name: f.name.clone(),
                    ty: outcome,
                    repr: Repr::F64,
                });
            }
            let out_shape = r.intern_row(out_fields);
            Ok(Ty::Promise(Arc::new(Ty::Shape(out_shape))))
        }
        Ty::Dict(val_ty) => {
            let val = keyed_value(r, &val_ty, "allSettledKeyed")?;
            let outcome = r.settled_union(val);
            Ok(Ty::Promise(Arc::new(Ty::Dict(Arc::new(outcome)))))
        }
        other => Err(format!("`Promise.allSettledKeyed` takes an object, not a `{}`", r.show(&other))),
    }
}

/// `Promise.resolve<T>(x)` types `x` against the `T` written, which is what
/// keeps a literal a member of the literal union rather than a `string`. With
/// none written, `T` is what the call is wanted as, which is `tsc` inferring
/// it from the return type: `return Promise.resolve({ done: true })` in a
/// function answering `Promise<IteratorResult<T>>`.
fn resolve_params(_: &[Ty], type_args: &[Ty], wanted: Option<&Ty>) -> Vec<Ty> {
    type_args.first().cloned().or_else(|| wanted_value(wanted)).into_iter().collect()
}

/// What a promise the call is wanted as settles with, where that says
/// something: an `unknown` or `any` one constrains nothing.
fn wanted_value(wanted: Option<&Ty>) -> Option<Ty> {
    match wanted?.inner() {
        Ty::Promise(v) if !matches!(v.inner(), Ty::Unknown | Ty::Void) => Some((**v).clone()),
        _ => None,
    }
}

fn resolve_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    // The `T` written is the answer, and the value still has to be one.
    if let Some(t) = r.type_args().first().cloned() {
        if let Some(given) = r.args().first().cloned()
            && !r.compatible(&given, &t)
        {
            return Err(format!("`Promise.resolve<{t}>` was given a `{given}`"));
        }
        return Ok(Ty::Promise(Arc::new(t)));
    }
    let given = r.args().first().cloned().unwrap_or(Ty::Void);
    // The `T` the call is wanted as, where the value is one: the argument was
    // typed against it, so a literal in it kept the member it is.
    if let Some(t) = wanted_value(r.wanted().as_ref())
        && !matches!(given.inner(), Ty::Promise(_))
        && r.compatible(&given, &t)
    {
        // The promise is made of the value as it was typed, and read as the
        // wider one through the view that converts what it settles with.
        let answer = Ty::Promise(Arc::new(t));
        r.compatible(&Ty::Promise(Arc::new(given)), &answer);
        return Ok(answer);
    }
    let answer = Ty::Promise(Arc::new(awaited(r, &given)));
    // Each member is handed over as the promise it is or as one made of it,
    // and read as the answer through the view that converts what it settles
    // with.
    let held = given.inner().clone();
    for m in r.tagged_members(&held).unwrap_or_else(|| vec![held]) {
        let promise = match m { Ty::Promise(_) => m, other => Ty::Promise(Arc::new(other)) };
        r.compatible(&promise, &answer);
    }
    Ok(answer)
}

/// What a value settles a promise with, which for a promise is what that one
/// settles with: `Promise.resolve(p)` is `p`, and of a `string | Promise<string>`
/// it is a promise of a `string`.
fn awaited(r: &mut dyn Ret, t: &Ty) -> Ty {
    match t.inner() {
        Ty::Promise(v) => {
            let v = (**v).clone();
            if t.is_opt() { v.opt() } else { v }
        }
        held @ Ty::Sum(_) => {
            let Some(members) = r.tagged_members(held) else { return t.clone() };
            if !members.iter().any(|m| matches!(m, Ty::Promise(_))) {
                return t.clone();
            }
            let mut settled: Vec<Ty> = Vec::new();
            for m in members {
                let v = match m { Ty::Promise(v) => (*v).clone(), other => other };
                if !settled.contains(&v) {
                    settled.push(v);
                }
            }
            let one = if settled.len() == 1 { settled.pop().expect("one") } else { r.intern_sum(settled) };
            if t.is_opt() { one.opt() } else { one }
        }
        _ => t.clone(),
    }
}

/// Nothing ever comes back out of a rejection, so there is no value type to
/// name. `never` is assignable to whatever the context wanted.
/// A promise that never fulfils, unless the call names what it would have
/// fulfilled with: `Promise.reject<Box>(e)` is a `Promise<Box>`, which is
/// what a function declared to answer one returns.
fn reject_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    // The reason reaches a handler through an `unknown`, whatever it is.
    if let Some(reason) = r.args().first().cloned() {
        r.compatible(&reason, &Ty::Unknown);
    }
    let value = r.type_args().first().cloned().unwrap_or(Ty::Never);
    Ok(Ty::Promise(Arc::new(value)))
}

fn with_resolvers_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(t) = r.type_args().first().cloned() else {
        return Err("`Promise.withResolvers` needs its value type written out, as in \
                    `Promise.withResolvers<number>()`: there is no argument to infer it from"
            .into());
    };
    use crate::infer::Field;
    use crate::ty::{FnTy, Repr};
    let resolve = Ty::Fn(Arc::new(FnTy::new(vec![t.clone()], Ty::Void)));
    let reject = Ty::Fn(Arc::new(FnTy::new(vec![Ty::Unknown], Ty::Void)));
    let fields = vec![
        Field { optional: false, name: "promise".into(), ty: Ty::Promise(Arc::new(t)), repr: Repr::F64 },
        Field { optional: false, name: "reject".into(), ty: reject, repr: Repr::F64 },
        Field { optional: false, name: "resolve".into(), ty: resolve, repr: Repr::F64 },
    ];
    Ok(Ty::Shape(r.intern_shape(fields)))
}
