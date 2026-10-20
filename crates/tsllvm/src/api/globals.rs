//! The free functions, which are called without naming anything first.
//!
//! `String` and `Number` are here as functions rather than as the constructors
//! they also are: `String(x)` converts and `new String(x)` is a boxed object
//! nothing here builds.

use std::sync::Arc;
use super::*;

/// What `fetch` answers, and the check on what it takes.
///
/// Both parameters are `_`, and the difference from a written type is
/// load-bearing. The input is a string, a `URL` or a `Request`, or a union of
/// them, which the table cannot spell; the init is `_` rather than `Opts`
/// because `Opts` is `unknown`, so every value in the object would be checked
/// against `unknown`'s six shapes and `body: new Uint8Array(...)` is not one
/// of them: the member would refuse a body node takes. `_` says the table has
/// nothing true to say about either position, which is what this rule and the
/// lowering are for. The init's members are the lowering's business: written
/// out at the call that is where the literal is, and held in a value it is
/// what reads them off the layout.
fn fetch_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    fn input(r: &dyn Ret, t: &Ty) -> bool {
        match t {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Url | Ty::Request => true,
            Ty::Sum(_) => r.tagged_members(t).is_some_and(|ms| !ms.is_empty() && ms.iter().all(|m| input(r, m))),
            _ => false,
        }
    }
    match r.args().first().map(Ty::inner) {
        Some(t) if input(r, t) => {}
        Some(other) => {
            return Err(format!(
                "`fetch` takes a URL, a string or a `Request`, and this is a `{}`",
                r.show(other)
            ))
        }
        None => return Err("`fetch` needs something to fetch".into()),
    }
    if let Some(arg) = r.args().get(1)
        && (!matches!(arg.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Undef | Ty::Void)
            || arg.nullish().is_some_and(|n| n.null))
    {
        return Err(format!(
            "`fetch` takes its init as an object, written out as `{{ method, headers, body }}` \
             or held in a value of that shape, and this is a `{}`",
            r.show(arg)
        ));
    }
    Ok(Ty::Promise(Arc::new(Ty::Response)))
}

/// `structuredClone`, whose result is what it was given.
///
/// Which types it may be given is not decidable here: it is a walk over the
/// shapes a record reaches, which is `src/infer/ports.rs::crossable` and needs
/// the whole analysis rather than the arguments at one call. So the refusal is
/// the lowering's, and it names the field that stopped it.
fn clone_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().cloned() {
        Some(t) => {
            r.cloned(&t);
            Ok(t)
        }
        None => Err("`structuredClone` needs a value to copy".into()),
    }
}

members! {
    "" {
        opt1 parseInt(Str, Num) -> Num = Lower::Custom(crate::build::lower::globals::call);
        fn parseFloat(Str) -> Num = Lower::Custom(crate::build::lower::globals::call);
        fn isNaN(Num) -> Bool = Lower::Custom(crate::build::lower::globals::call);
        fn isFinite(Num) -> Bool = Lower::Custom(crate::build::lower::globals::call);
        fn String(_) -> Str = Lower::Custom(crate::build::lower::globals::call);
        // `_` for the same reason `String`'s is: the conversion is one arm per
        // shape and a written parameter type would refuse `Number(10n)`, which
        // node answers `10` for and `tsc` types.
        fn Number(_) -> Num = Lower::Custom(crate::build::lower::globals::call);
        // The truthiness test written as a call, which is the one conversion
        // that never allocates and never fails: every value here has a truthy
        // half and `if (x)` already asks for it.
        fn Boolean(_) -> Bool = Lower::Custom(crate::build::lower::globals::call);
        // The conversion, which refuses a number that is not an integer: there
        // is no rounding here and `BigInt(1.5)` is a `RangeError` in node. A
        // string, a boolean and a `bigint` are the other three node takes, and
        // the signature is `_` because the lowering is what decides which of
        // the four this is and refuses the rest by name.
        fn BigInt(_) -> BigInt = Lower::Custom(crate::build::lower::globals::big_int);
        // `Symbol()` and `Symbol(desc)`, which are two different symbols
        // however the description compares: the identity is the value's own
        // and nothing about the description enters it. `Have(0)` is what
        // tells `Symbol()` from `Symbol(undefined)`, whose descriptions are
        // `undefined` in both and which node still prints the same way.
        opt0 Symbol(Str) -> Symbol =
            Lower::Rt("ts_symbol_new", &[Arg::AtOr(0, Lit::Undef), Arg::Have(0)]);
        // Node answers a `Timeout` rather than a number, and so does this: a
        // number would have to be looked up in a table the loop does not keep,
        // and `clearTimeout` is what the answer is for.
        opt1 setTimeout((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        opt1 setInterval((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        // One operation under two names, which is what node's are: either
        // name clears either kind, and clearing one that has already fired is
        // a no-op rather than an error.
        // `undefined` clears nothing, which is what a handle not set yet is.
        fn clearTimeout((Opt<Timeout>)) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn clearInterval((Opt<Timeout>)) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        // The check phase, which is a queue of its own rather than a timer
        // with no delay: what the name is for is running after the poll and
        // before the next batch of timers, and a timer would be ordered
        // against every other timer in the program instead.
        //
        // The two types do not mix, which was read off node rather than
        // assumed: `clearTimeout` leaves an immediate running there and
        // `clearImmediate` leaves a timer running, so one type here would
        // accept a call that does nothing there. `tsc` separates them too.
        fn setImmediate((Fn() -> Void)) -> Immediate =
            Lower::Rt("ts_set_immediate", &[At(0)]);
        fn clearImmediate(Immediate) -> Void =
            Lower::Rt("ts_clear_immediate", &[At(0)]);
        fn queueMicrotask((Fn() -> Void)) -> Void = Lower::Custom(crate::build::lower::globals::call);

        // The HTTP client, over the request writer, response parser and pool
        // in `runtime/httpc.c`. The `init` is read where it is written, which
        // is what lets the header set be built at the call and a name this
        // does not implement be an error naming it.
        //
        // It is the one entry here that can speak either scheme, the URL
        // saying which at run time, so a program that calls it links the
        // record layer and a program that calls `http.request` does not.
        opt1 fetch(_, _) -> (Promise<Response>) from fetch_ty =
            Lower::Custom(crate::build::lower::httpc::fetch);

        // The copy a `postMessage` makes, under the name a program with no
        // threads in it calls. The second argument is node's
        // `{ transfer }`: a buffer named there is handed over rather than
        // copied, and the caller is left with the detached buffer a transfer
        // always leaves. Its result is its argument's type and its
        // refusal is the port's: `src/infer/ports.rs::crossable` is the one
        // place that decides what this compiler can copy, so the two cannot
        // disagree about a type.
        opt1 structuredClone(_, _) -> _ from clone_ty =
            Lower::Custom(crate::build::lower::globals::structured_clone);

        // One helper per direction, and a flag for which of the two members it
        // is. The pair differs only in whether the reserved characters are
        // structure or text, which is one bit at the call and a table shared
        // by both ends in `runtime/encoding.c`.
        fn encodeURIComponent(Str) -> Str =
            Lower::Rt("ts_uri_encode", &[At(0), Const(B(true))]);
        fn encodeURI(Str) -> Str =
            Lower::Rt("ts_uri_encode", &[At(0), Const(B(false))]);
        fn decodeURIComponent(Str) -> Str =
            Lower::Rt("ts_uri_decode", &[At(0), Const(B(true))]);
        fn decodeURI(Str) -> Str =
            Lower::Rt("ts_uri_decode", &[At(0), Const(B(false))]);

        // Named for the direction they go rather than for what they read like:
        // `btoa` encodes and `atob` decodes.
        fn btoa(Str) -> Str = Lower::Rt("ts_base64_encode", &[At(0)]);
        fn atob(Str) -> Str = Lower::Rt("ts_base64_decode", &[At(0)]);
    }
}
