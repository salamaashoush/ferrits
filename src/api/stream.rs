//! `node:stream`, and the web streams that should be the real ones.
//!
//! Web streams have the simpler contract and are what `fetch` needs anyway, so
//! they are the primitive and node's shape is the adapter.

use super::*;

members! {
    "stream" {
        fn pipeline(Str, Str) -> Str = Lower::Todo;
    }

    "ReadableStream.prototype" {
        fn getReader() -> Str = Lower::Todo;
        fn cancel() -> Str = Lower::Todo;
    }

    "WritableStream.prototype" {
        fn getWriter() -> Str = Lower::Todo;
        fn close() -> Str = Lower::Todo;
    }
}
