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

        // Declared and not built: node's event-shaped server, and the client
        // half that `node:http` does not have either.
        opt0 createServer(Opts, Str) -> _ = Lower::Todo;
        fn request(Str) -> Void = Lower::Todo;
        fn get(Str) -> Void = Lower::Todo;
        prop globalAgent() -> _ = Lower::Todo;
    }
}
