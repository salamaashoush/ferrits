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

members! {
    "" {
        opt1 parseInt(Str, Num) -> Num = Lower::Custom(crate::build::lower::globals::call);
        fn parseFloat(Str) -> Num = Lower::Custom(crate::build::lower::globals::call);
        fn isNaN(Num) -> Bool = Lower::Custom(crate::build::lower::globals::call);
        fn isFinite(Num) -> Bool = Lower::Custom(crate::build::lower::globals::call);
        fn String(Num) -> Str = Lower::Custom(crate::build::lower::globals::call);
        fn Number(Str) -> Num = Lower::Custom(crate::build::lower::globals::call);
        // The conversion, which refuses a number that is not an integer: there
        // is no rounding here and `BigInt(1.5)` is a `RangeError` in node.
        fn BigInt(Num) -> BigInt = Lower::Rt("ts_bigint_from_f64", &[At(0)]);
        fn setTimeout((Fn() -> Void), Num) -> Void = Lower::Custom(crate::build::lower::globals::call);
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

        opt1 setInterval((Fn() -> Void), Num) -> Num = Lower::Todo;
        fn clearTimeout(Num) -> Void = Lower::Todo;
        fn clearInterval(Num) -> Void = Lower::Todo;
        fn structuredClone(Str) -> Str = Lower::Todo;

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
