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

use super::*;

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
        opt1 request(Str, _) -> ClientRequest =
            Lower::Custom(crate::build::lower::httpc::client_request);
        opt1 get(Str, _) -> ClientRequest =
            Lower::Custom(crate::build::lower::httpc::client_request);
        // Node's `Agent` is a socket pool with a keep-alive policy on it, and
        // `globalAgent` is the process-wide one every request shares. There is
        // a pool here and `runtime/httpc.c` owns it; what node's object adds is
        // the knobs, and a program that read `maxSockets` off this and set it
        // would be told a number that decided nothing.
        prop globalAgent() -> _ = Lower::Refused(
            "node's `Agent` is a connection pool a program tunes through \
             `maxSockets`, `keepAlive` and the rest. `runtime/httpc.c` keeps the \
             pool here and does not take those settings, so an object answering \
             them would report numbers that decided nothing");
    }
}
