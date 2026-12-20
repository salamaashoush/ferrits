//! `node:dgram`: UDP sockets, and what a datagram reports about where it came
//! from.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_udp_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Binding resolves a name, which blocks, so it goes to the pool; a numeric
    // host settles in the calling turn. Either way a failure is a rejected
    // promise rather than a throw, which is why none of these unwind.
    rt("ts_udp_bind", "ptr", &["ptr", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_receive", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_send", "ptr", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_fd", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_sender_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_sender_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Each of these is one `setsockopt`. A kernel that refuses one leaves the
    // socket as it was, which is what the membership pair's answer reports and
    // what the others have nothing to say about.
    rt("ts_udp_set_broadcast", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_set_ttl", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_set_multicast_ttl", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_set_multicast_loopback", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_add_membership", "i32", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_drop_membership", "i32", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // `node:dgram`'s own surface, which is the same socket under listeners.
    // Registering throws where the socket already has an operation
    // outstanding, so none of the four is NOUNWIND.
    rt("ts_dgram_create", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_udp_bind_to", "ptr", &["ptr", "ptr", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_send_to", "i32", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_address_info", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_on_message", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_udp_on_listening", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_udp_on_connect", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_udp_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_udp_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_udp_connect", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_connect_sync", "void", &["ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_udp_bind_sync", "void", &["ptr", "ptr", "double"], Flag::LOOP),
    rt("ts_udp_disconnect", "void", &["ptr"], Flag::LOOP),
    rt("ts_udp_remote_address_info", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_udp_get_recv_buf", "double", &["ptr"], Flag::LOOP),
    rt("ts_udp_set_recv_buf", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_udp_get_send_buf", "double", &["ptr"], Flag::LOOP),
    rt("ts_udp_set_send_buf", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_udp_get_send_queue_size", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_get_send_queue_count", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_ref", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_unref", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_udp_set_multicast_interface", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_udp_add_ssm", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_udp_drop_ssm", "void", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
];
