//! `node:http`'s `serve`, and the Web-standard surface that is the real one.
//!
//! WinterTC's Minimum Common API (ECMA-429) is what settles the shape of the
//! objects: `Request`, `Response` and `Headers` are on the required list, along
//! with `fetch`, `URL` and the streams. What it does not settle is how a server
//! is started: TC55's Sockets API proposal covers connecting and not listening,
//! and every runtime that serves HTTP spells the entry point itself, as
//! `Bun.serve`, `Deno.serve` or a default export with a `fetch` on it.
//!
//! So `serve` is ours, and it takes the argument shape those three agree on: a
//! handler from a request to a response, which monomorphises and lets the
//! runtime build nothing a handler does not read. node's own `(req, res)`
//! server is `lib/node/http.ts`, and `serve` is exported from there.
//!
//! What the request costs is the point of the design. A `Request`'s method,
//! target and headers are slices into the loop's read buffer rather than
//! strings, and `req.method` is what turns one into a string; a handler that
//! answers a constant allocates nothing at all.

use std::sync::Arc;
use super::*;

/// What `server.address()` answers, which is the record `net` uses too.
fn http_address(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "AddressInfo")
}

/// `formData()` answers a `FormData` whose entries are a string or a `File`,
/// the union the constructor interns.
fn form_data_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Ty::Sum(value) = r.intern_sum(vec![Ty::Str, Ty::File]) else {
        return Err("a FormData's entry union could not be made".into());
    };
    Ok(Ty::Promise(Arc::new(Ty::FormData(value))))
}

/// The handler `serve` takes, in either of its shapes.
fn serve_handler() -> Ty {
    Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Request], Ty::Awaitable(Arc::new(Ty::Response)))))
}

/// What `serve`'s arguments are typed against: its options as one object,
/// or a port, the handler and a host.
pub fn serve_params(_: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    vec![Ty::Class("@rec ServeOptions".into()), serve_handler(), Ty::Str]
}

fn serve_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let server = Ty::Promise(Arc::new(Ty::Server));
    match args.first().map(Ty::inner) {
        Some(Ty::Num) => {
            if !(2..=3).contains(&args.len()) {
                return Err("`serve` takes a port, a handler and optionally a host".into());
            }
            if !r.compatible(&args[1], &serve_handler()) {
                return Err(format!("`serve`'s handler takes a `Request` and answers a `Response` or a promise of one, and this is a `{}`", r.show(&args[1])));
            }
            if args.get(2).is_some_and(|h| !h.inner().is_str()) {
                return Err("`serve`'s host is a string".into());
            }
            Ok(server)
        }
        Some(Ty::Shape(_) | Ty::Class(_)) if args.len() == 1 => {
            let want = record::ty(r, "ServeOptions")?;
            if !r.compatible(&args[0], &want) {
                return Err(format!(
                    "`serve`'s options are `port`, `hostname`, `fetch` and `workers`, and this is a `{}`",
                    r.show(&args[0])
                ));
            }
            Ok(server)
        }
        _ => Err("`serve` takes its options as one object, or a port and a handler".into()),
    }
}

members! {
    "http" {
        opt1 serve(_, _, _) -> _ hint serve_params from serve_ty =
            Lower::Custom(crate::build::lower::http::serve);
    }

    // The handshake request a `WebSocketServer` hands `verifyClient`,
    // `handleProtocols` and its `connection` listeners: what the request line
    // and the headers said.
    "http.IncomingMessage.prototype" {
        prop method() -> Str = Lower::Rt("ts_msg_method", &[Recv]);
        prop url() -> Str = Lower::Rt("ts_msg_url", &[Recv]);
        prop headers() -> (Record<Str>) = Lower::Rt("ts_msg_header_record", &[Recv]);
        prop httpVersion() -> Str = Lower::Rt("ts_msg_http_version", &[Recv]);
        // The wire's own rows: its case, its order, repeats kept apart, and a
        // flat array of name and value rather than pairs.
        prop rawHeaders() -> ([Str]) = Lower::Rt("ts_msg_raw_headers", &[Recv]);
    }

    "Server.prototype" {
        prop port() -> Num = Lower::Rt("ts_http_port", &[Recv]);
        prop address() -> Str = Lower::Rt("ts_http_address", &[Recv]);
        // Settles when the server is closed and not before. Awaiting it is how
        // a program stays up, and it is not a spin: the listening descriptor is
        // registered, so the loop is waiting rather than deadlocked.
        fn done() -> (Promise<Void>) = Lower::Rt("ts_http_done", &[Recv]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_http_close", &[Recv]);
    }

    "Request.prototype" {
        // Two responses over one body, so both may be read. A body that has
        // been read cannot be cloned.
        fn clone() -> Request = Lower::Rt("ts_msg_clone", &[Recv]);
        prop method() -> Str = Lower::Rt("ts_msg_method", &[Recv]);
        // Absolute, as the standard has it, for a request a server read too.
        prop url() -> Str = Lower::Rt("ts_request_url", &[Recv]);
        prop headers() -> Headers = Lower::Rt("ts_msg_headers", &[Recv]);
        // The standard's other fields, each the word the init gave or its
        // default, which `fetch(request)` reads `redirect` and `signal` off.
        // `cache`, `credentials`, `mode` and `referrerPolicy` are a
        // browser's policies with no meaning outside one, kept as node keeps
        // them; `keepalive` and `integrity` likewise.
        prop redirect() -> RequestRedirect = Lower::Rt("ts_request_redirect", &[Recv]);
        prop signal() -> Signal = Lower::Rt("ts_request_signal", &[Recv]);
        prop cache() -> RequestCache = Lower::Rt("ts_request_word", &[Recv, Const(I(0))]);
        prop credentials() -> RequestCredentials = Lower::Rt("ts_request_word", &[Recv, Const(I(1))]);
        prop mode() -> RequestMode = Lower::Rt("ts_request_word", &[Recv, Const(I(2))]);
        prop referrerPolicy() -> ReferrerPolicy = Lower::Rt("ts_request_word", &[Recv, Const(I(3))]);
        prop keepalive() -> Bool = Lower::Rt("ts_request_keepalive", &[Recv]);
        prop referrer() -> Str = Lower::Rt("ts_request_referrer", &[Recv]);
        prop integrity() -> Str = Lower::Rt("ts_request_integrity", &[Recv]);
        // Node answers these constants for every request it makes.
        prop duplex() -> Str = Lower::Const(S("half"));
        prop destination() -> Str = Lower::Const(S(""));
        prop isHistoryNavigation() -> Bool = Lower::Const(B(false));
        prop isReloadNavigation() -> Bool = Lower::Const(B(false));
        prop attribute() -> (Opt<Str>) = Lower::Const(U);
        // `null` rather than a stream with nothing in it, which is what the
        // specification says and what tells a request with a body from one
        // without: `bodyUsed` is false for both, and this is the difference a
        // program can act on.
        prop body() -> (Null<(Stream<Bytes>)>) =
            Lower::Rt("ts_msg_body_stream", &[Recv]);

        // Buffered rather than streamed, which is what `text()` is even in a
        // runtime that has streams: the whole body arrived before the handler
        // did, so the promise is the shape the specification asks for rather
        // than something left to wait for. The bytes are decoded as UTF-8 with
        // node's replacement, and `bytes()` copies them because the buffer
        // they are in belongs to the loop.
        fn text() -> (Promise<Str>) = Lower::Rt("ts_msg_text", &[Recv]);
        fn textStream() -> (Stream<Str>) = Lower::Custom(crate::build::lower::blob::msg_text_stream);
        fn bytes() -> (Promise<Bytes>) = Lower::Rt("ts_msg_bytes", &[Recv]);
        // Reading a body disturbs it, which the standard says in terms of the
        // stream underneath and both engines agree on: a second read is a
        // rejected promise, and this is how a program asks before it makes
        // one. A message with no body is never disturbed.
        prop bodyUsed() -> Bool = Lower::Rt("ts_msg_body_used", &[Recv]);

        // The document, which is an `unknown` because that is what a value
        // that came from outside the program is: the six shapes `ty.rs` names,
        // narrowed by `typeof`, `Array.isArray` or a comparison with `null`.
        // A body that will not parse is a rejection carrying node's
        // `SyntaxError` rather than a throw, which is why the runtime has a
        // parse that answers instead of raising.
        fn json() -> (Promise<Unknown>) = Lower::Rt("ts_msg_json", &[Recv]);
        // The same bytes under the object that owns them rather than under a
        // view of them, which is the whole difference from `bytes()`.
        fn arrayBuffer() -> (Promise<ArrayBuffer>) =
            Lower::Rt("ts_msg_array_buffer", &[Recv]);
        // Declared and not built: each needs a type this compiler does not
        // have. A `Blob` is bytes plus a media type and a slice that shares
        // them; `FormData` is a multipart encoder over a multi-map whose
        // values are strings or blobs.
        // `blob()`, which is `bytes()` with the message's own `content-type`
        // on it. The standard says exactly that, so there is no second rule
        // here about which type a blob made out of a body has.
        fn blob() -> (Promise<Blob>) = Lower::Rt("ts_msg_blob", &[Recv]);
        // The body read back as the entries it was posted as, multipart by
        // its boundary or urlencoded, and a rejection for anything else.
        fn formData() -> _ from form_data_ty =
            Lower::Custom(crate::build::lower::httpc::form_data);
    }

    "Response.prototype" {
        prop status() -> Num = Lower::Rt("ts_msg_status", &[Recv]);
        prop headers() -> Headers = Lower::Rt("ts_msg_headers", &[Recv]);
        // Whether the status is in the two hundreds, which is the standard's
        // range rather than something a program should be writing out.
        prop ok() -> Bool = Lower::Rt("ts_msg_ok", &[Recv]);
        // The reason phrase, which is the one the wire carried where a client
        // read it and the status's own otherwise. It is not derivable: node
        // answers the empty string for a code it has no phrase for.
        prop statusText() -> Str = Lower::Rt("ts_msg_status_text", &[Recv]);
        // Where the response came from, which is the end of the redirect
        // chain rather than what the program asked for, and whether following
        // one is how it got here.
        prop url() -> Str = Lower::Rt("ts_msg_url", &[Recv]);
        prop redirected() -> Bool = Lower::Rt("ts_msg_redirected", &[Recv]);
        // `default` for a response the program built, `basic` for one a client
        // fetched and `error` for `Response.error()`. The other two the
        // standard names, `cors` and `opaque`, are a browser's answer to a
        // cross-origin policy that has no meaning outside one.
        prop type() -> Str = Lower::Rt("ts_msg_type", &[Recv]);
        // Two responses over one body, so both may be read. A body that has
        // been read cannot be cloned, which is what stops a program cloning
        // its way around `bodyUsed`.
        fn clone() -> Response = Lower::Rt("ts_msg_clone", &[Recv]);
        // The same accessor as a request's, because a body is a body: one
        // built from a string or from bytes is already whole, so the stream it
        // answers has everything in it and is closed. `null` for a response
        // with no body at all, which is what `new Response()` is.
        prop body() -> (Null<(Stream<Bytes>)>) =
            Lower::Rt("ts_msg_body_stream", &[Recv]);
        // One pair for both halves, because a body is a body: a response built
        // from a string encodes to bytes and one built from bytes decodes to a
        // string, and neither needs a helper of its own.
        fn text() -> (Promise<Str>) = Lower::Rt("ts_msg_text", &[Recv]);
        fn textStream() -> (Stream<Str>) = Lower::Custom(crate::build::lower::blob::msg_text_stream);
        fn bytes() -> (Promise<Bytes>) = Lower::Rt("ts_msg_bytes", &[Recv]);
        prop bodyUsed() -> Bool = Lower::Rt("ts_msg_body_used", &[Recv]);

        fn json() -> (Promise<Unknown>) = Lower::Rt("ts_msg_json", &[Recv]);
        fn arrayBuffer() -> (Promise<ArrayBuffer>) =
            Lower::Rt("ts_msg_array_buffer", &[Recv]);
        // `blob()`, which is `bytes()` with the message's own `content-type`
        // on it. The standard says exactly that, so there is no second rule
        // here about which type a blob made out of a body has.
        fn blob() -> (Promise<Blob>) = Lower::Rt("ts_msg_blob", &[Recv]);
        fn formData() -> _ from form_data_ty =
            Lower::Custom(crate::build::lower::httpc::form_data);
    }

    // The statics, which build a response rather than answer about one.
    "Response" {
        // A network error, which is what a program tells from a server's own
        // answer: status zero, so `ok` is false because zero is not in the
        // range rather than by a second rule.
        fn error() -> Response = Lower::Rt("ts_response_error", &[]);
        // One of the five statuses the standard names, and a `RangeError` for
        // anything else rather than a redirect nobody would follow.
        opt1 redirect(Str, Num) -> Response =
            Lower::Rt("ts_response_redirect", &[At(0), AtOr(1, I(302))]);
        // `Response.json(value)`, which is `JSON.stringify` and a media type.
        // It is `Custom` because the stringify is emitted where the call is,
        // walking the argument's type rather than a value, which is what the
        // writer beside it already does.
        // `_` for both, because the table has nothing true to say about
        // either: the value is whatever the program is serialising, and the
        // init is an object read where it is written. Declaring `Opts` would
        // check both against `unknown` and refuse every value that is not one
        // of its six shapes, which is most of what a program serialises.
        opt1 json(_, _) -> Response =
            Lower::Custom(crate::build::lower::httpc::response_json);
    }

    "Headers.prototype" {
        // `null` rather than `undefined`, which is what the specification says
        // and what a program can tell apart. It is the reason the runtime is
        // handed the program's null singleton at startup.
        fn get(Str) -> (Null<Str>) = Lower::Rt("ts_headers_get", &[Recv, At(0)]);
        fn set(Str, Str) -> Void =
            Lower::Rt("ts_headers_set", &[Recv, At(0), At(1)]);
        fn has(Str) -> Bool = Lower::Rt("ts_headers_has", &[Recv, At(0)]);
        fn delete(Str) -> Void = Lower::Rt("ts_headers_delete", &[Recv, At(0)]);

        // Appending keeps both values. Every name but `Set-Cookie` becomes one
        // row joined by a comma, which is what the field grammar says a
        // repeated field means; `Set-Cookie` stays several rows, because its
        // value may hold a comma in a date and two of them joined cannot be
        // taken apart again. `getSetCookie` is how those are read.
        fn append(Str, Str) -> Void =
            Lower::Rt("ts_headers_append", &[Recv, At(0), At(1)]);
        fn getSetCookie() -> ([Str]) = Lower::Rt("ts_headers_set_cookie", &[Recv]);

        // Iteration, in the order the standard puts it: sorted by name, with
        // the name folded, a repeat joined by a comma and `set-cookie` a row
        // at a time. That order is not the one rows were added in, so it is a
        // sort here rather than a walk; `runtime/http.c` carries why it cannot
        // be the stored order.
        //
        // Arrays rather than iterators. An entry is a two-element array
        // because a tuple is a layout the compiler owns and the runtime has
        // never seen one, and `for (const [k, v] of h.entries())` destructures
        // either the same way.
        // `entries()` with the pair the other way round and a call per row.
        // The value comes first and the name second, which reads backwards and
        // is what the standard says; node hands the `Headers` itself as a
        // third argument and a callback here declares the two it uses.
        fn forEach((Fn(Str, Str) -> Void)) -> Void =
            Lower::Rt("ts_headers_for_each", &[Recv, At(0)]);
        fn keys() -> ([Str]) = Lower::Rt("ts_headers_keys", &[Recv]);
        fn values() -> ([Str]) = Lower::Rt("ts_headers_values", &[Recv]);
        fn entries() -> ([[Str]]) = Lower::Rt("ts_headers_entries", &[Recv]);
    }
}
