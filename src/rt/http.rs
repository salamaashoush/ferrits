//! The HTTP server, and the `Request`, `Response` and `Headers` around it.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The HTTP server. The handler is called from the runtime, so `ts_serve`
    // is where an exception from one would surface; everything else here is a
    // read or a settle and none of it throws.
    rt("ts_serve", "ptr", &["ptr", "double", "ptr"], Flag::LOOP),
    // The same server with a record layer under it, which is `node:https`. The
    // context is the listener's and every connection it accepts negotiates
    // before its first request is read.
    rt("ts_serve_tls", "ptr", &["ptr", "double", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_done", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `Request` and a `Response` are one object under two types, so one
    // counting pair and one set of accessors serves both halves.
    rt("ts_msg_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_method", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_url", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_status", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Both halves of a body, and each answers a promise because that is what
    // the specification says it answers. A body is buffered by the time a
    // handler runs, so both settle before they are handed over.
    rt("ts_msg_text", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_bytes", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_body_used", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_body_stream", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_headers", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new_bytes", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new_stream", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The one member of a `Response` init that is not a header. It throws,
    // because a status outside the range is a `RangeError` rather than a
    // response nobody can read.
    rt("ts_msg_set_status", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_headers_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_get", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_set", "void", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_has", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Appending keeps both values: one row joined by a comma for every name but
    // `Set-Cookie`, which the Fetch standard never combines because its value
    // may hold one. That is the only name this file's row list may repeat.
    rt("ts_headers_append", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_headers_set_cookie", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_headers_delete", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // `node:http`'s own server, which is the same one under listeners: the
    // request listener is handed a response to fill in, and the promise that
    // finishing it settles is what `serve`'s machinery parks on.
    rt("ts_http_create_server", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_listen", "void", &["ptr", "ptr", "double"], Flag::LOOP),
    rt("ts_res_status", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_res_write", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_res_write_bytes", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_res_end", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_res_end_str", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_res_end_bytes", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_res_set_header", "void", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_res_get_header", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_header_record", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // What `req.on("data")` and `req.on("end")` store. The body is already
    // buffered by the time a handler runs, so neither leaves anything on the
    // loop; they carry `LOOP` because `http.c` owns it and `abi-check` holds
    // the flag against the unit that defines a helper rather than against what
    // it does.
    rt("ts_msg_on_data", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_on_end", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_address_info", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_on_request", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_http_on_listening", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_http_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_http_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
];
