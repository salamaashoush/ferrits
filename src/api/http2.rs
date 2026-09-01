//! `node:http2`'s client, over nghttp2 and the TLS layer beside it.
//!
//! HTTP/2 is HPACK, framing and flow control, which is a protocol rather than
//! a binding: nghttp2 implements it, MIT licensed and 151,976 bytes linked,
//! and `runtime/vendor/NOTICE` carries why that rather than writing one.
//!
//! The shape is this compiler's, for the reason `net/promises` gives. Node's
//! session is an `EventEmitter` and its stream is a duplex; here a request
//! answers a promise of a `Response`, which is the object `node:http` already
//! has, so `status`, `headers`, `text()` and `json()` all work on what a
//! client got back. Several requests are in flight at once over one socket,
//! which is the whole of what HTTP/2 is for and what the promise shape makes
//! ordinary: start them, then await them.
//!
//! The server half is not built. It is the same nghttp2 session with the
//! callbacks the other way round, and it has to meet `runtime/http.c`'s
//! handler dispatch, its response rendering and its streaming bodies; that is
//! a piece of work rather than a second set of arguments, and a half of it
//! that answered some requests and dropped others is the divergence this
//! project refuses. `createSecureServer` is declared and says so by name.

use super::*;

members! {
    "http2" {
        // `connect(authority)`, where the authority is the host and port a URL
        // carries. It is TLS with ALPN `h2` and nothing else: HTTP/2 without
        // encryption needs the upgrade dance, which is a second protocol path.
        opt1 connect(Str, Num, Opts) -> _ from session_ty =
            Lower::Custom(crate::build::lower::http2::connect);

        // The server half, whose handler is `http.serve`'s: a request in, a
        // response or a promise of one out. A program that serves HTTP/1.1
        // changes the import and passes the context.
        //
        // It takes a listener rather than a port, because a TLS listener is
        // already a thing `node:tls` hands out and a second bind here would be
        // a second answer to the same question.
        fn serve(TlsServer, (Fn(Request) -> (Await<Response>)), SecureContext) ->
            Http2Server =
            Lower::Rt("ts_http2_serve", &[At(0), At(2), At(1)]);

        // Declared and not built. Node's server is an `EventEmitter` whose
        // `stream` event carries a duplex, and cleartext HTTP/2 needs the
        // upgrade dance, which is a second protocol path.
        opt0 createServer(Opts, Str) -> _ = Lower::Todo;
        opt0 createSecureServer(Opts, Str) -> _ = Lower::Todo;
        // These three are an object of seven settings, one of which is a
        // boolean. A record here holds strings, numbers and pointers, so no
        // one of them can be that object, and the settings a session actually
        // uses are the ones `runtime/http2.c` submits rather than anything a
        // program hands over.
        opt0 getDefaultSettings() -> _ = Lower::Todo;
        opt1 getPackedSettings(Opts) -> Bytes = Lower::Todo;
        fn getUnpackedSettings(Bytes) -> _ = Lower::Todo;
    }

    "Http2SecureServer.prototype" {
        prop port() -> Num = Lower::Rt("ts_http2_server_port", &[Recv]);
        // Settles when the server is closed and not before. Awaiting it is how
        // a program stays up, and it is not a spin: the listening descriptor
        // is registered, so the loop is waiting rather than deadlocked.
        fn done() -> (Promise<Void>) = Lower::Rt("ts_http2_server_done", &[Recv]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_http2_server_close", &[Recv]);
    }

    "ClientHttp2Session.prototype" {
        // One request, answering the response. Node's `session.request(headers)`
        // hands back a stream and delivers the answer through events; this
        // answers what came back, because a client that has the response is
        // what a promise-shaped API gives instead.
        // The authority is the session's own and not a parameter: it is the
        // host the connection was made to, and a request naming another one
        // would be sent down this connection anyway.
        opt2 request(Str, Str, Bytes) -> (Promise<Response>) =
            Lower::Rt("ts_http2_request", &[Recv, At(0), At(1), AtOr(2, Lit::Undef)]);
        // A GOAWAY, and what is in flight is left to finish.
        fn close() -> (Promise<Void>) = Lower::Rt("ts_http2_close", &[Recv]);
        prop closed() -> Bool = Lower::Rt("ts_http2_closed", &[Recv]);

        // Always `h2`: a session is not made at all unless ALPN chose it.
        prop alpnProtocol() -> Str = Lower::Rt("ts_http2_alpn", &[Recv]);

        // Declared and not built: server push is a stream the server opens,
        // which is an event and not an answer to anything the program asked.
        fn on(Str, Str) -> Self = Lower::Todo;
    }
}

/// The options a connection takes, checked by a rule for the reason every
/// `Opts` here needs one: a member declaring one and having no rule has its
/// argument checked against `unknown`, which widens the object and everything
/// in it.
fn session_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {}
        Some(other) => return Err(format!("`connect` takes a host, and this is a `{other}`")),
        None => return Err("`connect` needs a host".into()),
    }
    if let Some(port) = r.args().get(1) {
        if port.inner() != &Ty::Num {
            return Err(format!("`connect`'s port is a number, and this is a `{port}`"));
        }
    }
    if let Some(arg) = r.args().get(2) {
        let Ty::Shape(i) = arg.inner() else {
            return Err(format!(
                "`connect` takes its options as an object written out at the call, \
                 and this is a `{arg}`"
            ));
        };
        for f in r.fields_of(*i) {
            let want = match f.name.as_str() {
                "ca" => Ty::Str,
                "rejectUnauthorized" => Ty::Bool,
                other => {
                    return Err(format!(
                        "`connect` here reads `ca` and `rejectUnauthorized`, and this \
                         object has a `{other}`"
                    ))
                }
            };
            if f.ty.inner() != &want {
                return Err(format!(
                    "`connect`'s `{}` has to be a `{want}`, and this is a `{}`",
                    f.name, f.ty
                ));
            }
        }
    }
    Ok(Ty::Promise(Box::new(Ty::Http2Session)))
}
