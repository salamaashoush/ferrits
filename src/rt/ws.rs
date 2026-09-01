//! WebSockets, RFC 6455.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The connect, which leaves a socket on the loop: the handshake and every
    // frame after it are chained continuations.
    rt("ts_ws_connect", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NONE, Flag::LOOP)),
    rt("ts_ws_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_ready_state", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_url", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_protocol", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_buffered", "double", &["ptr"], Flag::NOUNWIND),
    // Sending before the handshake has finished is an `InvalidStateError`,
    // which is node's own, so these two can throw.
    rt("ts_ws_send_text", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_ws_send_bytes", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_ws_ping", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_pong", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_close", "void", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The four listeners, one helper each, which is what `src/api/event.rs`
    // names rather than a slot number.
    rt("ts_ws_on_open", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_on_message", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_on_close", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_on_error", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_on_ping", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_on_pong", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // The server, which is an `http.Server` with a hook on its upgrade. The
    // bind is a turn later than the constructor, so this leaves work on the
    // loop and answers before any of it has happened.
    rt("ts_ws_server_new", "ptr", &["ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_clients", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_address", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_connection", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_listening", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_close", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_error", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
];
