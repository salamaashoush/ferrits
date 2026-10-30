//! `node:https`'s `serve`: this compiler's handler-shaped server with a record
//! layer under it.
//!
//! `lib/node/https.ts` exports it over node's own context. Every connection
//! negotiates before its first request is read, and a handler written for
//! `http.serve` runs unchanged under it.

use super::*;

members! {
    "https" {
        opt3 serve(Num, (Fn(Request) -> (Await<Response>)), Str, SecureContext) ->
            (Promise<Server>) =
            Lower::Rt("ts_serve_tls", &[AtOr(2, S("127.0.0.1")), At(0), At(1), At(3)]);
    }
}
