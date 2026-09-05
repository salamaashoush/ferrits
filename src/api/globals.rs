//! The free functions, which are called without naming anything first.
//!
//! `String` and `Number` are here as functions rather than as the constructors
//! they also are: `String(x)` converts and `new String(x)` is a boxed object
//! nothing here builds.

use super::*;

/// What `fetch` answers, and the check on the object it takes.
///
/// Both parameters are `_`, and the difference from a written type is
/// load-bearing. The input is a string, a `URL` or a `Request`, which is a
/// union the table cannot spell; the init is `_` rather than `Opts` because
/// `Opts` is `unknown`, so every value in the object would be checked against
/// `unknown`'s six shapes and `body: new Uint8Array(...)` is not one of them:
/// the member would refuse a body node takes. `_` says the table has nothing
/// true to say about either position, which is what this rule and the lowering
/// are for. The keys themselves are the lowering's business, that being where
/// the literal is.
fn fetch_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        // A `Request` the program built is the third thing node takes, and
        // what it carries is read off it rather than out of an init.
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Url | Ty::Request) => {}
        Some(other) => {
            return Err(format!(
                "`fetch` takes a URL, a string or a `Request`, and this is a `{other}`"
            ))
        }
        None => return Err("`fetch` needs something to fetch".into()),
    }
    if let Some(arg) = r.args().get(1) {
        if !matches!(arg.inner(), Ty::Shape(_)) {
            return Err(format!(
                "`fetch` takes its options as an object written out at the call, \
                 and this is a `{arg}`"
            ));
        }
    }
    Ok(Ty::Promise(Box::new(Ty::Response)))
}

/// `structuredClone`, whose result is what it was given.
///
/// Which types it may be given is not decidable here: it is a walk over the
/// shapes a record reaches, which is `src/infer/ports.rs::crossable` and needs
/// the whole analysis rather than the arguments at one call. So the refusal is
/// the lowering's, and it names the field that stopped it.
fn clone_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first() {
        Some(t) => Ok(t.clone()),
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
        fn clearTimeout(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn clearInterval(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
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

/// `Timeout`, which is what `setTimeout` and `setInterval` answer.
///
/// It is not printable here and that is deliberate rather than missing: node
/// prints one as its internals, including `_idleStart`, which is a clock
/// reading, so no two runs of node agree with each other about it and bun
/// prints something else again. `console.log` says so by name rather than
/// answering a third thing.
mod timeout {
    use super::super::*;

    members! {
        "Timeout.prototype" {
            // A timer that is not referenced still fires if the loop is up for
            // another reason; what it does not do is keep the loop up by
            // itself, which is the whole of what node's `unref` means.
            fn unref() -> Self = Lower::Custom(crate::build::lower::globals::timer);
            fn ref() -> Self = Lower::Custom(crate::build::lower::globals::timer);
            fn hasRef() -> Bool = Lower::Rt("ts_timeout_has_ref", &[Recv]);
            // Restarts the timer from now with the delay it was made with. One
            // that has already fired stays fired, which is node's answer too.
            fn refresh() -> Self = Lower::Custom(crate::build::lower::globals::timer);
        }
    }
}

/// `Immediate`, which is what `setImmediate` answers.
///
/// The same three as a `Timeout` and no `refresh`: node's `Immediate` has
/// none, there being no delay to restart. Printing one is refused for the
/// reason a `Timeout`'s is: node prints its internals, including a function
/// and an async id, and bun prints `Immediate (#1)`.
mod immediate {
    use super::super::*;

    members! {
        "Immediate.prototype" {
            fn unref() -> Self = Lower::Custom(crate::build::lower::globals::immediate);
            fn ref() -> Self = Lower::Custom(crate::build::lower::globals::immediate);
            fn hasRef() -> Bool = Lower::Rt("ts_immediate_has_ref", &[Recv]);
        }
    }
}

/// The tables this file declares, so `TABLES` carries one entry per file.
pub static ALL: &[&[Member]] = &[MEMBERS, timeout::MEMBERS, immediate::MEMBERS];
