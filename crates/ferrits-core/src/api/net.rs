//! The promise-returning sockets under `net/promises`, which node has no
//! name for, and the three address parsers `lib/node/net.ts` reaches under
//! `ferrits:internal/net`. `node:net` itself is that file.
//!
//! Every name in `net/promises` is ours, which is what makes `connect` free
//! to answer a promise: node's `net.connect` answers a socket and fires an
//! event later, and keeping a name node also has behaving the way node's does
//! is the contract.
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
        fn isIP(Str) -> Num = Lower::Rt("ts_net_is_ip", &[At(0)]);
        fn isIPv4(Str) -> Bool = Lower::Rt("ts_net_is_ipv4", &[At(0)]);
        fn isIPv6(Str) -> Bool = Lower::Rt("ts_net_is_ipv6", &[At(0)]);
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

    // What `lib/node/net.ts` reaches under `ferrits:internal/net`: `isIP`,
    // `isIPv4` and `isIPv6`, which it exports as node's `net` does, and the
    // written-back form of an address its `SocketAddress` holds.
    "net" {
        // These three are pure text and want no socket at all. Node writes
        // them as one regular expression enumerating the RFC 4291 forms; this
        // is that grammar as a parser, in `runtime/addr.c`, which is a unit
        // that does not own the loop so calling one links no poller.
        fn isIP(Str) -> Num = Lower::Rt("ts_net_is_ip", &[At(0)]);
        fn isIPv4(Str) -> Bool = Lower::Rt("ts_net_is_ipv4", &[At(0)]);
        fn isIPv6(Str) -> Bool = Lower::Rt("ts_net_is_ipv6", &[At(0)]);
        fn canonical(Str, Num) -> Str = Lower::Rt("ts_net_canonical", &[At(0), At(1)]);
    }
}
