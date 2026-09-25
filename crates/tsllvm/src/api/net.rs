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

/// The options `connect`, `createConnection` and `listen` read as an object.
///
/// What each has to be, and the ones this socket layer does not take, each
/// with why. `listen` reads the first two.
pub const SOCKET_OPTIONS: &[(&str, &str, Option<&str>)] = &[
    ("port", "number", None),
    ("host", "string", None),
    ("noDelay", "boolean", None),
    ("keepAlive", "boolean", None),
    ("keepAliveInitialDelay", "number", None),
    ("timeout", "number", None),
    ("path", "string", Some("a Unix domain socket, and the sockets here are TCP")),
    ("family", "number", Some("chooses between the addresses a name resolves to, and the connector here takes the first the resolver answers; write the address instead of the name")),
    ("localAddress", "string", Some("binds this end before it connects, and the connector here does not take an address to bind")),
    ("localPort", "number", Some("binds this end before it connects, and the connector here does not take a port to bind")),
    ("lookup", "function", Some("replaces the resolver with a function, and names here go through `dns.lookup` and nothing else")),
    ("hints", "number", Some("are `dns.lookup` flags, and the resolver here takes none")),
    ("autoSelectFamily", "boolean", Some("races the addresses a name resolves to, and the connector here takes the first")),
    ("autoSelectFamilyAttemptTimeout", "number", Some("times the race `autoSelectFamily` runs, and there is none here")),
    ("allowHalfOpen", "boolean", Some("keeps the writable side open past the peer's end, and a socket here ends when the peer does")),
    ("onread", "object", Some("reads into a buffer of the program's own, and `data` is how bytes arrive here")),
    ("signal", "object", Some("aborts the connect, and `destroy` is how a socket here is given up on")),
    ("fd", "number", Some("wraps a descriptor the program already has, and a socket here opens its own")),
    ("backlog", "number", Some("sizes the kernel's queue of connections not yet accepted, and the listener here takes the kernel's default")),
    ("exclusive", "boolean", Some("is about sharing a port across a cluster, and there is no cluster here")),
    ("ipv6Only", "boolean", Some("turns dual-stack binding off, and the listener here binds the one address it was given")),
    ("readableAll", "boolean", Some("is a Unix domain socket's permission bits")),
    ("writableAll", "boolean", Some("is a Unix domain socket's permission bits")),
    ("reusePort", "boolean", Some("shares a port across processes, and the listener here binds it alone")),
];

/// The object at `connect({ ... })` or `listen({ ... })`, field by field.
pub fn check_socket_options(what: &str, fields: &[crate::infer::Field]) -> Result<(), String> {
    let listen = what == "listen";
    for f in fields {
        let Some((_, want, refused)) = SOCKET_OPTIONS.iter().find(|(n, _, _)| *n == f.name) else {
            return Err(format!(
                "`{what}` here reads {}, and this object has a `{}`",
                if listen { "`port` and `host`" } else { "`port`, `host`, `noDelay`, `keepAlive`, `keepAliveInitialDelay` and `timeout`" },
                f.name
            ));
        };
        if let Some(why) = refused {
            return Err(format!("`{what}`'s `{}` {why}", f.name));
        }
        if listen && !matches!(f.name.as_str(), "port" | "host") {
            return Err(format!("`listen` here reads `port` and `host`, and this object has a `{}`", f.name));
        }
        let ok = match *want {
            "number" => f.ty.inner() == &Ty::Num,
            "string" => f.ty.inner().is_str(),
            "boolean" => f.ty.inner().is_bool(),
            _ => false,
        };
        if !ok {
            return Err(format!("`{what}`'s `{}` is a {want}, and this is a `{}`", f.name, f.ty));
        }
    }
    Ok(())
}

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

    // Node's own server and socket, which are the same `TsWatch` the two above
    // are. The split is theirs: a promise-shaped socket is read when the
    // program asks and an event-shaped one whenever there are bytes, so
    // `write` answers a promise on one and a boolean on the other and one
    // surface cannot say both.
    //
    // `on`'s second parameter is declared `Str` and is never read. What a
    // listener takes is decided by the event name written at the call, and
    // `src/api/event.rs` is where that lives.
    "net.Server.prototype" {
        // Five names, two operations, one lowering: `addListener` is `on` and
        // `removeListener` is `off`, which is what node calls them too.
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        // Node answers the server so that registrations chain, and reports
        // the bind through the callback or through `on("listening")` rather
        // than through what this returns. The second argument is a host or the
        // callback, which is node's overloading; the lowering reads which.
        opt1 listen(Num, Str, Str) -> Self =
            Lower::Custom(crate::build::lower::net::listen);
        // Node's `address()`, which answers a record rather than the two
        // readings `Listener` offers. `Ops` carries the counting pair for it,
        // the runtime being unable to name a shape.
        fn address() -> _ from address_info = Lower::Rt("ts_watch_address_info", &[Recv, Ops]);
        // Node's: the callback is a one-time `close` listener and the server
        // answers itself, so registrations chain.
        opt0 close(_) -> Self = Lower::Custom(crate::build::lower::net::close);
    }

    "net.Socket.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        // Whether the caller may keep writing without waiting for `drain`,
        // which is node's answer and `process.stdout.write`'s, rather than
        // whether the bytes have gone.
        // A string or bytes, and a callback for when they have left for the
        // kernel, which is node's; a string goes as UTF-8. The answer is
        // whether the caller may keep writing without waiting for `drain`.
        opt1 write(_, _) -> Bool = Lower::Custom(crate::build::lower::net::write);
        // `end([data][, callback])`: the last bytes and then the FIN.
        opt0 end(_, _) -> Void = Lower::Custom(crate::build::lower::net::end);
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
        // Off the poller's read side and back on it. Bytes the peer sends
        // meanwhile wait in the kernel's buffer, which is what backpressure
        // on a socket is.
        fn pause() -> Self = Lower::Rt("ts_socket_pause", &[Recv]);
        fn resume() -> Self = Lower::Rt("ts_socket_resume", &[Recv]);
        prop bytesRead() -> Num = Lower::Rt("ts_socket_bytes_read", &[Recv]);
        prop bytesWritten() -> Num = Lower::Rt("ts_socket_bytes_written", &[Recv]);
        prop destroyed() -> Bool = Lower::Rt("ts_socket_destroyed", &[Recv]);
        prop connecting() -> Bool = Lower::Rt("ts_socket_connecting", &[Recv]);
        prop pending() -> Bool = Lower::Rt("ts_socket_pending", &[Recv]);
        prop readyState() -> Str = Lower::Rt("ts_socket_ready_state", &[Recv]);
        // Whether an open socket keeps the process up, which it does until
        // told otherwise, as node's does.
        fn ref() -> Self = Lower::Rt("ts_socket_ref", &[Recv]);
        fn unref() -> Self = Lower::Rt("ts_socket_unref", &[Recv]);
    }

    "net" {
        // Node's own server, which is a `Listener` here: the same runtime
        // object the promise-shaped half hands back, under the surface node
        // gives it. A program uses one shape or the other, and the runtime
        // refuses the mix rather than interleaving two readers.
        //
        // The connection listener is the argument node takes, and it is the
        // same thing as `server.on("connection", ...)`.
        opt0 createServer((Fn(NetSocket) -> Void)) -> NetServer =
            Lower::Custom(crate::build::lower::net::create_server);
        // The client half. Both names are one function in node and are one
        // here: the socket comes back before it is connected and says so
        // through `connect`, where `net/promises` answers a promise instead.
        // The second argument is a host or the listener, which is node's
        // overloading and which the lowering reads.
        opt1 connect(Num, Str, Str) -> NetSocket =
            Lower::Custom(crate::build::lower::net::connect);
        opt1 createConnection(Num, Str, Str) -> NetSocket =
            Lower::Custom(crate::build::lower::net::connect);
        // These three are pure text and want no socket at all. Node writes
        // them as one regular expression enumerating the RFC 4291 forms; this
        // is that grammar as a parser, in `runtime/addr.c`, which is a unit
        // that does not own the loop so calling one links no poller.
        fn isIP(Str) -> Num = Lower::Rt("ts_net_is_ip", &[At(0)]);
        fn isIPv4(Str) -> Bool = Lower::Rt("ts_net_is_ipv4", &[At(0)]);
        fn isIPv6(Str) -> Bool = Lower::Rt("ts_net_is_ipv6", &[At(0)]);
    }
}
