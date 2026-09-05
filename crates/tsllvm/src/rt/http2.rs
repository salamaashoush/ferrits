//! `node:http2`'s client, over nghttp2.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The session over a socket the TLS layer negotiated. It checks that ALPN
    // chose `h2` and refuses otherwise, so this one can raise: a server that
    // answered `http/1.1` would be sent a client preface it cannot read.
    rt("ts_http2_new", "ptr", &["ptr", "ptr"], f(Flag::NONE, Flag::LOOP)),
    // The two halves of `connect` joined: the handshake's promise in, the
    // session's out, so a program awaits one rather than two.
    rt("ts_http2_session_of", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // One request, which answers a `Response` when its stream ends. Every
    // outcome meets there: a reset, a refusal and a body are all the stream
    // closing, so nothing here throws.
    rt("ts_http2_request", "ptr", &["ptr", "ptr", "ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_closed", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_alpn", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The server: a TLS listener, the context every connection negotiates
    // with, and the handler each request runs.
    rt("ts_http2_serve", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_server_done", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_server_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_server_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_server_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_server_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `getPackedSettings`, which touches no session: the buffer is the right
    // length because the compiler counted the entries, and each entry is
    // written where it belongs rather than appended. `put` raises, being where
    // a value outside node's range for that setting is refused.
    rt("ts_http2_settings_new", "ptr", &["double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http2_settings_put", "void",
       &["ptr", "double", "double", "double", "double", "double", "ptr"],
       f(Flag::NONE, Flag::LOOP)),
];
