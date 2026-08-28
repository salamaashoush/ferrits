//! `node:http`, and the Web-standard surface that should be the real one.
//!
//! A handler typed `(req) => Response` is a pure function with no mutable
//! response object and no event state machine, which is what monomorphises and
//! allocates nothing. `(req, res)` is the opposite, and is the adapter.

use super::*;

members! {
    "http" {
        fn createServer(Str) -> Str = Lower::Todo;
        fn request(Str, Str) -> Str = Lower::Todo;
    }

    "Response.prototype" {
        fn text() -> (Promise<Str>) = Lower::Todo;
        fn json() -> (Promise<Str>) = Lower::Todo;
    }
}
