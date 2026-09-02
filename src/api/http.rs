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
        // Node's own client, which hands the program a request rather than a
        // promise: it is written into, ended, and answers through a `response`
        // event. `fetch` is the same machinery under the Web surface, and
        // `runtime/httpc.c` is the one implementation of both.
        //
        // The options are read where they are written, so `method` and
        // `headers` are checked at compile time. `get` is `request` with the
        // body ended for you, which is the whole of node's difference.
        opt1 request(Str, _) -> ClientRequest =
            Lower::Custom(crate::build::lower::httpc::client_request);
        opt1 get(Str, _) -> ClientRequest =
            Lower::Custom(crate::build::lower::httpc::client_request);

        // The reason phrase for every code node has one for, keyed by the code
        // written out. Built from the same table the status line is written
        // from, so the two cannot disagree.
        prop STATUS_CODES() -> (Record<Str>) =
            Lower::Rt("ts_http_status_codes", &[]);
        // The methods node's parser accepts, sorted as node sorts them. This
        // server takes any token as a method, so the list is node's rather
        // than anything derived here.
        prop METHODS() -> ([Str]) = Lower::Rt("ts_http_methods", &[]);
        // What node reads before it answers 431, and what this server's own
        // limit is.
        prop maxHeaderSize() -> Num = Lower::Const(I(16384));
        // Both answer nothing and throw where the argument is not one, which
        // is what node's do: a name is a token and a value carries no control
        // character but a horizontal tab.
        fn validateHeaderName(Str) -> Void =
            Lower::Rt("ts_http_validate_header_name", &[At(0)]);
        fn validateHeaderValue(Str, Str) -> Void =
            Lower::Rt("ts_http_validate_header_value", &[At(0), At(1)]);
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
        // What the peer spoke, which is not what this serves: a client that
        // sent `HTTP/1.0` is `"1.0"` here.
        prop httpVersion() -> Str = Lower::Rt("ts_msg_http_version", &[Recv]);
        // Whether the body is all here, which is false only inside a handler
        // called before the last of it arrived.
        prop complete() -> Bool = Lower::Rt("ts_msg_complete", &[Recv]);
        // The wire's own rows: its case, its order, repeats kept apart, and a
        // flat array of name and value rather than pairs. `headers` above is
        // the folded and joined view of the same rows.
        prop rawHeaders() -> ([Str]) = Lower::Rt("ts_msg_raw_headers", &[Recv]);
        // What a client's answer carries and a server's request does not. They
        // are one object under one surface here, exactly as node's
        // `IncomingMessage` is: node leaves them undefined on a request and
        // this answers the zero and the empty string a message nobody gave
        // either.
        prop statusCode() -> Num = Lower::Rt("ts_msg_status", &[Recv]);
        prop statusMessage() -> Str = Lower::Rt("ts_msg_status_text", &[Recv]);
        // The body, which node reads as a stream: `data` then `end`, delivered
        // after the request listener has returned. `src/api/event.rs` carries
        // what each hands over.
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        // It would make a `data` chunk a string rather than the bytes, which
        // is the *type* of a listener's parameter decided by a call that runs
        // before the listener is registered. The listener is compiled with one
        // parameter type; a chunk that arrives as a string where the body was
        // built for bytes prints as a string under this and `<Buffer ...>`
        // under node, or the other way round, and neither is a gap.
        fn setEncoding(Str) -> Self = Lower::Refused(
            "this decides the type of a `data` listener's parameter, and that \
             listener is compiled before the call runs: a chunk is the bytes \
             here. `new TextDecoder().decode(chunk)` is the string, at the point \
             the program wants one");
    }

    // What it fills in. Nothing here sends anything until `end`, which is what
    // makes one write per response possible: the head is decided by then.
    "http.ServerResponse.prototype" {
        set statusCode(Num) -> Void = Lower::Rt("ts_res_status", &[Recv, At(0)]);
        prop statusCode() -> Num = Lower::Rt("ts_msg_status", &[Recv]);
        // The reason phrase on the status line. Node answers the empty string
        // until something sets one, and sends the status's own where none was
        // set; `Response.statusText` is the same field read through the Web
        // surface.
        prop statusMessage() -> Str = Lower::Rt("ts_res_status_message", &[Recv]);
        set statusMessage(Str) -> Void =
            Lower::Rt("ts_res_set_status_message", &[Recv, At(0)]);
        // All three of node's shapes: a status, a status and a reason, and
        // either with an object of headers written out at the call. The
        // headers are read where they are written, so a name is a constant and
        // a value is an ordinary expression.
        opt1 writeHead(Num, _, _) -> Self =
            Lower::Custom(crate::build::lower::http::write_head);
        fn setHeader(Str, Str) -> Void =
            Lower::Rt("ts_res_set_header", &[Recv, At(0), At(1)]);
        fn getHeader(Str) -> (Null<Str>) =
            Lower::Rt("ts_res_get_header", &[Recv, At(0)]);
        fn hasHeader(Str) -> Bool = Lower::Rt("ts_res_has_header", &[Recv, At(0)]);
        fn removeHeader(Str) -> Void =
            Lower::Rt("ts_res_remove_header", &[Recv, At(0)]);
        // Folded, because a field name is case-insensitive and the names of an
        // object are not. `getHeaders` is the same object `req.headers` is.
        fn getHeaderNames() -> ([Str]) = Lower::Rt("ts_res_header_names", &[Recv]);
        fn getHeaders() -> (Record<Str>) = Lower::Rt("ts_res_headers", &[Recv]);
        // Whether the head has gone. Nothing goes out before `end` here, which
        // is what makes one write per response possible, so this is false
        // until the response is finished and node's is false until the head is
        // written: the same moment for every response this server sends.
        prop headersSent() -> Bool = Lower::Rt("ts_res_headers_sent", &[Recv]);
        prop writableEnded() -> Bool = Lower::Rt("ts_res_writable_ended", &[Recv]);
        // Appending makes `getHeader` answer an array for that name and
        // `getHeaders` hold one, which is `string | string[]`: a union this
        // compiler does not have, and one that would change the type of every
        // other `getHeader` in the program. A `Headers` joins instead, and
        // answering the join under a name node also has would be a different
        // value rather than a missing one.
        fn appendHeader(Str, Str) -> Void = Lower::Refused(
            "appending makes `getHeader` answer `string | string[]`, which is a \
             union this compiler does not have and which would change what every \
             other `getHeader` in the program answers. `setHeader(name, a + \", \
             \" + b)` is the join, written where the program means it");
        // Node's sends the head now; nothing goes out here before `end`, which
        // is what makes one write per response possible, so there is nothing to
        // send early. A no-op would make `headersSent` say the head had gone
        // when it had not, which is a wrong answer rather than a missing one.
        fn flushHeaders() -> Void = Lower::Refused(
            "nothing goes out here before `end`, which is what lets a response \
             be one write, so there is no head to send early. A no-op would make \
             `headersSent` say the head had gone when it had not");
        // A string or bytes, which are the same body written two ways.
        fn write(_) -> Void = Lower::Custom(crate::build::lower::http::write);
        opt0 end(_) -> Void = Lower::Custom(crate::build::lower::http::end);
    }

    // What a program writes a request into, and asks about it.
    "http.ClientRequest.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        // The head, until `end` sends it. Reading one back is the same
        // `Headers` a response's is, so `get`, `has` and `delete` are already
        // there and nothing is repeated here.
        prop headers() -> Headers = Lower::Rt("ts_creq_headers", &[Recv]);
        fn setHeader(Str, Str) -> Void =
            Lower::Custom(crate::build::lower::httpc::creq_set_header);
        fn getHeader(Str) -> (Null<Str>) =
            Lower::Custom(crate::build::lower::httpc::creq_get_header);
        fn removeHeader(Str) -> Void =
            Lower::Custom(crate::build::lower::httpc::creq_remove_header);
        // A string or bytes, which are the same body written two ways.
        fn write(_) -> Void = Lower::Custom(crate::build::lower::httpc::creq_write);
        opt0 end(_) -> Void = Lower::Custom(crate::build::lower::httpc::creq_end);
        // Giving up on a request in flight, which fails it rather than leaving
        // a connection nobody is reading.
        fn destroy() -> Void = Lower::Rt("ts_creq_destroy", &[Recv]);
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
        // Two responses over one body, so both may be read. A body that has
        // been read cannot be cloned.
        fn clone() -> Request = Lower::Rt("ts_msg_clone", &[Recv]);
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

        // The document, which is an `unknown` because that is what a value
        // that came from outside the program is: the six shapes `ty.rs` names,
        // narrowed by `typeof`, `Array.isArray` or a comparison with `null`.
        // A body that will not parse is a rejection carrying node's
        // `SyntaxError` rather than a throw, which is why the runtime has a
        // parse that answers instead of raising.
        fn json() -> (Promise<Unknown>) = Lower::Rt("ts_msg_json", &[Recv]);
        // The same bytes under the object that owns them rather than under a
        // view of them, which is the whole difference from `bytes()`.
        fn arrayBuffer() -> (Promise<ArrayBuffer>) =
            Lower::Rt("ts_msg_array_buffer", &[Recv]);
        // Declared and not built: each needs a type this compiler does not
        // have. A `Blob` is bytes plus a media type and a slice that shares
        // them; `FormData` is a multipart encoder over a multi-map whose
        // values are strings or blobs.
        // `blob()`, which is `bytes()` with the message's own `content-type`
        // on it. The standard says exactly that, so there is no second rule
        // here about which type a blob made out of a body has.
        fn blob() -> (Promise<Blob>) = Lower::Rt("ts_msg_blob", &[Recv]);
        fn formData() -> _ = Lower::Refused(
            "`FormData` is a multi-map whose values are a string or a `Blob`, \
             which is a union this compiler does not have, over a multipart \
             parser that has to be written. `text()` and `bytes()` are the body \
             this build hands over");
    }

    "Response.prototype" {
        prop status() -> Num = Lower::Rt("ts_msg_status", &[Recv]);
        prop headers() -> Headers = Lower::Rt("ts_msg_headers", &[Recv]);
        // Whether the status is in the two hundreds, which is the standard's
        // range rather than something a program should be writing out.
        prop ok() -> Bool = Lower::Rt("ts_msg_ok", &[Recv]);
        // The reason phrase, which is the one the wire carried where a client
        // read it and the status's own otherwise. It is not derivable: node
        // answers the empty string for a code it has no phrase for.
        prop statusText() -> Str = Lower::Rt("ts_msg_status_text", &[Recv]);
        // Where the response came from, which is the end of the redirect
        // chain rather than what the program asked for, and whether following
        // one is how it got here.
        prop url() -> Str = Lower::Rt("ts_msg_url", &[Recv]);
        prop redirected() -> Bool = Lower::Rt("ts_msg_redirected", &[Recv]);
        // `default` for a response the program built, `basic` for one a client
        // fetched and `error` for `Response.error()`. The other two the
        // standard names, `cors` and `opaque`, are a browser's answer to a
        // cross-origin policy that has no meaning outside one.
        prop type() -> Str = Lower::Rt("ts_msg_type", &[Recv]);
        // Two responses over one body, so both may be read. A body that has
        // been read cannot be cloned, which is what stops a program cloning
        // its way around `bodyUsed`.
        fn clone() -> Response = Lower::Rt("ts_msg_clone", &[Recv]);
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

        fn json() -> (Promise<Unknown>) = Lower::Rt("ts_msg_json", &[Recv]);
        fn arrayBuffer() -> (Promise<ArrayBuffer>) =
            Lower::Rt("ts_msg_array_buffer", &[Recv]);
        // `blob()`, which is `bytes()` with the message's own `content-type`
        // on it. The standard says exactly that, so there is no second rule
        // here about which type a blob made out of a body has.
        fn blob() -> (Promise<Blob>) = Lower::Rt("ts_msg_blob", &[Recv]);
        fn formData() -> _ = Lower::Refused(
            "`FormData` is a multi-map whose values are a string or a `Blob`, \
             which is a union this compiler does not have, over a multipart \
             parser that has to be written. `text()` and `bytes()` are the body \
             this build hands over");
    }

    // The statics, which build a response rather than answer about one.
    "Response" {
        // A network error, which is what a program tells from a server's own
        // answer: status zero, so `ok` is false because zero is not in the
        // range rather than by a second rule.
        fn error() -> Response = Lower::Rt("ts_response_error", &[]);
        // One of the five statuses the standard names, and a `RangeError` for
        // anything else rather than a redirect nobody would follow.
        opt1 redirect(Str, Num) -> Response =
            Lower::Rt("ts_response_redirect", &[At(0), AtOr(1, I(302))]);
        // `Response.json(value)`, which is `JSON.stringify` and a media type.
        // It is `Custom` because the stringify is emitted where the call is,
        // walking the argument's type rather than a value, which is what the
        // writer beside it already does.
        // `_` for both, because the table has nothing true to say about
        // either: the value is whatever the program is serialising, and the
        // init is an object read where it is written. Declaring `Opts` would
        // check both against `unknown` and refuse every value that is not one
        // of its six shapes, which is most of what a program serialises.
        opt1 json(_, _) -> Response =
            Lower::Custom(crate::build::lower::httpc::response_json);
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

        // Iteration, in the order the standard puts it: sorted by name, with
        // the name folded, a repeat joined by a comma and `set-cookie` a row
        // at a time. That order is not the one rows were added in, so it is a
        // sort here rather than a walk; `runtime/http.c` carries why it cannot
        // be the stored order.
        //
        // Arrays rather than iterators. An entry is a two-element array
        // because a tuple is a layout the compiler owns and the runtime has
        // never seen one, and `for (const [k, v] of h.entries())` destructures
        // either the same way.
        // `entries()` with the pair the other way round and a call per row.
        // The value comes first and the name second, which reads backwards and
        // is what the standard says; node hands the `Headers` itself as a
        // third argument and a callback here declares the two it uses.
        fn forEach((Fn(Str, Str) -> Void)) -> Void =
            Lower::Rt("ts_headers_for_each", &[Recv, At(0)]);
        fn keys() -> ([Str]) = Lower::Rt("ts_headers_keys", &[Recv]);
        fn values() -> ([Str]) = Lower::Rt("ts_headers_values", &[Recv]);
        fn entries() -> ([[Str]]) = Lower::Rt("ts_headers_entries", &[Recv]);
    }
}
