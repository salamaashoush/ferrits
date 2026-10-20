//! The events a builtin emitter can be listened to for, and the listener each
//! one takes.
//!
//! Node's `EventEmitter` is a name looked up at run time: `_events` is an
//! object from event name to listener, `emit` finds it and calls it, and what
//! a listener is handed is whatever `emit` was passed. None of that survives
//! being typed. The name at a call is a string literal, the receiver's type is
//! known, and the pair decides the listener's signature, so the table below is
//! what a lookup would otherwise be and the compiler resolves it.
//!
//! What that buys, beside the types, is that emitting is a call through a
//! known field rather than a hash lookup and an arguments array. It also
//! means an event a surface does not have is a compile error naming it, and a
//! listener with the wrong parameter type is one too.
//!
//! `set` names one helper per event rather than a slot number. A slot would be
//! a constant this side and a constant in C with nothing comparing them, which
//! is the mistake `abi-check` exists to stop; a named helper is checked
//! already, both that it exists and that it takes two arguments.
//!
//! **The event name has to be a literal.** A computed one has no decidable
//! listener signature, so it is refused by name. That is the same rule the
//! rest of this compiler follows and it is what makes the table usable at all.

use std::sync::Arc;
use super::*;

pub struct Event {
    /// The surface, spelled as in `members!`.
    pub surface: &'static str,
    pub name: &'static str,
    /// Whether this is the standard's spelling, whose listener takes one event
    /// object, rather than `ws`'s and node's, whose listener takes the same
    /// information positionally.
    ///
    /// One surface may have both, and `WebSocket` does. They are separate rows
    /// because the listener types differ and the same name decides each;
    /// `runtime/emitter.c` keeps them on one list so that registration order
    /// survives a program mixing the two.
    pub dom: bool,
    /// What the listener is handed.
    ///
    /// A rule rather than a list because one of them is a record, and a record
    /// has to be interned into the program's own shape table before it is a
    /// type. This is the same context a member's `from` rule gets.
    pub params: fn(&mut dyn Ret) -> Vec<Ty>,
    /// The helper that stores it: the emitter, the closure, and which of
    /// `on`, `once` and `off` the call was.
    ///
    /// Empty is this table's `Lower::Todo`: an event node's surface has and
    /// this compiler does not store. It has to be a row rather than an absence
    /// because the two refusals read differently and only one of them is true.
    /// A name that is not here at all reads as "`Worker` has no `error`
    /// event", which is a claim about node; a row with no helper reads as
    /// declared and not built, which is a claim about this compiler.
    pub set: &'static str,
}

impl Event {
    /// Whether this listener is handed a message: a worker's or a port's
    /// `message`, whose value arrives as the cell it crossed as. The checker
    /// types the parameter by the port's pair, which is a hint; what the
    /// runtime hands over is that cell, read at the listener's own type.
    pub fn carries_message(&self) -> bool {
        matches!(self.set, "ts_worker_on_message" | "ts_port_on_message")
    }
}

/// A listener parameter. `Rec<Name>` is the one spelling `t!` cannot do,
/// because a record is interned rather than named.
macro_rules! ev_ty {
    // A type spelled with angle brackets is more than one token, so the table
    // writes it parenthesised to keep it a single tree, exactly as `t!` asks.
    ($r:expr, ($($inner:tt)+)) => { ev_ty!($r, $($inner)+) };
    ($r:expr, Rec<$name:ident>) => {
        record::ty($r, stringify!($name)).unwrap_or(Ty::Void)
    };
    // The chunk a stream hands its `data` listener, which is the receiver's
    // own element type and not a width fixed here: a `Readable` over a file
    // carries `Buffer`s and `Readable.from(["a"])` carries strings.
    ($r:expr, Elem) => { crate::api::elem_of($r.recv()) };
    // What the other end of a port sends. The fall-through below hands `t!` a
    // `void` receiver, so a parameter that is a function of the real one needs
    // an arm here.
    ($r:expr, Sent) => { crate::api::sent_to($r.recv()) };
    ($r:expr, PortEvent) => { Ty::PortEvent(Arc::new(crate::api::sent_to($r.recv()))) };
    // Every remaining shape, handed to `t!` whole. Many tokens rather than one
    // tree, because a type spelled with angle brackets is several and `t!` is
    // the half that knows them: `Null<Num>` reaches here as four.
    ($r:expr, $($t:tt)+) => { t!(&Ty::Void, $($t)+) };
}

/// `args` is the positional spelling and `dom` the standard's. Written out per
/// block rather than inferred from the surface, because one surface has both.
const fn is_dom(kind: &str) -> bool {
    matches!(kind.as_bytes(), b"dom")
}

macro_rules! events {
    ($($kind:ident $surface:literal { $($name:ident ($($p:tt),*) = $set:literal;)* })*) => {
        pub static EVENTS: &[Event] = &[
            $($(
                Event {
                    surface: $surface,
                    name: stringify!($name),
                    dom: is_dom(stringify!($kind)),
                    params: |__r: &mut dyn Ret| vec![$(ev_ty!(__r, $p)),*],
                    set: $set,
                },
            )*)*
        ];
    };
}

events! {
    // A readline interface, which node makes an `EventEmitter`. `line` is the
    // one that carries a value; `close` fires when the input ends or the
    // program closes the interface, whichever comes first.
    // `fs.watchFile`'s watcher, whose one event is the poll finding a
    // difference. Both parameters are a `Stats`: a path that is not there
    // stats as zeroes rather than as an error, so a listener always has two of
    // them to compare.
    args "StatWatcher.prototype" {
        change(Stats, Stats) = "ts_statwatcher_on_change";
    }

    // `fs.watch`'s watcher. `change` is every event, `rename` or `change` by
    // libuv's reading of it, with the entry's name; `close` is the tick after
    // `close()`.
    args "FSWatcher.prototype" {
        change(Str, (Null<Str>)) = "ts_fswatcher_on_change";
        error(Error) = "ts_fswatcher_on_error";
        close() = "ts_fswatcher_on_close";
    }

    // A worker, from the thread that started it, and the port the worker's own
    // file reaches back through. Two surfaces because the two ends hear
    // different things: only the parent can be told the worker has gone.
    args "Worker.prototype" {
        message(Sent) = "ts_worker_on_message";
        exit(Num) = "ts_worker_on_exit";
        // The thread has reached its first statement. Node fires it when the
        // worker begins executing JavaScript and so does this, from the worker
        // thread just before its module body runs: it goes through the same
        // queue every message does, so it cannot arrive after one.
        online() = "ts_worker_on_online";
        // What the worker threw and nothing caught, copied into this thread's
        // `Error` as node's copy is, just ahead of `exit` with code 1. With no
        // listener the parent fails as an uncaught exception of its own would.
        error(Error) = "ts_worker_on_error";
        // Node's for a message that would not deserialise, and nothing here is
        // serialised, so what it wants is not a mechanism but a decision about
        // what a moved value that cannot be moved does.
        messageerror(Error) = "";
    }

    args "MessagePort.prototype" {
        message(Sent) = "ts_port_on_message";
        // `close` fires on *both* ends when either closes, which is node's
        // answer and was measured rather than assumed.
        close() = "ts_port_on_close";
        // The one left: node fires it for a message that would not
        // deserialise, and nothing here is serialised. What it wants is not a
        // mechanism but a decision about what a value that cannot cross does,
        // and that decision is today a compile error naming the annotation.
        messageerror(Error) = "";
    }

    // The standard's spelling, which node's port has beside `on`: the
    // listener is handed a `MessageEvent` whose `data` is the value, and both
    // spellings share one list so that they run in the order registered.
    dom "MessagePort.prototype" {
        message(PortEvent) = "ts_port_add_message";
    }

    args "Interface.prototype" {
        line(Str) = "ts_readline_on_line";
        close() = "ts_readline_on_close";
    }

    // `net.Server`, which is the same `TsWatch` a `Listener` is under the
    // surface node gives it. They are separate types because what may be asked
    // of them does not overlap, which is the same split `Listener` and
    // `Socket` already are.
    args "net.Server.prototype" {
        listening() = "ts_server_on_listening";
        connection(NetSocket) = "ts_server_on_connection";
        close() = "ts_server_on_close";
        error(Error) = "ts_server_on_error";
    }

    // A WebSocket, on either side. The set is closed, which was checked
    // rather than assumed: what a socket has is these four and nothing a
    // program can add to, so `on` is a store into a known field and the
    // listener's parameter types are decidable.
    //
    // `message` hands the payload as bytes and says whether the frame was
    // binary, which is the shape `ws` has had since version 8. The Web
    // standard's `MessageEvent.data` is `string | ArrayBuffer | Blob` and is
    // refused by name in `src/api/ws.rs`: there is no union here that holds a
    // string beside a typed array.
    args "WebSocket.prototype" {
        open() = "ts_ws_on_open";
        message(Buffer, Bool) = "ts_ws_on_message";
        close(Num, Str) = "ts_ws_on_close";
        error(Error) = "ts_ws_on_error";
        // The two control frames. An incoming ping is answered whether or not
        // anything is listening, which is what the standard requires; these
        // are how a program measuring liveness is told one arrived.
        ping(Buffer) = "ts_ws_on_ping";
        pong(Buffer) = "ts_ws_on_pong";
    }

    // The same four under the standard's spelling, which is what node's own
    // `WebSocket` global has: one event object rather than the arguments, and
    // `data` the union that made this surface possible. The names are the same
    // four because the set is the socket's rather than the API's.
    //
    // `ping` and `pong` have no standard spelling. They are `ws`'s, the Web
    // standard having no way to be told a control frame arrived, so a program
    // that wants them writes `on`.
    dom "WebSocket.prototype" {
        open(Event) = "ts_ws_add_open";
        message(MessageEvent) = "ts_ws_add_message";
        close(CloseEvent) = "ts_ws_add_close";
        error(ErrorEvent) = "ts_ws_add_error";
    }

    // A `WebSocketServer`, whose set is `ws`'s and is closed for the reason a
    // socket's is: what a server has is these four and nothing a program can
    // add to.
    //
    // `connection` is handed the socket first and the request second, which is
    // `ws`'s order and the reverse of `upgrade`'s. It is not an accident worth
    // smoothing over: a program that only wants the socket writes one
    // parameter, and the request is what a program routing on the target or
    // reading a cookie off the handshake asks for.
    args "WebSocketServer.prototype" {
        connection(WebSocket, IncomingMessage) = "ts_ws_server_on_connection";
        listening() = "ts_ws_server_on_listening";
        close() = "ts_ws_server_on_close";
        error(Error) = "ts_ws_server_on_error";
    }

    // An `EventSource`, whose set is three and is closed here while the
    // format's is open: a server chooses an `event:` name while it is running,
    // and a name nothing can see at compile time has no listener signature to
    // resolve. So every event arrives at `message` carrying the name the
    // server gave it, which is what a program reads out of `ev.type` anyway.
    //
    // Three arguments, which is the widest event there is: the data, that
    // name, and the id the event carried. The standard's `MessageEvent` holds
    // the three together, and a record parameter would have to be interned per
    // program; `tsi_emit` grew a three-argument shape for this.
    args "EventSource.prototype" {
        open() = "ts_eventsource_on_open";
        message(Str, Str, Str) = "ts_eventsource_on_message";
        error(Error) = "ts_eventsource_on_error";
    }

    // `http.Server`. `request` is the one that matters and is the whole of
    // what `createServer` registers: the listener is handed a message to read
    // and a response to fill in, and the promise that finishing the second
    // settles is what `serve`'s own machinery parks on.
    args "http.Server.prototype" {
        request(IncomingMessage, ServerResponse) = "ts_http_on_request";
        listening() = "ts_http_on_listening";
        close() = "ts_http_on_close";
        error(Error) = "ts_http_on_error";
        // A request that stops being one. The listener is handed the request
        // that asked and the socket it became, and the connection is finished
        // with: the descriptor, the record layer and the bytes read past the
        // request all move to `runtime/ws.c`.
        upgrade(IncomingMessage, WebSocket) = "ts_http_on_upgrade";
        // A connection accepted, handed the same socket `req.socket` is; and
        // a busy one quiet for `server.timeout`, which the listener is then
        // responsible for, node destroying it only where there is none.
        connection(NetSocket) = "ts_http_on_connection";
        timeout(NetSocket) = "ts_http_on_timeout";
        // Node's other four. `clientError` is handed a raw socket to answer
        // on where this server has already answered 400; `checkContinue`
        // withholds the 100 this server sends on its own; `connect` and
        // `dropRequest` are tunnelling and `maxRequestsPerSocket`, neither
        // built.
        clientError(Error, NetSocket) = "";
        checkContinue(IncomingMessage, ServerResponse) = "";
        connect(IncomingMessage, NetSocket, Buffer) = "";
        dropRequest(IncomingMessage, NetSocket) = "";
    }

    // `dgram.Socket`. `message` is the one event here handed two arguments,
    // which is why `tsi_emit` takes a count rather than a flag.
    args "dgram.Socket.prototype" {
        message(Buffer, (Rec<RemoteInfo>)) = "ts_udp_on_message";
        listening() = "ts_udp_on_listening";
        close() = "ts_udp_on_close";
        error(Error) = "ts_udp_on_error";
    }

    // `http.IncomingMessage`, which is how node's own surface reads a body:
    // the listener registers and returns, and the bytes arrive after that.
    //
    // The chunk is a `Buffer`, which is what node hands over and what makes
    // `chunk.toString()` the text rather than a list of numbers. It is the
    // same object a `Uint8Array` is at run time, so the type is the whole of
    // the difference. `setEncoding` would make it a string, and that is
    // declared and not built rather than answered wrongly.
    args "http.IncomingMessage.prototype" {
        data(Buffer) = "ts_msg_on_data";
        end() = "ts_msg_on_end";
        // After `end`, or after `aborted` where the connection went first:
        // the message's last event either way.
        close() = "ts_msg_on_close";
        // The peer went before the body had all arrived. `aborted` is the
        // deprecated name node still fires, and `error` follows it for a
        // listener that asked and nobody else, which is node's rule.
        aborted() = "ts_msg_on_aborted";
        error(Error) = "ts_msg_on_error";
    }

    // `http.ServerResponse`: `finish` is the response leaving for the
    // socket, `close` follows it, and `close` alone is a connection that
    // went before the response was sent.
    args "http.ServerResponse.prototype" {
        finish() = "ts_msg_on_finish";
        close() = "ts_msg_on_close";
    }

    // `http.ClientRequest`, which is node's own client: the answer is an event
    // rather than a value. `response` is handed the message to read, exactly
    // as a server's `request` listener is, and `error` is where a connection
    // that never answered is reported. `finish` is the request on the wire,
    // `timeout` the idle time `options.timeout` or `setTimeout` named running
    // out, which node reports and does nothing about, and `close` the last
    // event either way.
    args "http.ClientRequest.prototype" {
        response(IncomingMessage) = "ts_creq_on_response";
        error(Error) = "ts_creq_on_error";
        timeout() = "ts_creq_on_timeout";
        finish() = "ts_creq_on_finish";
        close() = "ts_creq_on_close";
        // Node's other five carry a socket or an informational response:
        // `socket` and `connect` hand over the connection, which is the
        // pool's; `upgrade` a `101` with its socket; `information` a `1xx`
        // head and `continue` the `100` a body waits for.
        socket(NetSocket) = "";
        connect(IncomingMessage, NetSocket, Buffer) = "";
        upgrade(IncomingMessage, NetSocket, Buffer) = "";
        information(IncomingMessage) = "";
        continue() = "";
    }

    // `net.Socket`. `data` is handed a `Buffer`, as node's is: the same
    // object a `Uint8Array` is, under the type whose `toString` is the text.
    // `node:stream`'s own `Readable`. A closed set, like every other emitter
    // here: what a listener is handed is decided by the name at the call, so
    // there is no general emitter under this and no name looked up at run
    // time. `data` is the one that starts the flow.
    args "stream.Readable.prototype" {
        data(Elem) = "ts_readable_on_data";
        end() = "ts_readable_on_end";
        error(Error) = "ts_readable_on_error";
        close() = "ts_readable_on_close";
    }

    // A child process, whose set is closed too. `exit` and `close` carry the
    // same two, a code and a signal, and node reports one of them and never
    // both: a code with a null signal, or a null code with the signal's name.
    // `close` is not `exit` said twice, and waits for both output streams.
    // A standard stream, whose one event is a write that failed: `EPIPE` once
    // the reader of a pipe has gone.
    args "WriteStream.prototype" {
        error(Error) = "ts_stdio_on_error";
    }

    args "ChildProcess.prototype" {
        spawn() = "ts_child_on_spawn";
        exit((Null<Num>), (Null<Str>)) = "ts_child_on_exit";
        close((Null<Num>), (Null<Str>)) = "ts_child_on_close";
        error(Error) = "ts_child_on_error";
    }

    // A zlib stream, which is both halves: the read half's four and the write
    // half's two, `error` and `close` being said once for the pair.
    args "Zlib.prototype" {
        data(Buffer) = "ts_duplex_on_data";
        end() = "ts_duplex_on_end";
        error(Error) = "ts_duplex_on_error";
        close() = "ts_duplex_on_close";
        finish() = "ts_duplex_on_finish";
        drain() = "ts_duplex_on_drain";
    }

    // The writable half, and the same closed set. `drain` is the one the shape
    // exists for: a caller that was told to stop is told when it may go on.
    args "stream.Writable.prototype" {
        drain() = "ts_writable_on_drain";
        finish() = "ts_writable_on_finish";
        error(Error) = "ts_writable_on_error";
        close() = "ts_writable_on_close";
    }

    // An `AbortSignal`, whose one event is the whole of its surface. The
    // standard's spelling only: a signal is an `EventTarget` there and not an
    // `EventEmitter`, so `signal.on("abort", f)` is a `TypeError` in node and
    // is a name this surface does not have here.
    //
    // The listener is handed an `Event` whose `type` is `abort`. `reason` is
    // not on it: node puts the reason on the signal and not on the event, and
    // a listener reads `signal.reason` for it.
    dom "AbortSignal.prototype" {
        abort(Event) = "ts_signal_add_abort";
    }

    args "net.Socket.prototype" {
        data(Buffer) = "ts_socket_on_data";
        end() = "ts_socket_on_end";
        // Whether the socket closed because of an error, which is node's one
        // argument here.
        close(Bool) = "ts_socket_on_close";
        error(Error) = "ts_socket_on_error";
        drain() = "ts_socket_on_drain";
        // The client half: a socket answered before it is connected reports
        // that it is through this, which is node's shape and the whole
        // difference from `net/promises`, where the promise is the report.
        connect() = "ts_socket_on_connect";
        // `setTimeout`'s idle time ran out. Node fires it and does nothing
        // else, so the listener is where the socket is destroyed.
        timeout() = "ts_socket_on_timeout";
        // This side's writing is over: `end` was called and the last bytes
        // have gone, which is before the peer's own end and before `close`.
        finish() = "ts_socket_on_finish";
    }
}

/// The event, given the receiver's surface, the literal at the call and which
/// of the two spellings the method was.
pub fn find(surface: &str, name: &str, dom: bool) -> Option<&'static Event> {
    EVENTS.iter().find(|e| e.surface == surface && e.name == name && e.dom == dom)
}

/// Every event a surface has under one spelling, for the message when a name
/// is not one of them.
pub fn names_on(surface: &str, dom: bool) -> Vec<&'static str> {
    EVENTS
        .iter()
        .filter(|e| e.surface == surface && e.dom == dom)
        .map(|e| e.name)
        .collect()
}

/// Whether a method name is the standard's spelling rather than node's.
pub fn is_dom_method(name: &str) -> bool {
    matches!(name, "addEventListener" | "removeEventListener")
}

/// The listener type for an event, which is what a lambda at the call is
/// checked against.
pub fn listener_ty(r: &mut dyn Ret, e: &Event) -> Ty {
    Ty::Fn(Arc::new(crate::ty::FnTy::new((e.params)(r), Ty::Void)))
}

/// The same, for the builder, which cannot intern: the checker has already
/// run and the shapes it made are the ones these parameters are.
pub fn listener_ty_built(a: &crate::infer::Analysis, e: &Event, recv: &Ty) -> Ty {
    struct Built<'a>(&'a crate::infer::Analysis, &'a Ty);
    impl Ret for Built<'_> {
        fn member(&self) -> &str { "" }
        fn args(&self) -> &[Ty] { &[] }
        fn type_args(&self) -> &[Ty] { &[] }
        fn written_name(&self, _: usize) -> Option<String> { None }
        fn written_opt(&self, _: usize, _: &str) -> Option<String> { None }
        fn fields_of(&self, _: u32) -> Vec<crate::infer::Field> { Vec::new() }
        fn keys_of(&self, _: u32) -> Vec<String> { Vec::new() }
        fn has_class(&self, _: &str) -> bool { false }
        // The checker has run, so a statement's row is settled and nothing an
        // event listener takes is one.
        fn sql_row(&mut self) -> Option<Ty> { None }
        fn pg_row(&mut self) -> Option<Ty> { None }
        fn intl_resolved(&mut self) -> Result<Ty, String> { Err(String::new()) }
        fn intern_shape(&mut self, fields: Vec<crate::infer::Field>) -> u32 {
            // Not an interning at all: the checker made this shape and the id
            // it gave it is the one the value carries.
            let mut want = fields;
            want.sort_by(|a, b| a.name.cmp(&b.name));
            self.0
                .shapes
                .iter()
                .position(|sh| {
                    sh.fields.len() == want.len()
                        && sh.fields.iter().zip(&want).all(|(a, b)| a.name == b.name && a.ty == b.ty)
                })
                .unwrap_or(0) as u32
        }
        fn intern_row(&mut self, fields: Vec<crate::infer::Field>) -> u32 {
            // The same lookup, over the layouts that carry the flag: a row and
            // an ordinary object with those fields are two shapes, so asking
            // for one has to say which.
            let mut want = fields;
            want.sort_by(|a, b| a.name.cmp(&b.name));
            self.0
                .shapes
                .iter()
                .position(|sh| {
                    sh.null_proto
                        && sh.fields.len() == want.len()
                        && sh.fields.iter().zip(&want).all(|(a, b)| a.name == b.name && a.ty == b.ty)
                })
                .unwrap_or(0) as u32
        }
        fn intern_sum(&mut self, members: Vec<Ty>) -> Ty {
            // Not an interning either: the checker made this sum and the index
            // it gave it is the one the value carries.
            self.0.sum_of(&members).map_or(Ty::Void, Ty::Sum)
        }
        fn settled_union(&mut self, v: Ty) -> Ty { v }
        // The emitter the listener is being registered on, which one event
        // does ask for: a stream's `data` carries whatever that stream's
        // chunks are.
        fn recv(&self) -> &Ty { self.1 }
        fn proves(&self, _: usize) -> Option<Ty> { None }
    }
    let mut r = Built(a, recv);
    Ty::Fn(Arc::new(crate::ty::FnTy::new((e.params)(&mut r), Ty::Void)))
}

pub fn count() -> usize {
    EVENTS.len()
}

/// Every event's helper against the runtime's table, which is the same join
/// `check_table` makes for a member's lowering.
pub fn check() -> Vec<String> {
    let mut out = Vec::new();
    for e in EVENTS {
        // Declared and not built, which has no helper to hold against the
        // runtime. See `Event::set`.
        if e.set.is_empty() {
            continue;
        }
        let Some(rt) = crate::rt::find(e.set) else {
            out.push(format!(
                "`{}` on `{}` stores through `{}`, which the runtime has no declaration for",
                e.name, e.surface, e.set
            ));
            continue;
        };
        if rt.params.len() != 4 {
            out.push(format!(
                "`{}` on `{}` stores through `{}`, which takes {} argument(s) rather than the emitter, the listener, the mode and the record's counting pair",
                e.name, e.surface, e.set, rt.params.len()
            ));
        }
    }
    out
}
