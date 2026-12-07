//! `node:dgram`, and the promise-returning half of it that node has no name
//! for.
//!
//! The split is `net`'s, and so is the reason for it. Node's `dgram.Socket` is
//! an `EventEmitter`: a datagram arrives as an event, and what it arrived with
//! is an `rinfo` object built beside the `Buffer` it was copied into. That is
//! two allocations per packet before the program has looked at either, and on
//! a socket doing anything at a rate it is the whole cost.
//!
//! So the real surface here is `dgram/promises`, and the shape follows what a
//! datagram is rather than what a callback needs. `receive(buf)` fills the
//! caller's own `Uint8Array` where it lies and answers how many bytes arrived,
//! which allocates nothing at all; who sent it is left on the socket and read
//! from there, because one receive may be outstanding at a time and there is
//! therefore never a question of which datagram is being asked about.
//!
//! `sendTo` is the other half of that. A destination that is already an
//! address is parsed on the loop thread and sent in the same turn, with no
//! resolver and no thread hand-off; only a name costs one. That is what
//! `node:dns` is built on, where every destination is a resolver's address and
//! going through a name lookup to reach one would be circular.
//!
//! Node's own exports are declared beside them and not built: each needs an
//! `EventEmitter` before it needs a socket, and the socket half is here.

use super::*;

/// What `socket.address()` answers, which is the same record `net` uses.
fn udp_address(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "AddressInfo")
}

members! {
    "dgram/promises" {
        // Loopback by default, for the reason `net/promises` has: a socket
        // that answers the whole network by accident is a worse mistake than
        // one that has to be told to. `bind(0, "")` is how a program asks for
        // every interface, in as many words.
        //
        // The third argument is what a multicast group of listeners on one
        // host needs and what a unicast port should not have: two processes
        // silently sharing one is a bug that presents as lost packets, so it
        // is asked for rather than always on.
        opt1 bind(Num, Str, Bool) -> (Promise<UdpSocket>) =
            Lower::Rt("ts_udp_bind", &[AtOr(1, S("127.0.0.1")), At(0), AtOr(2, B(false))]);
    }

    "UdpSocket.prototype" {
        // Port zero asks the kernel for one, so this is what it gave rather
        // than what was written.
        prop port() -> Num = Lower::Rt("ts_udp_port", &[Recv]);
        prop address() -> Str = Lower::Rt("ts_udp_address", &[Recv]);
        prop fd() -> Num = Lower::Rt("ts_udp_fd", &[Recv]);

        // Who sent the datagram the last `receive` answered. Two reads of one
        // socket cannot be outstanding at once, so there is no question of
        // which datagram this describes.
        prop senderAddress() -> Str = Lower::Rt("ts_udp_sender_address", &[Recv]);
        prop senderPort() -> Num = Lower::Rt("ts_udp_sender_port", &[Recv]);

        // The bytes go where the caller put them, which is what makes a
        // receive cost no copy and no allocation. The answer is how many
        // arrived; a datagram longer than the buffer is truncated, which is
        // what node does and what the socket API leaves no way around.
        fn receive(Bytes) -> (Promise<Num>) =
            Lower::Rt("ts_udp_receive", &[Recv, At(0)]);
        // A datagram goes whole or not at all, so the answer is the length
        // that was asked for and there is no partial write to resume.
        fn sendTo(Bytes, Num, Str) -> (Promise<Num>) =
            Lower::Rt("ts_udp_send", &[Recv, At(0), At(1), At(2)]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_udp_close", &[Recv]);

        // None of these can be waited for and none of them throws: a kernel
        // that refuses one leaves the socket as it was.
        fn setBroadcast(Bool) -> Void =
            Lower::Rt("ts_udp_set_broadcast", &[Recv, At(0)]);
        fn setTTL(Num) -> Void = Lower::Rt("ts_udp_set_ttl", &[Recv, At(0)]);
        fn setMulticastTTL(Num) -> Void =
            Lower::Rt("ts_udp_set_multicast_ttl", &[Recv, At(0)]);
        fn setMulticastLoopback(Bool) -> Void =
            Lower::Rt("ts_udp_set_multicast_loopback", &[Recv, At(0)]);
        // These two answer whether the kernel took it, where the setters above
        // have nothing to report: a group that could not be joined is a socket
        // that will hear nothing, which is worth knowing at the call.
        opt1 addMembership(Str, Str) -> Bool =
            Lower::Rt("ts_udp_add_membership", &[Recv, At(0), AtOr(1, S(""))]);
        opt1 dropMembership(Str, Str) -> Bool =
            Lower::Rt("ts_udp_drop_membership", &[Recv, At(0), AtOr(1, S(""))]);
    }

    "dgram" {
        // Node's own, over the same socket. A datagram delivered to a listener
        // and one answered to a caller are two surfaces over one object, which
        // is why they are two types: mixing them is then a type error rather
        // than something the runtime has to refuse at the call.
        fn createSocket(Str) -> DgramSocket = Lower::Rt("ts_dgram_create", &[At(0)]);
    }

    "dgram.Socket.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);

        // Node's default address is every interface rather than loopback, and
        // this is node's surface, so it is node's default. `dgram/promises` is
        // where the safer one lives, that name being ours to decide.
        opt0 bind(Num, Str) -> (Promise<Void>) =
            Lower::Rt("ts_udp_bind_to", &[Recv, AtOr(1, S("")), AtOr(0, F(0.0)), Const(B(false))]);
        opt0 bindSync(Num, Str) -> Void =
            Lower::Rt("ts_udp_bind_sync", &[Recv, AtOr(1, S("")), AtOr(0, F(0.0))]);
        opt1 connect(Num, Str) -> (Promise<Void>) =
            Lower::Rt("ts_udp_connect", &[Recv, At(0), AtOr(1, S(""))]);
        opt1 connectSync(Num, Str) -> Void =
            Lower::Rt("ts_udp_connect_sync", &[Recv, At(0), AtOr(1, S(""))]);
        fn disconnect() -> Void = Lower::Rt("ts_udp_disconnect", &[Recv]);
        opt1 send(Bytes, Num, Str) -> Bool =
            Lower::Rt("ts_udp_send_to", &[Recv, At(0), AtOr(1, F(0.0)), AtOr(2, S(""))]);
        opt1 sendto(Bytes, Num, Str) -> Bool =
            Lower::Rt("ts_udp_send_to", &[Recv, At(0), AtOr(1, F(0.0)), AtOr(2, S(""))]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_udp_close", &[Recv]);
        fn address() -> _ from udp_address = Lower::Rt("ts_udp_address_info", &[Recv, Ops]);
        fn remoteAddress() -> _ from udp_address = Lower::Rt("ts_udp_remote_address_info", &[Recv, Ops]);

        fn getRecvBufferSize() -> Num = Lower::Rt("ts_udp_get_recv_buf", &[Recv]);
        fn setRecvBufferSize(Num) -> Void = Lower::Rt("ts_udp_set_recv_buf", &[Recv, At(0)]);
        fn getSendBufferSize() -> Num = Lower::Rt("ts_udp_get_send_buf", &[Recv]);
        fn setSendBufferSize(Num) -> Void = Lower::Rt("ts_udp_set_send_buf", &[Recv, At(0)]);
        fn getSendQueueSize() -> Num = Lower::Rt("ts_udp_get_send_queue_size", &[Recv]);
        fn getSendQueueCount() -> Num = Lower::Rt("ts_udp_get_send_queue_count", &[Recv]);
        fn ref() -> Self = Lower::Rt("ts_udp_ref", &[Recv]);
        fn unref() -> Self = Lower::Rt("ts_udp_unref", &[Recv]);

        fn setBroadcast(Bool) -> Void =
            Lower::Rt("ts_udp_set_broadcast", &[Recv, At(0)]);
        fn setTTL(Num) -> Void = Lower::Rt("ts_udp_set_ttl", &[Recv, At(0)]);
        fn setMulticastTTL(Num) -> Void =
            Lower::Rt("ts_udp_set_multicast_ttl", &[Recv, At(0)]);
        fn setMulticastLoopback(Bool) -> Void =
            Lower::Rt("ts_udp_set_multicast_loopback", &[Recv, At(0)]);
        fn setMulticastInterface(Str) -> Void =
            Lower::Rt("ts_udp_set_multicast_interface", &[Recv, At(0)]);
        opt1 addMembership(Str, Str) -> Bool =
            Lower::Rt("ts_udp_add_membership", &[Recv, At(0), AtOr(1, S(""))]);
        opt1 dropMembership(Str, Str) -> Bool =
            Lower::Rt("ts_udp_drop_membership", &[Recv, At(0), AtOr(1, S(""))]);
        opt2 addSourceSpecificMembership(Str, Str, Str) -> Void =
            Lower::Rt("ts_udp_add_ssm", &[Recv, At(0), At(1), AtOr(2, S(""))]);
        opt2 dropSourceSpecificMembership(Str, Str, Str) -> Void =
            Lower::Rt("ts_udp_drop_ssm", &[Recv, At(0), At(1), AtOr(2, S(""))]);
    }
}
