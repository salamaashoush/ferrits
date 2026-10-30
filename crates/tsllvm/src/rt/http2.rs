//! node's `Http2Session` binding, in `runtime/http2.c`.
//!
//! `receive` and `send` call the program's functions, which may throw, so
//! neither is `nounwind`; the rest are.

use super::{Flag, Rt, rt};

const R: Flag = Flag::NOUNWIND;

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_http2_session_new", "ptr", &["i32", "double"], R),
    rt("ts_http2_session_dup", "void", &["ptr"], R),
    rt("ts_http2_session_drop", "void", &["ptr"], R),
    rt("ts_http2_strerror", "ptr", &["double"], R),
    rt("ts_http2_session_receive", "double", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_http2_session_send", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_http2_session_want_read", "i32", &["ptr"], R),
    rt("ts_http2_session_want_write", "i32", &["ptr"], R),
    rt("ts_http2_session_request", "double", &["ptr", "ptr", "ptr", "i32", "i32"], R),
    rt("ts_http2_session_respond", "double", &["ptr", "double", "ptr", "ptr", "i32", "i32"], R),
    rt("ts_http2_session_headers", "double", &["ptr", "double", "ptr", "ptr", "i32"], R),
    rt("ts_http2_session_push", "double", &["ptr", "double", "ptr", "ptr"], R),
    rt("ts_http2_session_write", "double", &["ptr", "double", "ptr", "double"], R),
    rt("ts_http2_session_end", "double", &["ptr", "double"], R),
    rt("ts_http2_session_rst", "double", &["ptr", "double", "double"], R),
    rt("ts_http2_session_goaway", "double", &["ptr", "double", "double", "ptr"], R),
    rt("ts_http2_session_ping", "double", &["ptr", "ptr"], R),
    rt("ts_http2_session_altsvc", "double", &["ptr", "double", "ptr", "ptr"], R),
    rt("ts_http2_session_origin", "double", &["ptr", "ptr"], R),
    rt("ts_http2_session_settings", "double", &["ptr", "ptr"], R),
    rt("ts_http2_session_local_setting", "double", &["ptr", "double"], R),
    rt("ts_http2_session_remote_setting", "double", &["ptr", "double"], R),
    rt("ts_http2_session_state", "double", &["ptr", "double"], R),
    rt("ts_http2_session_stream_state", "double", &["ptr", "double", "double"], R),
    rt("ts_http2_session_set_local_window", "double", &["ptr", "double"], R),
    rt("ts_http2_session_destroy", "void", &["ptr"], R),
];
