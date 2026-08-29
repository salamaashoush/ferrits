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

    "net" {
        // Node's own, declared and not built. Each one needs an `EventEmitter`
        // before it needs a socket, and the socket half of all of them is
        // already here under `net/promises`.
        fn createServer((Fn(Socket) -> Void)) -> Void = Lower::Todo;
        fn connect(Num, Str) -> Void = Lower::Todo;
        fn createConnection(Num, Str) -> Void = Lower::Todo;
        // These three are pure text and want no socket at all; they wait on a
        // regular expression engine rather than on anything here.
        fn isIP(Str) -> Num = Lower::Todo;
        fn isIPv4(Str) -> Bool = Lower::Todo;
        fn isIPv6(Str) -> Bool = Lower::Todo;
    }
}
