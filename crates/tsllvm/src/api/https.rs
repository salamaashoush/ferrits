//! `node:https`, which adds no protocol of its own.
//!
//! It is `node:http`'s server with a record layer under it: the certificate is
//! the listener's, every connection it accepts negotiates before its first
//! request is read, and nothing above that line knows the difference. So
//! `serve` here is the same helper with one more argument, and a handler
//! written for one runs unchanged under the other.
//!
//! Node's own `https.request` and `https.get` are declared and not built for
//! the reason `http.request` is: there is no HTTP client here yet. That is a
//! request writer, a response parser and a connection pool, and it is a piece
//! of work rather than a transport swap.

use super::http::{client_request_params, client_request_ty_with, ClientOption};
use super::*;

/// What the record layer adds to a request's options: the same names
/// `tls.createSecureContext` reads, plus a context already built. Each of
/// node's others is refused with why.
const TLS_OPTIONS: &[(&str, ClientOption)] = &[
    ("ca", ClientOption::Str),
    ("cert", ClientOption::Str),
    ("key", ClientOption::Str),
    ("rejectUnauthorized", ClientOption::Bool),
    ("servername", ClientOption::Str),
    ("secureContext", ClientOption::Context),
    ("pfx", ClientOption::Refused(
        "`pfx` is a PKCS#12 archive, and the context here is built from PEM \
         text: `cert` and `key` are the two halves of it written out",
    )),
    ("passphrase", ClientOption::Refused(
        "`passphrase` unlocks an encrypted key, and the context here takes the \
         key as plain PEM",
    )),
    ("ciphers", ClientOption::Refused(
        "`ciphers` names the suites to offer, and the record layer here offers \
         BoringSSL's own list",
    )),
    ("minVersion", ClientOption::Refused(
        "TLS 1.2 is the floor here and 1.3 the ceiling, and the range is not a setting",
    )),
    ("maxVersion", ClientOption::Refused(
        "TLS 1.2 is the floor here and 1.3 the ceiling, and the range is not a setting",
    )),
    ("checkServerIdentity", ClientOption::Refused(
        "`checkServerIdentity` replaces the name check with a function, and the \
         check here is the handshake's own; `tls.checkServerIdentity` runs the \
         same rule over a certificate a program has in hand",
    )),
    ("ALPNProtocols", ClientOption::Refused(
        "this client speaks HTTP/1.1, so the one name it could offer is the one \
         it offers; `node:http2` is the client that offers `h2`",
    )),
];

fn https_request_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    client_request_ty_with(r, "request", TLS_OPTIONS)
}

members! {
    "https" {
        // The same signature `http.serve` has, plus the context. A program
        // that already serves plain HTTP changes the import and adds one
        // argument.
        opt3 serve(Num, (Fn(Request) -> (Await<Response>)), Str, SecureContext) ->
            (Promise<Server>) =
            Lower::Rt("ts_serve_tls", &[AtOr(2, S("127.0.0.1")), At(0), At(1), At(3)]);

        // Node's event-shaped server, which is `http.createServer` with a
        // record layer under it: the certificate belongs to the listener and
        // every connection it accepts negotiates before its first request is
        // read. The options are node's own, `{ key, cert }`, read at the call
        // by the same lowering `tls.createSecureContext` uses.
        fn createServer(Opts) -> HttpServer =
            Lower::Custom(crate::build::lower::tls::https_server);
        // The same request with the record layer under it, which is the whole
        // of what `node:https`'s client half is: `runtime/httpc.c` drives one
        // implementation and the scheme decides the connector.
        opt1 request(_, _, _) -> _ hint client_request_params from https_request_ty =
            Lower::Custom(crate::build::lower::httpc::client_request);
        opt1 get(_, _, _) -> _ hint client_request_params from https_request_ty =
            Lower::Custom(crate::build::lower::httpc::client_request);
        // Node keeps one pool per module, and the two differ in nothing but
        // the port a bare host means: the same object under two names here.
        prop globalAgent() -> Agent = Lower::Rt("ts_agent_global", &[Const(B(true))]);
    }
}
