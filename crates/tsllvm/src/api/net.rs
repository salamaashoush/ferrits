//! `node:net`, and the promise-returning half of it that node has no name for.
//!
//! Node's own `net` is an `EventEmitter`: `createServer` hands a socket to a
//! callback, `socket.on("data", ...)` hands it bytes, and the order the
//! listeners were added in is part of the observable behaviour. That is the
//! shape a JIT on one thread had no alternative to, and it is the opposite of
//! what monomorphises: a closure per event, a listener list per socket, and a
//! state machine spread across handlers that share it through the object.
//!
//! So the real surface here is the promise-returning one, in `net/promises`,
//! and the split is the one node itself drew between `fs` and `fs/promises`.
//! Every name in it is ours, which is what makes `connect` free to answer a
//! promise: node's `net.connect` answers a socket and fires an event later, and
//! keeping a name node also has behaving the way node's does is the contract.
//! Node's own exports are declared beside them and not built, so a program
//! reaching for `createServer` is told which member is missing, by name.
//!
//! A `Listener` and a `Socket` are one runtime object under two types, the way
//! `AbortController` and `AbortSignal` are. Nothing at run time tells them
//! apart; what the split buys is that `listener.read(b)` does not compile.

use super::*;

/// What `address()` answers on either half, which is node's `AddressInfo`.
fn address_info(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "AddressInfo")
}

/// The options `http.Server.listen` reads as an object: `port` and `host`,
/// and node's others each refused with why.
pub const LISTEN_OPTIONS: &[(&str, &str, Option<&str>)] = &[
    ("port", "number", None),
    ("host", "string", None),
    ("path", "string", Some("is a Unix domain socket, and this server listens on TCP")),
    ("backlog", "number", Some("sizes the kernel's queue of connections not yet accepted, and the listener here takes the kernel's default")),
    ("exclusive", "boolean", Some("is about sharing a port across a cluster, and there is no cluster here")),
    ("ipv6Only", "boolean", Some("turns dual-stack binding off, and the listener here binds the one address it was given")),
    ("readableAll", "boolean", Some("is a Unix domain socket's permission bits")),
    ("writableAll", "boolean", Some("is a Unix domain socket's permission bits")),
    ("reusePort", "boolean", Some("shares a port across processes, and the listener here binds it alone")),
];

/// The object at `listen({ ... })`, field by field.
pub fn check_listen_options(fields: &[crate::infer::Field]) -> Result<(), String> {
    for f in fields {
        let Some((_, want, refused)) = LISTEN_OPTIONS.iter().find(|(n, _, _)| *n == f.name) else {
            return Err(format!("`listen` here reads `port` and `host`, and this object has a `{}`", f.name));
        };
        if let Some(why) = refused {
            return Err(format!("`listen`'s `{}` {why}", f.name));
        }
        let ok = match *want {
            "number" => f.ty.inner() == &Ty::Num,
            "string" => f.ty.inner().is_str(),
            _ => false,
        };
        if !ok {
            return Err(format!("`listen`'s `{}` is a {want}, and this is a `{}`", f.name, f.ty));
        }
    }
    Ok(())
}

const VIEW_IO: &str = "`req.socket` is the HTTP server's own connection: the request is read \
     through `req` and the answer written through `res`";
const VIEW_COUNTS: &str = "`req.socket`'s byte counts are the HTTP server's, which does not keep them \
     per connection";
const VIEW_REF: &str = "`req.socket` keeps the process up as long as its server does, which \
     `server.unref()` is how to change";

members! {
    "net/promises" {
        // The host is optional and loopback by default, because a server that
        // answers the whole network by accident is a worse mistake than one
        // that has to be told to: `listen(0, "")` is how a program asks for
        // every interface, in as many words.
        opt1 listen(Num, Str) -> (Promise<Listener>) =
            Lower::Rt("ts_listen_async", &[AtOr(1, S("127.0.0.1")), At(0)]);
        opt1 connect(Num, Str) -> (Promise<Socket>) =
            Lower::Rt("ts_connect_async", &[AtOr(1, S("127.0.0.1")), At(0)]);
    }

    "Listener.prototype" {
        // Port zero asks the kernel for one, so this is what was given rather
        // than what was written. A test that hardcodes a port fails on the one
        // machine where something else already has it.
        prop port() -> Num = Lower::Rt("ts_watch_port", &[Recv]);
        prop address() -> Str = Lower::Rt("ts_watch_address", &[Recv]);
        prop fd() -> Num = Lower::Rt("ts_watch_fd", &[Recv]);

        fn accept() -> (Promise<Socket>) = Lower::Rt("ts_accept_async", &[Recv]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_socket_close", &[Recv]);
    }

    "Socket.prototype" {
        prop remoteAddress() -> Str = Lower::Rt("ts_watch_peer_address", &[Recv]);
        prop remotePort() -> Num = Lower::Rt("ts_watch_peer_port", &[Recv]);
        prop localAddress() -> Str = Lower::Rt("ts_watch_address", &[Recv]);
        prop localPort() -> Num = Lower::Rt("ts_watch_port", &[Recv]);
        prop fd() -> Num = Lower::Rt("ts_watch_fd", &[Recv]);

        // The bytes go where the caller put them rather than into something
        // this allocates, which is what makes a read cost no copy at all. The
        // answer is how many arrived, and zero is the end of the stream.
        fn read(Bytes) -> (Promise<Num>) =
            Lower::Rt("ts_socket_read", &[Recv, At(0)]);
        // Every byte or an error, so the partial write a stream socket is
        // entitled to is this side's problem and not the program's.
        fn write(Bytes) -> (Promise<Num>) =
            Lower::Rt("ts_socket_write", &[Recv, At(0)]);
        // Half-close, which is how a client says its request is over without
        // giving up the reply, and what makes the other side's read answer 0.
        fn shutdown() -> (Promise<Void>) =
            Lower::Rt("ts_socket_shutdown", &[Recv]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_socket_close", &[Recv]);
    }

    // The socket `node:http`'s server hands out as `req.socket`, a view over
    // the connection it keeps owning. `lib/node/net.ts` is `node:net`'s own
    // `Socket`; this goes once the server is built on that one.
    //
    // `on`'s second parameter is declared `Str` and is never read. What a
    // listener takes is decided by the event name written at the call, and
    // `src/api/event.rs` is where that lives.
    "net.Socket.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        // The connection's bytes are the server's: what comes in is read
        // through `req` and what goes out is written through `res`.
        opt1 write(_, _) -> Bool = Lower::Refused(VIEW_IO);
        opt0 end(_, _) -> Void = Lower::Refused(VIEW_IO);
        fn destroy() -> Void = Lower::Rt("ts_socket_destroy", &[Recv]);
        fn address() -> _ from address_info = Lower::Rt("ts_watch_address_info", &[Recv, Ops]);
        prop remoteAddress() -> Str = Lower::Rt("ts_watch_peer_address", &[Recv]);
        prop remotePort() -> Num = Lower::Rt("ts_watch_peer_port", &[Recv]);
        prop remoteFamily() -> Str = Lower::Rt("ts_watch_peer_family", &[Recv]);
        prop localAddress() -> Str = Lower::Rt("ts_watch_address", &[Recv]);
        prop localPort() -> Num = Lower::Rt("ts_watch_port", &[Recv]);
        // Node's options, each answering the socket so calls chain. Both
        // `setsockopt`s reach the descriptor whichever unit owns it, which
        // is what makes them work on `req.socket`.
        opt0 setNoDelay(Bool) -> Self =
            Lower::Rt("ts_socket_set_no_delay", &[Recv, AtOr(0, B(true))]);
        opt0 setKeepAlive(Bool, Num) -> Self =
            Lower::Rt("ts_socket_set_keep_alive", &[Recv, AtOr(0, B(false)), AtOr(1, I(0))]);
        // The idle time after which `timeout` fires and nothing else happens,
        // which is node's: a program that wants the socket gone destroys it
        // from the listener. The callback is a one-time `timeout` listener.
        opt1 setTimeout(Num, _) -> Self = Lower::Custom(crate::build::lower::net::set_timeout);
        fn pause() -> Self = Lower::Refused(VIEW_IO);
        fn resume() -> Self = Lower::Refused(VIEW_IO);
        prop bytesRead() -> Num = Lower::Refused(VIEW_COUNTS);
        prop bytesWritten() -> Num = Lower::Refused(VIEW_COUNTS);
        prop destroyed() -> Bool = Lower::Rt("ts_socket_destroyed", &[Recv]);
        // An accepted connection is never still connecting.
        prop connecting() -> Bool = Lower::Const(B(false));
        prop pending() -> Bool = Lower::Rt("ts_socket_pending", &[Recv]);
        prop readyState() -> Str = Lower::Rt("ts_socket_ready_state", &[Recv]);
        fn ref() -> Self = Lower::Refused(VIEW_REF);
        fn unref() -> Self = Lower::Refused(VIEW_REF);
    }

    // What `lib/node/net.ts` reaches under `tsllvm:internal/net`: `isIP`,
    // `isIPv4` and `isIPv6`, which it exports as node's `net` does.
    "net" {
        // These three are pure text and want no socket at all. Node writes
        // them as one regular expression enumerating the RFC 4291 forms; this
        // is that grammar as a parser, in `runtime/addr.c`, which is a unit
        // that does not own the loop so calling one links no poller.
        fn isIP(Str) -> Num = Lower::Rt("ts_net_is_ip", &[At(0)]);
        fn isIPv4(Str) -> Bool = Lower::Rt("ts_net_is_ipv4", &[At(0)]);
        fn isIPv6(Str) -> Bool = Lower::Rt("ts_net_is_ipv6", &[At(0)]);
    }
}
