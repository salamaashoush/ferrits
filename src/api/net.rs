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
        fn close() -> Void = Lower::Rt("ts_socket_destroy", &[Recv]);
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
        fn write(Bytes) -> Bool = Lower::Rt("ts_socket_write_now", &[Recv, At(0)]);
        fn end() -> Void = Lower::Rt("ts_socket_end_now", &[Recv]);
        fn destroy() -> Void = Lower::Rt("ts_socket_destroy", &[Recv]);
        fn address() -> _ from address_info = Lower::Rt("ts_watch_address_info", &[Recv, Ops]);
        prop remoteAddress() -> Str = Lower::Rt("ts_watch_peer_address", &[Recv]);
        prop remotePort() -> Num = Lower::Rt("ts_watch_peer_port", &[Recv]);
        prop remoteFamily() -> Str = Lower::Rt("ts_watch_peer_family", &[Recv]);
        prop localAddress() -> Str = Lower::Rt("ts_watch_address", &[Recv]);
        prop localPort() -> Num = Lower::Rt("ts_watch_port", &[Recv]);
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
