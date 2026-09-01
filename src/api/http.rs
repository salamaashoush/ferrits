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

/// What `server.address()` answers, which is the record `net` uses too.
fn http_address(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "AddressInfo")
}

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

        // Node's own, which is an adapter over the surface above rather than a
        // second implementation. The request listener is handed a message to
        // read and a response to fill in, and finishing the second settles the
        // promise `serve`'s own parking, ordering and batching already handle.
        opt0 createServer((Fn(IncomingMessage, ServerResponse) -> Void)) -> HttpServer =
            Lower::Custom(crate::build::lower::http::create_server);
        // The client half, which needs a client: an HTTP/1.1 request writer, a
        // response parser, and pooling so it is not one socket per request.
        fn request(Str) -> Void = Lower::Todo;
        fn get(Str) -> Void = Lower::Todo;
    }

    // Node's own server, which is the same `TsHttp` `Server` is. A program
    // uses one shape or the other and the runtime refuses the mix by name: a
    // server started with `serve` answers its handler and has no listeners.
    "http.Server.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        opt1 listen(Num, Str, Str) -> Self =
            Lower::Custom(crate::build::lower::http::listen);
        fn address() -> _ from http_address =
            Lower::Rt("ts_http_address_info", &[Recv, Ops]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_http_close", &[Recv]);
    }

    // What a request listener reads. Node's `IncomingMessage`, which is the
    // same object a `Request` is: `headers` is a plain record here and a
    // `Headers` there, which is node's difference rather than this one's.
    "http.IncomingMessage.prototype" {
        prop method() -> Str = Lower::Rt("ts_msg_method", &[Recv]);
        prop url() -> Str = Lower::Rt("ts_msg_url", &[Recv]);
        prop headers() -> (Record<Str>) = Lower::Rt("ts_msg_header_record", &[Recv]);
        // The body, which node reads as a stream: `data` then `end`, delivered
        // after the request listener has returned. `src/api/event.rs` carries
        // what each hands over.
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        // Declared and not built. It would make a `data` chunk a string rather
        // than the bytes, which is a second type for one event and a decision
        // about how a listener's parameter is spelled; answering it wrongly is
        // a chunk that prints as `<Buffer ...>` under node and as a string
        // here.
        fn setEncoding(Str) -> Self = Lower::Todo;
    }

    // What it fills in. Nothing here sends anything until `end`, which is what
    // makes one write per response possible: the head is decided by then.
    "http.ServerResponse.prototype" {
        set statusCode(Num) -> Void = Lower::Rt("ts_res_status", &[Recv, At(0)]);
        prop statusCode() -> Num = Lower::Rt("ts_msg_status", &[Recv]);
        // Node's second argument is an object of headers. An object literal
        // is a layout rather than a record here, so a member taking one is
        // what that waits on; a program that writes it gets an error naming
        // the arity rather than a header set that quietly did nothing.
        fn writeHead(Num) -> Self = Lower::Custom(crate::build::lower::http::write_head);
        fn setHeader(Str, Str) -> Void =
            Lower::Rt("ts_res_set_header", &[Recv, At(0), At(1)]);
        fn getHeader(Str) -> (Null<Str>) =
            Lower::Rt("ts_res_get_header", &[Recv, At(0)]);
        fn write(Str) -> Void = Lower::Rt("ts_res_write", &[Recv, At(0)]);
        opt0 end(Str) -> Void = Lower::Custom(crate::build::lower::http::end);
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

        // Appending keeps both values. Every name but `Set-Cookie` becomes one
        // row joined by a comma, which is what the field grammar says a
        // repeated field means; `Set-Cookie` stays several rows, because its
        // value may hold a comma in a date and two of them joined cannot be
        // taken apart again. `getSetCookie` is how those are read.
        fn append(Str, Str) -> Void =
            Lower::Rt("ts_headers_append", &[Recv, At(0), At(1)]);
        fn getSetCookie() -> ([Str]) = Lower::Rt("ts_headers_set_cookie", &[Recv]);
    }
}
