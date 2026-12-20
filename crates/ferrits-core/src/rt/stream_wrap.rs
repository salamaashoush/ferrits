//! node's `stream_wrap` handle, in `runtime/stream_wrap.c`.
//!
//! The unit owns the loop: reading and a write that waits are registrations
//! with the poller. None calls a program's function where it is called, the
//! callbacks running from the loop, so none unwinds.

use super::{Flag, Rt, f, rt};

const L: Flag = f(Flag::NOUNWIND, Flag::LOOP);

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_stream_wrap_open", "ptr", &["double"], L),
    rt("ts_stream_wrap_tls_error", "ptr", &["ptr"], L),
    rt("ts_stream_wrap_on_read", "void", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_on_write", "void", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_read_start", "double", &["ptr"], L),
    rt("ts_stream_wrap_read_stop", "double", &["ptr"], L),
    rt("ts_stream_wrap_write", "double", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_write_utf8", "double", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_write_latin1", "double", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_write_http", "double", &["ptr", "ptr", "ptr", "i32", "i32"], L),
    rt("ts_stream_wrap_writev", "double", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_shutdown", "double", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_close", "void", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_fd", "double", &["ptr"], L),
    rt("ts_stream_wrap_bytes_read", "double", &["ptr"], L),
    rt("ts_stream_wrap_bytes_written", "double", &["ptr"], L),
    rt("ts_stream_wrap_queue_size", "double", &["ptr"], L),
    rt("ts_tcp_wrap_new", "ptr", &[], L),
    rt("ts_pipe_wrap_new", "ptr", &[], L),
    rt("ts_tcp_wrap_bind", "double", &["ptr", "ptr", "double", "double"], L),
    rt("ts_pipe_wrap_bind", "double", &["ptr", "ptr"], L),
    rt("ts_pipe_wrap_fchmod", "double", &["ptr", "double"], L),
    rt("ts_stream_wrap_listen", "double", &["ptr", "double", "ptr"], L),
    rt("ts_tcp_wrap_connect", "double", &["ptr", "ptr", "double", "ptr"], L),
    rt("ts_pipe_wrap_connect", "double", &["ptr", "ptr", "ptr"], L),
    rt("ts_tcp_wrap_getsockname", "double", &["ptr"], L),
    rt("ts_tcp_wrap_getpeername", "double", &["ptr"], L),
    rt("ts_tcp_wrap_sock_address", "ptr", &["ptr"], L),
    rt("ts_tcp_wrap_peer_address", "ptr", &["ptr"], L),
    rt("ts_tcp_wrap_sock_port", "double", &["ptr"], L),
    rt("ts_tcp_wrap_peer_port", "double", &["ptr"], L),
    rt("ts_tcp_wrap_sock_family", "double", &["ptr"], L),
    rt("ts_tcp_wrap_peer_family", "double", &["ptr"], L),
    rt("ts_tcp_wrap_set_no_delay", "double", &["ptr", "i32"], L),
    rt("ts_tcp_wrap_set_keep_alive", "double", &["ptr", "i32", "double"], L),
    rt("ts_tcp_wrap_set_tos", "double", &["ptr", "double"], L),
    rt("ts_tcp_wrap_get_tos", "double", &["ptr"], L),
    rt("ts_stream_wrap_ref", "void", &["ptr"], L),
    rt("ts_stream_wrap_unref", "void", &["ptr"], L),
    rt("ts_stream_wrap_has_ref", "i32", &["ptr"], L),
    rt("ts_tcp_wrap_reset", "double", &["ptr", "ptr"], L),
    rt("ts_stream_wrap_dup", "void", &["ptr"], L),
    rt("ts_stream_wrap_drop", "void", &["ptr"], L),
];
