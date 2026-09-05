//! Server-sent events, both ends.
//!
//! Two units rather than one, which is not a filing decision: the client
//! reaches `ts_fetch` and `ts_fetch` is where the record layer is linked, so a
//! program that only serves an event stream would otherwise carry BoringSSL's
//! SSL layer for a client it never opens. `runtime/httpc.c` is separate from
//! `runtime/http.c` for the same reason and it is the same 1.2 MB.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The server. Everything here writes into a stream the program hands to a
    // `Response`, so all of it leaves work on the loop.
    rt("ts_sse_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_send", "void", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_retry", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_comment", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_close", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_body", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_buffered", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_sse_response", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // The client, which opens a connection in its constructor and holds one or
    // a timer from then on.
    rt("ts_eventsource_new", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_url", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_ready_state", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_last_id", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_close", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_on_open", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_on_message", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_eventsource_on_error", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
];
