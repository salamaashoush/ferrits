//! node's QUIC binding, in `runtime/quic.c`. Everything here leaves work on
//! the loop, a socket or a timer, so everything carries `LOOP`; the calls
//! that may run the program's functions are not `nounwind`.

use super::{Flag, Rt, f, rt};

const R: Flag = f(Flag::NOUNWIND, Flag::LOOP);

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_quic_endpoint_new", "ptr", &["ptr", "double"], Flag::LOOP),
    rt("ts_quic_endpoint_dup", "void", &["ptr"], R),
    rt("ts_quic_endpoint_drop", "void", &["ptr"], R),
    rt("ts_quic_endpoint_listen", "double", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_quic_endpoint_connect", "ptr", &["ptr", "ptr", "double", "ptr", "ptr", "ptr", "i32"], Flag::LOOP),
    rt("ts_quic_endpoint_address", "ptr", &["ptr"], R),
    rt("ts_quic_endpoint_port", "double", &["ptr"], R),
    rt("ts_quic_endpoint_busy", "i32", &["ptr"], R),
    rt("ts_quic_endpoint_close", "void", &["ptr"], R),
    rt("ts_quic_endpoint_ref", "void", &["ptr"], R),
    rt("ts_quic_endpoint_unref", "void", &["ptr"], R),
    rt("ts_quic_session_dup", "void", &["ptr"], R),
    rt("ts_quic_session_drop", "void", &["ptr"], R),
    rt("ts_quic_session_callbacks", "void", &["ptr", "ptr", "ptr", "ptr"], R),
    rt("ts_quic_session_start", "void", &["ptr"], Flag::LOOP),
    rt("ts_quic_session_open_stream", "double", &["ptr", "i32"], R),
    rt("ts_quic_session_send_headers", "double", &["ptr", "double", "ptr", "i32", "i32"], Flag::LOOP),
    rt("ts_quic_session_write", "double", &["ptr", "double", "ptr", "double"], Flag::LOOP),
    rt("ts_quic_session_end", "double", &["ptr", "double"], Flag::LOOP),
    rt("ts_quic_session_reset_stream", "void", &["ptr", "double", "double"], Flag::LOOP),
    rt("ts_quic_session_close", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_quic_session_closed", "i32", &["ptr"], R),
    rt("ts_quic_session_is_h3", "i32", &["ptr"], R),
    rt("ts_quic_session_alpn", "ptr", &["ptr"], R),
    rt("ts_quic_session_servername", "ptr", &["ptr"], R),
    rt("ts_quic_session_remote_address", "ptr", &["ptr"], R),
    rt("ts_quic_session_remote_port", "double", &["ptr"], R),
];
