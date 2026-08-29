//! `node:http`, and the Web-standard surface that is the real one.
//!
//! WinterTC's Minimum Common API (ECMA-429) is what settles the shape of the
//! objects: `Request`, `Response` and `Headers` are on the required list, along
//! with `fetch`, `URL` and the streams. What it does not settle is how a server
//! is started, and that is not an oversight to be worked around: TC55's Sockets
//! API proposal is explicit that it covers connecting and not listening, and
//! every runtime that serves HTTP spells the entry point itself, as
//! `Bun.serve`, `Deno.serve` or a default export with a `fetch` on it.
//!
//! So `serve` is ours, and it takes the argument shape those three agree on: a
//! handler from a request to a response. That handler is a pure function with
//! no mutable response object and no event state machine, which is what
//! monomorphises and what lets the runtime build nothing a handler does not
//! read. `(req, res)` is the opposite, and node's own surface is declared here
//! and not built, so a program reaching for `createServer` is told so by name.
//!
//! What the request costs is the point of the design. A `Request`'s method,
//! target and headers are slices into the loop's read buffer rather than
//! strings, and `req.method` is what turns one into a string; a handler that
//! answers a constant allocates nothing at all. That is measured against bun in
//! `benchmarks/server/`, and bun's own issue tracker names the same thing as
//! the gap between `Bun.serve` and the uWebSockets under it: the Web objects
//! get built whether or not anything reads them.

use super::*;

members! {
    "http" {
        // Port zero asks the kernel for one, and `server.port` is what it gave.
        // The host defaults to loopback for the same reason `net/promises`
        // does: a server that answers the whole network by accident is a worse
        // mistake than one that has to be told to.
        // The handler answers a `Response` or a promise of one, which is one
        // signature rather than two because `Awaitable` is a type. The runtime
        // is told nothing extra: a `Response` and a promise each carry a kind
        // word, so the call site sees which came back and either renders it or
        // waits. A handler that answers directly costs no promise and no task,
        // which is what the plaintext benchmark measures.
        opt2 serve(Num, (Fn(Request) -> (Await<Response>)), Str) -> (Promise<Server>) =
            Lower::Rt("ts_serve", &[AtOr(2, S("127.0.0.1")), At(0), At(1)]);

        // Node's own. `createServer` hands a request and a mutable response to
        // a callback and every one of its methods is an event away from the
        // last; it is an adapter over the surface above rather than a second
        // implementation, and it is not written yet.
        fn createServer((Fn(Request) -> Void)) -> Void = Lower::Todo;
        fn request(Str) -> Void = Lower::Todo;
        fn get(Str) -> Void = Lower::Todo;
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
        prop method() -> Str = Lower::Rt("ts_msg_method", &[Recv]);
        prop url() -> Str = Lower::Rt("ts_msg_url", &[Recv]);
        prop headers() -> Headers = Lower::Rt("ts_msg_headers", &[Recv]);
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
        fn bytes() -> (Promise<Bytes>) = Lower::Rt("ts_msg_bytes", &[Recv]);
        // Reading a body disturbs it, which the standard says in terms of the
        // stream underneath and both engines agree on: a second read is a
        // rejected promise, and this is how a program asks before it makes
        // one. A message with no body is never disturbed.
        prop bodyUsed() -> Bool = Lower::Rt("ts_msg_body_used", &[Recv]);

        // Declared and not built: this one answers a value whose type is not
        // known ahead of time, which is what `JSON.parse` is and what this
        // compiler refuses to have. It waits on that decision.
        fn json() -> (Promise<Str>) = Lower::Todo;
    }

    "Response.prototype" {
        prop status() -> Num = Lower::Rt("ts_msg_status", &[Recv]);
        prop headers() -> Headers = Lower::Rt("ts_msg_headers", &[Recv]);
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
        fn bytes() -> (Promise<Bytes>) = Lower::Rt("ts_msg_bytes", &[Recv]);
        prop bodyUsed() -> Bool = Lower::Rt("ts_msg_body_used", &[Recv]);

        fn json() -> (Promise<Str>) = Lower::Todo;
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

        // Appending keeps both values under one name, which needs the row list
        // to answer more than one; `get` then joins them with a comma. Nothing
        // reads two yet, so this says so rather than dropping the first.
        fn append(Str, Str) -> Void = Lower::Todo;
        fn getSetCookie() -> ([Str]) = Lower::Todo;
    }
}
