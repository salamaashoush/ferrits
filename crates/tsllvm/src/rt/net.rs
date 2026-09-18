//! `node:net`: listeners, sockets and the addresses either end reports.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The address grammar, which is `addr.c` rather than `net.c` and so is not
    // marked `LOOP`: none of it opens a descriptor, and a program that only
    // validates an address should not link the poller to do it.
    rt("ts_net_is_ip", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_net_is_ipv4", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_net_is_ipv6", "i32", &["ptr"], Flag::NOUNWIND),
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
    rt("ts_watch_peer_family", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The counting pair for the record travels as an argument: this side can
    // build the bytes and can never name the shape it built.
    rt("ts_watch_address_info", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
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

    // The event-shaped half, which is `node:net`'s own surface over the same
    // watcher. Registering throws where the socket already has an operation
    // outstanding, or where the event already has a listener, so none of these
    // is NOUNWIND.
    rt("ts_net_create_server", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_server_listen", "void", &["ptr", "ptr", "double"], Flag::LOOP),
    rt("ts_socket_write_now", "i32", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_socket_write_str", "i32", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_socket_write_callback", "void", &["ptr", "i32", "ptr"], Flag::LOOP),
    rt("ts_socket_end_now", "void", &["ptr"], Flag::LOOP),
    rt("ts_socket_destroy", "void", &["ptr"], Flag::LOOP),
    // Node's socket options and readings. The two `setsockopt`s reach the
    // descriptor whichever unit owns it, so they work on `req.socket` too.
    rt("ts_socket_set_no_delay", "void", &["ptr", "i32"], Flag::LOOP),
    rt("ts_socket_set_keep_alive", "void", &["ptr", "i32", "double"], Flag::LOOP),
    rt("ts_socket_set_timeout", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_socket_pause", "void", &["ptr"], Flag::LOOP),
    rt("ts_socket_resume", "void", &["ptr"], Flag::LOOP),
    rt("ts_socket_bytes_read", "double", &["ptr"], Flag::LOOP),
    rt("ts_socket_bytes_written", "double", &["ptr"], Flag::LOOP),
    rt("ts_socket_destroyed", "i32", &["ptr"], Flag::LOOP),
    rt("ts_socket_connecting", "i32", &["ptr"], Flag::LOOP),
    rt("ts_socket_pending", "i32", &["ptr"], Flag::LOOP),
    rt("ts_socket_ready_state", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_socket_ref", "void", &["ptr"], Flag::LOOP),
    rt("ts_socket_unref", "void", &["ptr"], Flag::LOOP),
    rt("ts_socket_on_timeout", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_socket_on_finish", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    // One per event. The third argument is which of `on`, `once` and `off`
    // this is, and the fourth is the counting pair for whichever of the
    // listener's parameters is a record, or null where none is: the runtime
    // hands a record over and has to release it, and the pair that does that
    // is the one the compiler emitted for the shape. It is: three helpers per event would be thirty names where ten
    // do. A slot number instead of a name would be a constant on each side
    // with nothing comparing them; a named helper is checked already.
    rt("ts_server_on_listening", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_server_on_connection", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_server_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_server_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_socket_on_data", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_socket_on_end", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_socket_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_socket_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_socket_on_drain", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_socket_on_connect", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_net_connect", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
];
