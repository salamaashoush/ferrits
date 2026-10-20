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

use std::sync::Arc;
use super::*;

/// The eight settings node names, in its enumeration order, which is what
/// `console.log` and `JSON.stringify` print for `getDefaultSettings`.
///
/// One list rather than three. The packing order is by `id` and not this one,
/// and the defaults are RFC 9113 section 6.5.2's plus the two node adds; a
/// second table holding either would be the mistake `crypto::is_secret` exists
/// to remember.
pub const SETTINGS: &[Setting] = &[
    Setting::num("headerTableSize", 1, 4096.0, 0.0, 4_294_967_295.0),
    Setting::bool("enablePush", 2, true),
    Setting::num("initialWindowSize", 4, 65535.0, 0.0, 2_147_483_647.0),
    Setting::num("maxFrameSize", 5, 16384.0, 16384.0, 16_777_215.0),
    Setting::num("maxConcurrentStreams", 3, 4_294_967_295.0, 0.0, 4_294_967_295.0),
    Setting::num("maxHeaderSize", 6, 65535.0, 0.0, 4_294_967_295.0),
    Setting::num("maxHeaderListSize", 6, 65535.0, 0.0, 4_294_967_295.0),
    Setting::bool("enableConnectProtocol", 8, false),
];

/// One setting: the name a program writes, the id it travels under, what the
/// protocol says it is when nobody set it, and the range node accepts.
///
/// The range is measured against node 26 rather than read out of the RFC, and
/// the two disagree: `initialWindowSize` stops at 2^31-1 where every other
/// number here runs to 2^32-1, and `maxFrameSize` starts at 16384 rather than
/// at zero. A value outside it is node's `ERR_HTTP2_INVALID_SETTING_VALUE`.
///
/// `maxHeaderSize` and `maxHeaderListSize` share id 6. That is node's own
/// aliasing: it packs one entry for the two and warns on the process where an
/// object wrote both.
#[derive(Clone, Copy)]
pub struct Setting {
    pub name: &'static str,
    pub id: u16,
    pub default: Value,
    pub min: f64,
    pub max: f64,
}

impl Setting {
    const fn num(name: &'static str, id: u16, default: f64, min: f64, max: f64) -> Setting {
        Setting { name, id, default: Value::Num(default), min, max }
    }

    const fn bool(name: &'static str, id: u16, default: bool) -> Setting {
        Setting { name, id, default: Value::Bool(default), min: 0.0, max: 1.0 }
    }

    pub fn ty(&self) -> Ty {
        self.default.ty()
    }
}

/// One default, which is a number or a boolean and nothing else.
#[derive(Clone, Copy)]
pub enum Value {
    Num(f64),
    Bool(bool),
}

impl Value {
    pub fn ty(self) -> Ty {
        match self {
            Value::Num(_) => Ty::Num,
            Value::Bool(_) => Ty::Bool,
        }
    }
}

/// The settings an object may write, in the order they go on the wire, which
/// is by id: node packs `{ maxFrameSize, enablePush }` as id 2 then id 5.
pub fn by_id() -> Vec<&'static Setting> {
    let mut v: Vec<&Setting> = SETTINGS.iter().collect();
    v.sort_by_key(|s| s.id);
    v
}

pub fn setting(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.name == name)
}

fn default_settings_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    use crate::infer::Field;
    use crate::ty::Repr;
    let fields = SETTINGS
        .iter()
        .map(|s| Field { optional: false, name: s.name.into(), ty: s.ty(), repr: Repr::F64 })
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

        // Node's event-shaped server, whose `stream` event carries a duplex:
        // that is node's own `Http2Stream` class hierarchy rather than anything
        // HTTP/2 itself needs, and `http2.serve` above is the same server with
        // the handler shape `http.serve` already takes.
        //
        // `createServer` is cleartext on top of that, which needs the h2c
        // upgrade dance: a second protocol path, and one no browser will use.
        opt0 createServer(Opts, Str) -> _ = Lower::Refused(
            "cleartext HTTP/2 needs the h2c upgrade dance, which is a second \
             protocol path on top of node's event-shaped server, and no browser \
             speaks it. `http2.serve(listener, handler, context)` is the server \
             here and it is TLS with ALPN `h2`");
        opt0 createSecureServer(Opts, Str) -> _ = Lower::Refused(
            "node's secure server answers an `EventEmitter` whose `stream` event \
             carries a duplex, which is node's own stream classes rather than \
             anything HTTP/2 needs. `http2.serve(listener, handler, context)` is \
             the same server, taking the handler `http.serve` takes");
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
        // The wire form of a subset, which is six bytes an entry in id order
        // and not the order the object wrote them. The names are written out
        // at the call, so which entries there are is settled at compile time
        // and only the values cross.
        opt1 getPackedSettings(Opts) -> Bytes from packed_ty =
            Lower::Custom(crate::build::lower::http2::pack_settings);
        // The round trip back, which is refused rather than gapped, and not
        // for the reason it looks like. Which of the eight the object has is
        // answerable: a shape whose every field is optional carries a presence
        // word, `infer::tracks_presence` gives it one, and the runtime can
        // decide the word.
        //
        // What is not answerable is the *order*. Node walks the payload and
        // assigns as it goes, so the key order is the order the entries came
        // on the wire: `getUnpackedSettings` of id 5 then id 1 answers
        // `["maxFrameSize", "headerTableSize"]` and of id 1 then id 5 the
        // other way round. A shape's field order is fixed when it is interned,
        // and `Object.keys`, `console.log` and `JSON.stringify` all print it,
        // so one interned order would be a wrong answer for every payload not
        // written in that one. RFC 9113 puts no order on the entries, so an
        // out-of-order payload is ordinary rather than hostile.
        //
        // A dictionary keeps insertion order and would answer that, but its
        // values are two types here, `enablePush` being a boolean where the
        // rest are numbers, and a union is not a type this compiler has.
        fn getUnpackedSettings(Bytes) -> _ = Lower::Refused(
            "node walks the payload and assigns as it goes, so the key order is \
             the order the entries arrived: id 5 before id 1 answers \
             `[\"maxFrameSize\", \"headerTableSize\"]` and the reverse payload \
             answers the reverse. A shape's field order is fixed when it is \
             interned and `Object.keys` prints it, so no one order is node's \
             for every payload. `getPackedSettings` is the direction that has \
             an answer");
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

        // Server push is a stream the server opens, which is an event and not
        // an answer to anything the program asked. RFC 9113 marks it as good as
        // dead: Chrome removed support in 2022 and node's own docs say so.
        fn on(Str, Str) -> Self = Lower::Refused(
            "a session's events are server push and `GOAWAY`, and push is a \
             stream the server opens rather than an answer to anything the \
             program asked: Chrome removed it in 2022 and RFC 9113 deprecates \
             it. `session.closed` is the other one, as a property");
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
    if let Some(port) = r.args().get(1)
        && port.inner() != &Ty::Num
    {
        return Err(format!("`connect`'s port is a number, and this is a `{port}`"));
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
    Ok(Ty::Promise(Arc::new(Ty::Http2Session)))
}

/// What `getPackedSettings` takes, which is an object writing any of the eight
/// and nothing else. The check is here rather than in the lowering because a
/// member declaring `Opts` and having no rule has its argument checked against
/// `unknown`, which widens the object and everything in it.
fn packed_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(arg) = r.args().first() else {
        return Ok(Ty::TypedArray(crate::ty::Prim::U8B));
    };
    let Ty::Shape(i) = arg.inner() else {
        return Err(format!(
            "`getPackedSettings` takes its settings as an object written out at \
             the call, and this is a `{arg}`"
        ));
    };
    for f in r.fields_of(*i) {
        let Some(s) = setting(&f.name) else {
            return Err(format!(
                "`{}` is not one of the eight settings HTTP/2 has: they are {}",
                f.name,
                SETTINGS.iter().map(|s| s.name).collect::<Vec<_>>().join(", ")
            ));
        };
        let want = s.ty();
        if f.ty.inner() != &want {
            return Err(format!(
                "`{}` is a `{want}`, and this is a `{}`",
                f.name, f.ty
            ));
        }
    }
    Ok(Ty::TypedArray(crate::ty::Prim::U8B))
}
