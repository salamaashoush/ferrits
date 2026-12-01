//! WebSockets, RFC 6455.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The connect, which leaves a socket on the loop: the handshake and every
    // frame after it are chained continuations.
    rt("ts_ws_connect", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32"],
       f(Flag::NONE, Flag::LOOP)),
    rt("ts_ws_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_ready_state", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_url", "ptr", &["ptr"], Flag::NOUNWIND),
    // The standard's registrations, one per event as the positional ones are:
    // what differs is the shape the listener is stored under.
    rt("ts_ws_add_open", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_ws_add_message", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_ws_add_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_ws_add_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_ws_get_open", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_get_message", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_get_close", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_get_error", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_binary_type", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_set_binary_type", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_ws_protocol", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_extensions", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ws_buffered", "double", &["ptr"], Flag::NOUNWIND),
    // Sending before the handshake has finished is an `InvalidStateError`,
    // which is node's own, so these two can throw.
    rt("ts_ws_send_text", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_ws_send_bytes", "void", &["ptr", "ptr"], Flag::LOOP),
    // Under a page (`runtime/ws_web.c`) the three can throw: a page sends
    // no control frame, and a browser refuses a close code outside 1000
    // and 3000 to 4999 by name.
    rt("ts_ws_ping", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_ws_pong", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_ws_close", "void", &["ptr", "double", "ptr"], Flag::LOOP),
    // The hang-up, which is the other half of `close`: no handshake, and the
    // peer sees the connection go rather than a close frame.
    rt("ts_ws_terminate", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The rooms a socket has joined, which is what `publish` sends to.
    rt("ts_ws_subscribe", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_unsubscribe", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_is_subscribed", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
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
    // The whole of `ws`'s option bag as an argument list rather than a struct,
    // because `abi-check` holds a helper's arguments against the table that
    // declares it and a struct passed by value would be a layout two files
    // agree on by hand.
    rt("ts_ws_server_new", "ptr",
       &["ptr", "double", "ptr", "ptr", "ptr", "double", "double", "double",
         "double", "double", "double", "i32", "i32", "i32", "i32", "i32",
         "i32", "i32", "i32", "i32"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    // The same server over one the program already has, which is `{ server }`
    // and is how an HTTP application and a WebSocket route share a port. It
    // binds nothing, so there is no backlog to choose.
    // A server over a TypeScript `http.Server`: made with nothing to bind,
    // chained behind the first over the same server, and handed each upgrade
    // with the socket's handle. `accept` may run the program's `verifyClient`
    // and `handleProtocols` and its `connection` listeners.
    rt("ts_ws_server_detached", "ptr",
       &["ptr", "ptr", "ptr", "double", "double", "double", "double", "double", "i32", "i32", "i32", "i32", "i32",
         "i32", "i32", "i32", "i32"], Flag::LOOP),
    rt("ts_ws_server_chain", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_accept", "double", &["ptr", "ptr", "ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_ws_server_attach", "ptr",
       &["ptr", "ptr", "ptr", "ptr", "double", "double", "double", "double",
         "double", "i32", "i32", "i32", "i32", "i32", "i32", "i32", "i32",
         "i32"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    // The path compare on its own, for a program routing upgrades by hand.
    rt("ts_ws_server_should_handle", "i32", &["ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_clients", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_address", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // One message to a room, framed once for all of it. A server masks
    // nothing, so what a broadcast sends is the same bytes for every socket.
    rt("ts_ws_server_publish_text", "double", &["ptr", "ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_publish_bytes", "double", &["ptr", "ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_connection", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_listening", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_close", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_ws_server_on_error", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
];
