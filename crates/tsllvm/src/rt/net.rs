//! The promise-shaped sockets under `net/promises`, and the addresses either
//! end reports.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The address grammar, which is `addr.c` rather than `net.c` and so is not
    // marked `LOOP`: none of it opens a descriptor, and a program that only
    // validates an address should not link the poller to do it.
    rt("ts_net_is_ip", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_net_is_ipv4", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_net_is_ipv6", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_net_canonical", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    // Sockets. A `Listener` and a `Socket` are one counted object under two
    // types, so there is one counting pair and the accessors are shared where
    // the question is the same one asked of either end.
    rt("ts_set_null", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_watch_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_fd", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_peer_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_peer_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The name lookup goes to the pool and everything after it is a
    // non-blocking syscall on the loop thread, so none of these can throw:
    // a failure is a rejected promise like any other.
    rt("ts_listen_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_connect_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_accept_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_read", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_write", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_shutdown", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

];
