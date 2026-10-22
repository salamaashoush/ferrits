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

use std::sync::Arc;
use super::*;

/// What `server.address()` answers, which is the record `net` uses too.
fn http_address(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "AddressInfo")
}

/// `formData()` answers a `FormData` whose entries are a string or a `File`,
/// the union the constructor interns.
fn form_data_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Ty::Sum(value) = r.intern_sum(vec![Ty::Str, Ty::File]) else {
        return Err("a FormData's entry union could not be made".into());
    };
    Ok(Ty::Promise(Arc::new(Ty::FormData(value))))
}

/// The handler `serve` takes, in either of its shapes.
fn serve_handler() -> Ty {
    Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Request], Ty::Awaitable(Arc::new(Ty::Response)))))
}

/// What `serve`'s arguments are typed against: its options as one object,
/// or a port, the handler and a host.
pub fn serve_params(_: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    vec![Ty::Class("@rec ServeOptions".into()), serve_handler(), Ty::Str]
}

fn serve_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let server = Ty::Promise(Arc::new(Ty::Server));
    match args.first().map(Ty::inner) {
        Some(Ty::Num) => {
            if !(2..=3).contains(&args.len()) {
                return Err("`serve` takes a port, a handler and optionally a host".into());
            }
            if !r.compatible(&args[1], &serve_handler()) {
                return Err(format!("`serve`'s handler takes a `Request` and answers a `Response` or a promise of one, and this is a `{}`", r.show(&args[1])));
            }
            if args.get(2).is_some_and(|h| !h.inner().is_str()) {
                return Err("`serve`'s host is a string".into());
            }
            Ok(server)
        }
        Some(Ty::Shape(_) | Ty::Class(_)) if args.len() == 1 => {
            let want = record::ty(r, "ServeOptions")?;
            if !r.compatible(&args[0], &want) {
                return Err(format!(
                    "`serve`'s options are `port`, `hostname`, `fetch` and `workers`, and this is a `{}`",
                    r.show(&args[0])
                ));
            }
            Ok(server)
        }
        _ => Err("`serve` takes its options as one object, or a port and a handler".into()),
    }
}

/// What `request` and `get` type a callback against.
///
/// Whichever of the two positions it was written in: node's `(url, callback)`
/// and `(url, options, callback)` put it second or third. An options object
/// in either position takes no hint from a function type, so hinting both is
/// safe.
///
/// The result is `Never`, which is the hint's way of saying the body decides:
/// a hint answering `void` is filtered out as the table saying nothing.
pub fn client_request_params(_: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    let callback = || {
        Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::IncomingMessage], Ty::Never)))
    };
    vec![Ty::Void, callback(), callback()]
}

/// The options node's client reads, with what each has to be, and the ones
/// this client does not read, each with why. Shared with `node:https`, whose
/// request adds the record layer's own.
pub const CLIENT_OPTIONS: &[(&str, ClientOption)] = &[
    ("protocol", ClientOption::Str),
    ("host", ClientOption::Str),
    ("hostname", ClientOption::Str),
    ("port", ClientOption::Port),
    ("path", ClientOption::Str),
    ("method", ClientOption::Str),
    ("headers", ClientOption::Headers),
    ("auth", ClientOption::Str),
    ("timeout", ClientOption::Num),
    ("signal", ClientOption::Signal),
    ("agent", ClientOption::Agent),
    ("setHost", ClientOption::Bool),
    ("defaultPort", ClientOption::Port),
    ("family", ClientOption::Refused(
        "`family` chooses between the addresses a name resolves to, and the \
         connector here takes the first the resolver answers; write the \
         address instead of the name",
    )),
    ("socketPath", ClientOption::Refused(
        "`socketPath` is a request over a Unix domain socket, and the client \
         here opens TCP connections only",
    )),
    ("localAddress", ClientOption::Refused(
        "`localAddress` binds the connection's own end before it connects, \
         and the connector here does not take an address to bind",
    )),
    ("localPort", ClientOption::Refused(
        "`localPort` binds the connection's own end before it connects, and \
         the connector here does not take a port to bind",
    )),
    ("lookup", ClientOption::Refused(
        "`lookup` replaces the resolver with a function, and names here go \
         through `dns.lookup` and nothing else",
    )),
    ("createConnection", ClientOption::Refused(
        "`createConnection` hands the request a socket the program opened, and \
         a request here opens its own",
    )),
    ("insecureHTTPParser", ClientOption::Refused(
        "`insecureHTTPParser` accepts a response head the grammar rejects, and \
         the parser here has no lenient mode",
    )),
    ("joinDuplicateHeaders", ClientOption::Refused(
        "`joinDuplicateHeaders` joins a repeated field with `, `, which is what \
         `res.headers` already answers for every name but `set-cookie`",
    )),
    ("maxHeaderSize", ClientOption::Refused(
        "`maxHeaderSize` is the size of head this client reads before it gives \
         up, which is 16 KB here and not a setting",
    )),
    ("uniqueHeaders", ClientOption::Refused(
        "`uniqueHeaders` names the fields that may not repeat, and a field \
         written twice in an object literal is already one field",
    )),
    ("highWaterMark", ClientOption::Refused(
        "`highWaterMark` sizes the body's buffer, and the body here arrives \
         through `data` as it lands rather than through a buffer of a size",
    )),
];

/// What a client option has to be.
#[derive(Clone, Copy)]
pub enum ClientOption {
    Str,
    Num,
    Bool,
    /// A number or a string holding one, which is what node accepts.
    Port,
    /// An object written out at the call or a `Headers`.
    Headers,
    Signal,
    /// `false`, written out, or an `Agent`.
    Agent,
    /// A `SecureContext` the program built.
    Context,
    /// Node reads it and this client does not, for the reason given.
    Refused(&'static str),
}

/// The options object at argument `at`, checked field by field against the
/// two lists: node's client's own and whatever the caller adds.
pub fn check_client_options(
    r: &dyn Ret,
    at: usize,
    member: &str,
    extra: &[(&str, ClientOption)],
) -> Result<(), String> {
    let Some(arg) = r.args().get(at) else { return Ok(()) };
    let Ty::Shape(i) = arg.inner() else {
        return Err(format!(
            "`{member}` takes its options as an object written out at the call, \
             and this is a `{arg}`"
        ));
    };
    let read = |name: &str| {
        extra.iter().chain(CLIENT_OPTIONS.iter()).find(|(n, _)| *n == name).map(|(_, o)| *o)
    };
    let readable = || {
        extra
            .iter()
            .chain(CLIENT_OPTIONS.iter())
            .filter(|(_, o)| !matches!(o, ClientOption::Refused(_)))
            .map(|(n, _)| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    for f in r.fields_of(*i) {
        let Some(option) = read(&f.name) else {
            return Err(format!(
                "`{member}` here reads {}, and this object has a `{}`",
                readable(),
                f.name
            ));
        };
        let ok = match option {
            ClientOption::Refused(why) => return Err(format!("`{member}`'s `{}`: {why}", f.name)),
            ClientOption::Str => f.ty.inner().is_str(),
            ClientOption::Num => f.ty.inner() == &Ty::Num,
            ClientOption::Bool => f.ty.inner().is_bool(),
            ClientOption::Port => f.ty.inner() == &Ty::Num || f.ty.inner().is_str(),
            ClientOption::Headers => matches!(f.ty.inner(), Ty::Shape(_) | Ty::Headers),
            ClientOption::Signal => f.ty.inner() == &Ty::Signal,
            // A sum is `Agent | false`, which the lowering reads the tag of;
            // a `boolean` is `false` written out, which the lowering holds
            // it to.
            ClientOption::Agent => matches!(f.ty.inner(), Ty::BoolLit(false) | Ty::Bool | Ty::Agent | Ty::Sum(_)),
            ClientOption::Context => f.ty.inner() == &Ty::SecureContext,
        };
        if !ok {
            let want = match option {
                ClientOption::Str => "a string",
                ClientOption::Num => "a number",
                ClientOption::Bool => "a boolean",
                ClientOption::Port => "a port number",
                ClientOption::Headers => "an object written out at the call or a `Headers`",
                ClientOption::Signal => "an `AbortSignal`",
                ClientOption::Agent => "`false`, written out, or an `Agent`",
                ClientOption::Context => "a `SecureContext`",
                ClientOption::Refused(_) => unreachable!(),
            };
            return Err(format!("`{member}`'s `{}` is {want}, and this is a `{}`", f.name, f.ty));
        }
    }
    Ok(())
}

/// `request(url[, options][, callback])` and `request(options[, callback])`,
/// which is one rule for both modules: the options are checked against the
/// list above plus whatever the module adds.
pub fn client_request_ty_with(
    r: &mut dyn Ret,
    member: &str,
    extra: &[(&str, ClientOption)],
) -> Result<Ty, String> {
    let args = r.args();
    if args.is_empty() || args.len() > 3 {
        return Err(format!("`{member}` takes a URL or an options object, then optionally options and a callback"));
    }
    let is_fn = |t: &Ty| matches!(t.inner(), Ty::Fn(_));
    let first_is_options = matches!(args[0].inner(), Ty::Shape(_));
    if !first_is_options && !args[0].inner().is_str() && args[0].inner() != &Ty::Url {
        return Err(format!(
            "`{member}` takes a URL, as a string or a `URL`, or its options written out, \
             and this is a `{}`",
            args[0]
        ));
    }
    let options_at = if first_is_options { Some(0) } else if args.get(1).is_some_and(|t| matches!(t.inner(), Ty::Shape(_))) { Some(1) } else { None };
    if let Some(at) = options_at {
        check_client_options(r, at, member, extra)?;
    }
    let callback_at = options_at.map_or(1, |at| at + 1);
    for (i, t) in args.iter().enumerate().skip(1) {
        if Some(i) == options_at { continue; }
        if i != callback_at || !is_fn(t) {
            return Err(format!(
                "`{member}`'s argument {} is {}, and this is a `{t}`",
                i + 1,
                if i == callback_at { "the callback" } else { "one too many" }
            ));
        }
    }
    Ok(Ty::ClientRequest)
}

fn client_request_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    client_request_ty_with(r, "request", &[])
}

/// `new Agent({ ... })`'s options, checked field by field. The names node
/// reads and this pool honours, each with its type; the rest of node's are
/// refused with why.
pub fn check_agent_options(fields: &[crate::infer::Field]) -> Result<(), String> {
    for f in fields {
        let ok = match f.name.as_str() {
            "keepAlive" => f.ty.inner().is_bool(),
            "keepAliveMsecs" | "maxSockets" | "maxFreeSockets" | "maxTotalSockets" | "timeout" => {
                f.ty.inner() == &Ty::Num
            }
            "scheduling" => f.ty.inner().is_str(),
            "family" => {
                return Err("`family` chooses between the addresses a name resolves to, and the connector here tries each in turn; write the address instead of the name".into());
            }
            "localAddress" => {
                return Err("`localAddress` binds the connection's own end before it connects, and the connector here does not take an address to bind".into());
            }
            "lookup" => {
                return Err("`lookup` replaces the resolver with a function, and names here go through `dns.lookup` and nothing else".into());
            }
            other => {
                return Err(format!(
                    "`new Agent` here reads `keepAlive`, `keepAliveMsecs`, `maxSockets`, \
                     `maxFreeSockets`, `maxTotalSockets`, `timeout` and `scheduling`, and \
                     this object has a `{other}`"
                ));
            }
        };
        if !ok {
            return Err(format!("`new Agent`'s `{}` is a `{}` here", f.name, f.ty));
        }
    }
    Ok(())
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
        //
        // Or its options written as one object, `serve({ port, hostname,
        // fetch })`, which is the shape a fetch handler is usually served in.
        opt1 serve(_, _, _) -> _ hint serve_params from serve_ty =
            Lower::Custom(crate::build::lower::http::serve);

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
        // All three of node's shapes: `(url[, options][, callback])` and
        // `(options[, callback])`. The options are read where they are
        // written, so `method` and `headers` are checked at compile time, and
        // the callback is a one-time `response` listener. `get` is `request`
        // with the body ended for you, which is the whole of node's
        // difference.
        opt1 request(_, _, _) -> _ hint client_request_params from client_request_ty =
            Lower::Custom(crate::build::lower::httpc::client_request);
        opt1 get(_, _, _) -> _ hint client_request_params from client_request_ty =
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
        // The pool every request shares unless given another: node's keeps
        // connections alive since 19, and so does this.
        prop globalAgent() -> Agent = Lower::Rt("ts_agent_global", &[Const(B(false))]);
        // Both answer nothing and throw where the argument is not one, which
        // is what node's do: a name is a token and a value carries no control
        // character but a horizontal tab.
        fn validateHeaderName(Str) -> Void =
            Lower::Rt("ts_http_validate_header_name", &[At(0)]);
        fn validateHeaderValue(Str, Str) -> Void =
            Lower::Rt("ts_http_validate_header_value", &[At(0), At(1)]);
    }

    // A connection pool and the policy over it, which `runtime/httpc.c`
    // keeps per agent: how many connections one origin may have open at
    // once, how many idle ones are kept, whether they are kept at all, and
    // how they are chosen. Each is readable and the bounds are writable, as
    // node's are.
    "http.Agent.prototype" {
        prop keepAlive() -> Bool = Lower::Rt("ts_agent_keep_alive", &[Recv]);
        prop keepAliveMsecs() -> Num = Lower::Rt("ts_agent_keep_alive_msecs", &[Recv]);
        prop maxSockets() -> Num = Lower::Rt("ts_agent_max_sockets", &[Recv]);
        set maxSockets(Num) -> Void = Lower::Rt("ts_agent_set_max_sockets", &[Recv, At(0)]);
        prop maxFreeSockets() -> Num = Lower::Rt("ts_agent_max_free", &[Recv]);
        set maxFreeSockets(Num) -> Void = Lower::Rt("ts_agent_set_max_free", &[Recv, At(0)]);
        prop maxTotalSockets() -> Num = Lower::Rt("ts_agent_max_total", &[Recv]);
        set maxTotalSockets(Num) -> Void = Lower::Rt("ts_agent_set_max_total", &[Recv, At(0)]);
        prop timeout() -> Num = Lower::Rt("ts_agent_timeout", &[Recv]);
        prop scheduling() -> Str = Lower::Rt("ts_agent_scheduling", &[Recv]);
        prop protocol() -> Str = Lower::Rt("ts_agent_protocol", &[Recv]);
        prop defaultPort() -> Num = Lower::Rt("ts_agent_default_port", &[Recv]);
        // Closes the idle connections; the ones in use finish their request
        // and are not kept.
        fn destroy() -> Void = Lower::Rt("ts_agent_destroy", &[Recv]);
        // Node's three tables of sockets and pending requests, keyed by
        // origin. What they hold are `net.Socket`s and `ClientRequest`s the
        // pool owns, and handing those out would let a program read a
        // connection another request is on; the counts are what a program
        // reads them for.
        prop sockets() -> _ = Lower::Refused(
            "the pool's sockets are the connections its requests are on, and a \
             program handed one could read another request's answer; `maxSockets` \
             and `maxFreeSockets` are the bounds and `destroy` closes the idle ones");
        prop freeSockets() -> _ = Lower::Refused(
            "the pool's idle connections are its own; `maxFreeSockets` bounds them \
             and `destroy` closes them");
        prop requests() -> _ = Lower::Refused(
            "the requests waiting for a connection are the pool's own; `maxSockets` \
             is what makes any wait");
        fn getName(_) -> Str = Lower::Refused(
            "`getName` spells the pool's key for an options object, which is the \
             pool's own business: node's is `host:port:localAddress:family`");
        fn createConnection(_, _) -> _ = Lower::Refused(
            "the connection an agent opens is the socket layer's, not a function a \
             program supplies");
        fn keepSocketAlive(NetSocket) -> Bool = Lower::Refused(
            "whether an idle connection is kept is the agent's `keepAlive` and \
             `maxFreeSockets`, decided in the pool");
        fn reuseSocket(NetSocket, ClientRequest) -> Void = Lower::Refused(
            "a pooled connection is reused by the pool; nothing here hands one out");
        fn addRequest(ClientRequest, _) -> Void = Lower::Refused(
            "a request is on its agent from the `agent` option at the call");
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
        // Node's: no more connections are accepted, the idle ones close now
        // and the busy ones once they have answered, and `close` fires when
        // the last has gone. The callback is a one-time `close` listener.
        opt0 close(_) -> Self = Lower::Custom(crate::build::lower::http::close);
        // The two halves of `close` as calls of their own: every connection,
        // or only the ones with nothing in flight.
        fn closeAllConnections() -> Void =
            Lower::Rt("ts_http_close_connections", &[Recv, Const(B(false))]);
        fn closeIdleConnections() -> Void =
            Lower::Rt("ts_http_close_connections", &[Recv, Const(B(true))]);
        prop listening() -> Bool = Lower::Rt("ts_http_listening", &[Recv]);
        // Node's four timeouts, in milliseconds with 0 for none, enforced by
        // a sweep a second over the open connections: an idle keep-alive
        // connection is closed after `keepAliveTimeout`, which is also the
        // number the `Keep-Alive` line advertises; a request whose head or
        // whole takes longer than `headersTimeout` or `requestTimeout` is
        // answered 408; and a busy connection quiet for `timeout` is handed
        // to the `timeout` listener, or destroyed where there is none.
        prop keepAliveTimeout() -> Num = Lower::Rt("ts_http_keep_alive_timeout", &[Recv]);
        set keepAliveTimeout(Num) -> Void = Lower::Rt("ts_http_set_keep_alive_timeout", &[Recv, At(0)]);
        prop timeout() -> Num = Lower::Rt("ts_http_timeout", &[Recv]);
        set timeout(Num) -> Void = Lower::Rt("ts_http_set_timeout", &[Recv, At(0)]);
        prop headersTimeout() -> Num = Lower::Rt("ts_http_headers_timeout", &[Recv]);
        set headersTimeout(Num) -> Void = Lower::Rt("ts_http_set_headers_timeout", &[Recv, At(0)]);
        prop requestTimeout() -> Num = Lower::Rt("ts_http_request_timeout", &[Recv]);
        set requestTimeout(Num) -> Void = Lower::Rt("ts_http_set_request_timeout", &[Recv, At(0)]);
        opt1 setTimeout(Num, _) -> Self = Lower::Custom(crate::build::lower::http::server_set_timeout);
        // What node reads before it answers 431, and the parser's own bound
        // here, which is not a setting.
        prop maxHeadersCount() -> Num = Lower::Const(I(100));
        set maxHeadersCount(Num) -> Void = Lower::Refused(
            "the head this server reads is bounded at 100 fields and 16 KB by \
             its parser, and neither is a setting");
        prop maxRequestsPerSocket() -> Num = Lower::Const(I(0));
        set maxRequestsPerSocket(Num) -> Void = Lower::Refused(
            "a connection here serves requests until the peer or a timeout ends it; \
             a bound per connection is not built");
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
        // The connection this arrived on, as a `net.Socket` over the same
        // descriptor: its addresses, its options and `destroy` are the
        // connection's, and reading or writing through it is refused by
        // name, the server owning the readiness. `connection` is node's
        // older name for the same object.
        prop socket() -> NetSocket = Lower::Rt("ts_msg_socket", &[Recv]);
        prop connection() -> NetSocket = Lower::Rt("ts_msg_socket", &[Recv]);
        // `resume` is how node reads a body nobody wants, and the body here
        // is already off the wire, so it is `end` and `close` with no `data`;
        // `pause` holds nothing back that is not already held.
        fn resume() -> Self = Lower::Rt("ts_msg_resume", &[Recv]);
        fn pause() -> Self = Lower::Const(Lit::Undef);
        // Giving up on the message, which on a server is the connection.
        opt0 destroy(_) -> Self = Lower::Rt("ts_msg_destroy", &[Recv]);
        prop aborted() -> Bool = Lower::Rt("ts_msg_aborted_flag", &[Recv]);
        prop closed() -> Bool = Lower::Rt("ts_msg_closed", &[Recv]);
        prop destroyed() -> Bool = Lower::Rt("ts_msg_closed", &[Recv]);
        prop readableEnded() -> Bool = Lower::Rt("ts_msg_complete", &[Recv]);
        // The trailers a chunked body ended with, folded the way `headers`
        // are, and the wire's own rows of them.
        prop trailers() -> (Record<Str>) = Lower::Rt("ts_msg_trailer_record", &[Recv]);
        prop rawTrailers() -> ([Str]) = Lower::Rt("ts_msg_raw_trailers", &[Recv]);
        // Every value of every name, unjoined, which is node's other view
        // of the same rows.
        prop headersDistinct() -> (Record<[Str]>) = Lower::Rt("ts_msg_headers_distinct", &[Recv]);
        prop trailersDistinct() -> (Record<[Str]>) = Lower::Rt("ts_msg_trailers_distinct", &[Recv]);
        // The idle time on the connection, which is the socket's own timeout.
        opt1 setTimeout(Num, _) -> Self = Lower::Custom(crate::build::lower::http::msg_set_timeout);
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
        // The same object `req.socket` is, which is what node answers.
        prop socket() -> NetSocket = Lower::Rt("ts_msg_socket", &[Recv]);
        prop connection() -> NetSocket = Lower::Rt("ts_msg_socket", &[Recv]);
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        // Batching writes, which is what every response here already is:
        // nothing goes out before `end`, so both are the no-op they mean.
        fn cork() -> Void = Lower::Const(Lit::Undef);
        fn uncork() -> Void = Lower::Const(Lit::Undef);
        prop writableCorked() -> Num = Lower::Const(I(0));
        prop writableHighWaterMark() -> Num = Lower::Const(I(16384));
        prop writableNeedDrain() -> Bool = Lower::Const(B(false));
        prop writableObjectMode() -> Bool = Lower::Const(B(false));
        // How much is buffered and not sent, which is the whole body here
        // until `end`.
        prop writableLength() -> Num = Lower::Rt("ts_res_writable_length", &[Recv]);
        // `finished` is node's older name for `writableEnded`, and
        // `writableFinished` says the bytes have gone, which they have once
        // `finish` fired.
        prop finished() -> Bool = Lower::Rt("ts_res_writable_ended", &[Recv]);
        prop writableFinished() -> Bool = Lower::Rt("ts_res_writable_finished", &[Recv]);
        prop closed() -> Bool = Lower::Rt("ts_msg_closed", &[Recv]);
        prop destroyed() -> Bool = Lower::Rt("ts_msg_closed", &[Recv]);
        // The request this answers, which is the other argument the listener
        // was handed.
        prop req() -> IncomingMessage = Lower::Rt("ts_res_req", &[Recv]);
        // Node sends `Date` unless told not to, and so does this.
        prop sendDate() -> Bool = Lower::Rt("ts_res_send_date", &[Recv]);
        set sendDate(Bool) -> Void = Lower::Rt("ts_res_set_send_date", &[Recv, At(0)]);
        // Giving up on the connection, which node does through the socket:
        // the peer reads a reset where the rest of the answer would have
        // been.
        fn destroy() -> Void = Lower::Rt("ts_res_destroy", &[Recv]);
        // Every request carrying `Expect: 100-continue` is answered 100 the
        // moment its head is read, so there is nothing left for this to send.
        fn writeContinue() -> Void = Lower::Const(Lit::Undef);
        // An informational response ahead of the real one. The head goes out
        // with the response here, so the bytes are in node's order and a
        // client reads the same, but they arrive together: a hint sent to be
        // acted on before the response is ready is what this cannot be.
        fn writeEarlyHints(_) -> Void =
            Lower::Custom(crate::build::lower::http::write_early_hints);
        // The header names as they were set, before folding.
        fn getRawHeaderNames() -> ([Str]) = Lower::Rt("ts_res_raw_header_names", &[Recv]);
        // Every row of a `Headers`, set as if by `setHeader` each.
        fn setHeaders(Headers) -> Self = Lower::Rt("ts_res_set_headers", &[Recv, At(0)]);
        // Trailers after a chunked body: node writes them after the last
        // chunk where the response was chunked and drops them otherwise.
        fn addTrailers(_) -> Void = Lower::Custom(crate::build::lower::http::add_trailers);
        fn assignSocket(NetSocket) -> Void = Lower::Refused(
            "the socket a response goes out on is the connection its request came \
             in on, and node's own only reaches for this from `http.Agent`'s \
             internals");
        fn detachSocket(NetSocket) -> Void = Lower::Refused(
            "the socket a response goes out on is the connection its request came \
             in on, and node's own only reaches for this from its internals");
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
        // A string or bytes, which are the same body written two ways, and a
        // callback for when the chunk has gone, which here is the response
        // leaving at `end`; node answers whether the caller may keep writing.
        opt1 write(_, _) -> Bool = Lower::Custom(crate::build::lower::http::write);
        // `end([data][, callback])`: the callback is a one-time `finish`
        // listener, which is what node registers it as.
        opt0 end(_, _) -> Self = Lower::Custom(crate::build::lower::http::end);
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
        // a connection nobody is reading. `abort` is node's older name.
        opt0 destroy(_) -> Self = Lower::Rt("ts_creq_destroy", &[Recv]);
        fn abort() -> Void = Lower::Rt("ts_creq_abort", &[Recv]);
        // The head, read back through the same rows `headers` answers.
        fn getHeaders() -> (Record<Str>) = Lower::Rt("ts_creq_header_record", &[Recv]);
        fn getHeaderNames() -> ([Str]) = Lower::Rt("ts_creq_header_names", &[Recv]);
        fn hasHeader(Str) -> Bool = Lower::Custom(crate::build::lower::httpc::creq_has_header);
        // The idle time after which `timeout` fires, and nothing else, which
        // is node's; the callback is a `timeout` listener.
        opt1 setTimeout(Num, _) -> Self = Lower::Custom(crate::build::lower::httpc::creq_set_timeout);
        // The two socket options, applied to the connection once it is open.
        // Node's answer nothing, unlike the socket's own.
        opt0 setNoDelay(Bool) -> Void =
            Lower::Rt("ts_creq_set_no_delay", &[Recv, AtOr(0, B(true))]);
        opt0 setSocketKeepAlive(Bool, Num) -> Void =
            Lower::Rt("ts_creq_set_keep_alive", &[Recv, AtOr(0, B(false)), AtOr(1, I(0))]);
        // What the request was made to, as node spells the three: the
        // target, the method and the host, and the scheme with its colon.
        prop path() -> Str = Lower::Rt("ts_creq_path", &[Recv]);
        prop method() -> Str = Lower::Rt("ts_creq_method", &[Recv]);
        prop host() -> Str = Lower::Rt("ts_creq_host", &[Recv]);
        prop protocol() -> Str = Lower::Rt("ts_creq_protocol", &[Recv]);
        // Whether the head has gone, which is at `end` here since nothing
        // goes out before it; `writableEnded` is `end` having been called.
        prop headersSent() -> Bool = Lower::Rt("ts_creq_sent", &[Recv]);
        prop writableEnded() -> Bool = Lower::Rt("ts_creq_sent", &[Recv]);
        prop writableFinished() -> Bool = Lower::Rt("ts_creq_finished", &[Recv]);
        prop destroyed() -> Bool = Lower::Rt("ts_creq_destroyed", &[Recv]);
        // Whether the connection came off the pool, which is what node's
        // client reads to decide a retry after `ECONNRESET`.
        prop reusedSocket() -> Bool = Lower::Rt("ts_creq_reused", &[Recv]);
        prop aborted() -> Bool = Lower::Rt("ts_creq_destroyed", &[Recv]);
        // Node sends the head now and the body as it is written; nothing
        // goes out here before `end`, which is what lets a request be one
        // write, so there is no head to send early.
        fn flushHeaders() -> Void = Lower::Refused(
            "nothing goes out here before `end`, which is what lets a request be \
             one write, so there is no head to send early; `end` sends it");
        // The socket a request is on is the pool's, driven by the client
        // rather than by listeners, and handing it out would let a program
        // read the answer from under the parser.
        prop socket() -> _ = Lower::Refused(
            "the connection a request is on belongs to the pool and is driven by \
             the client; `setTimeout`, `setNoDelay` and `setSocketKeepAlive` reach \
             it without handing it out");
        fn cork() -> Void = Lower::Const(Lit::Undef);
        fn uncork() -> Void = Lower::Const(Lit::Undef);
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
        // Absolute, as the standard has it, for a request a server read too.
        prop url() -> Str = Lower::Rt("ts_request_url", &[Recv]);
        prop headers() -> Headers = Lower::Rt("ts_msg_headers", &[Recv]);
        // The standard's other fields, each the word the init gave or its
        // default, which `fetch(request)` reads `redirect` and `signal` off.
        // `cache`, `credentials`, `mode` and `referrerPolicy` are a
        // browser's policies with no meaning outside one, kept as node keeps
        // them; `keepalive` and `integrity` likewise.
        prop redirect() -> RequestRedirect = Lower::Rt("ts_request_redirect", &[Recv]);
        prop signal() -> Signal = Lower::Rt("ts_request_signal", &[Recv]);
        prop cache() -> RequestCache = Lower::Rt("ts_request_word", &[Recv, Const(I(0))]);
        prop credentials() -> RequestCredentials = Lower::Rt("ts_request_word", &[Recv, Const(I(1))]);
        prop mode() -> RequestMode = Lower::Rt("ts_request_word", &[Recv, Const(I(2))]);
        prop referrerPolicy() -> ReferrerPolicy = Lower::Rt("ts_request_word", &[Recv, Const(I(3))]);
        prop keepalive() -> Bool = Lower::Rt("ts_request_keepalive", &[Recv]);
        prop referrer() -> Str = Lower::Rt("ts_request_referrer", &[Recv]);
        prop integrity() -> Str = Lower::Rt("ts_request_integrity", &[Recv]);
        // Node answers these three constants for every request it makes.
        prop duplex() -> Str = Lower::Const(S("half"));
        prop destination() -> Str = Lower::Const(S(""));
        prop isHistoryNavigation() -> Bool = Lower::Const(B(false));
        prop isReloadNavigation() -> Bool = Lower::Const(B(false));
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
        // The body read back as the entries it was posted as, multipart by
        // its boundary or urlencoded, and a rejection for anything else.
        fn formData() -> _ from form_data_ty =
            Lower::Custom(crate::build::lower::httpc::form_data);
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
        fn formData() -> _ from form_data_ty =
            Lower::Custom(crate::build::lower::httpc::form_data);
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
