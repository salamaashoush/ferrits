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
//! The server half is built, in the same shape: `serve` takes a listener and
//! the handler `http.serve` takes. A response whose body is a stream works
//! through nghttp2's deferred data provider, which is what a body of unknown
//! length needs: nghttp2 asks for bytes whenever it has room, which is more
//! often than a stream has any, so the frame is deferred and the chunk that
//! arrives is what resumes it. Answering zero instead would be read as the end
//! of the body, which is why this used to answer 501.
//!
//! What is not built is node's *event-shaped* server, whose `stream` event
//! carries a duplex. `createSecureServer` is declared and says so by name.

use super::*;

/// The eight settings node reports, in its enumeration order, which is what
/// `console.log` and `JSON.stringify` print.
///
/// The values are the protocol's defaults from RFC 9113 section 6.5.2, plus
/// the two node adds for `maxHeaderSize` and `enableConnectProtocol`.
pub const DEFAULT_SETTINGS: &[(&str, Setting)] = &[
    ("headerTableSize", Setting::Num(4096.0)),
    ("enablePush", Setting::Bool(true)),
    ("initialWindowSize", Setting::Num(65535.0)),
    ("maxFrameSize", Setting::Num(16384.0)),
    ("maxConcurrentStreams", Setting::Num(4_294_967_295.0)),
    ("maxHeaderSize", Setting::Num(65535.0)),
    ("maxHeaderListSize", Setting::Num(65535.0)),
    ("enableConnectProtocol", Setting::Bool(false)),
];

/// One default, which is a number or a boolean and nothing else.
#[derive(Clone, Copy)]
pub enum Setting {
    Num(f64),
    Bool(bool),
}

impl Setting {
    pub fn ty(self) -> Ty {
        match self {
            Setting::Num(_) => Ty::Num,
            Setting::Bool(_) => Ty::Bool,
        }
    }
}

fn default_settings_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    use crate::infer::Field;
    use crate::ty::Repr;
    let fields = DEFAULT_SETTINGS
        .iter()
        .map(|(n, v)| Field { name: (*n).into(), ty: v.ty(), repr: Repr::F64 })
        .collect();
    Ok(Ty::Shape(r.intern_shape(fields)))
}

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
        // `stream` event carries a duplex, which is node's own stream classes
        // rather than anything HTTP/2 needs; cleartext HTTP/2 needs the
        // upgrade dance on top of that, which is a second protocol path.
        opt0 createServer(Opts, Str) -> _ = Lower::Todo;
        opt0 createSecureServer(Opts, Str) -> _ = Lower::Todo;
        // The protocol's own defaults, which is what the specification says
        // they are and not what a session here submits: `runtime/http2.c`
        // raises two of them, and node reports the same defaults whatever its
        // sessions do.
        //
        // Not a record, though it is an object with a fixed field list: a
        // record's fields are all eight bytes so that C can lay one out
        // without knowing the shape, and two of these are booleans. Interned
        // at the call and built there instead, which is what
        // `Promise.withResolvers` already does with a shape the table cannot
        // spell either.
        fn getDefaultSettings() -> _ from default_settings_ty =
            Lower::Custom(crate::build::lower::http2::default_settings);
        // The other two are the same eight fields through nghttp2's
        // `pack_settings_payload`, which is a round trip rather than a
        // constant: a program hands over a subset and gets the wire form back.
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
