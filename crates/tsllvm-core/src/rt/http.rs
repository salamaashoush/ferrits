//! The HTTP server, and the `Request`, `Response` and `Headers` around it.

use super::{Flag, Rt, f, f3, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The HTTP server. The handler is called from the runtime, so `ts_serve`
    // is where an exception from one would surface; everything else here is a
    // read or a settle and none of it throws.
    rt("ts_serve", "ptr", &["ptr", "double", "ptr"], Flag::LOOP),
    // The same on several threads: the worker body and its end are the file
    // that called `serve`, run on each of them up to the call.
    rt("ts_serve_workers", "ptr", &["ptr", "double", "ptr", "double", "ptr", "ptr"], Flag::LOOP),
    // The same server with a record layer under it. The context is the
    // listener's and every connection it accepts negotiates before its first
    // request is read.
    rt("ts_serve_tls", "ptr", &["ptr", "double", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_done", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_form_data", "ptr", &["ptr", "ptr", "i32", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A built `Request`'s own settings, read where it is made and answered
    // as the standard's words.
    rt("ts_request_set_word", "void", &["ptr", "i32", "ptr"], Flag::LOOP),
    rt("ts_request_word", "ptr", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_set_redirect", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_redirect", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_set_signal", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_signal", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_set_keepalive", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_keepalive", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_set_referrer", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_referrer", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_set_integrity", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_integrity", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `Request` and a `Response` are one object under two types, so one
    // counting pair and one set of accessors serves both halves.
    rt("ts_msg_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_await_msg_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_await_msg_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_method", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_url", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_url", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_status", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Both halves of a body, and each answers a promise because that is what
    // the specification says it answers. A body is buffered by the time a
    // handler runs, so both settle before they are handed over.
    rt("ts_msg_text", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_bytes", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_blob", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_body_used", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The other two ways a body leaves. `json` answers an `unknown`, which is
    // what a document read from outside the program is, so the module has to
    // hand the runtime that encoding first: `Flag::UNKNOWN` is what says so.
    rt("ts_msg_json", "ptr", &["ptr"], f3(Flag::NOUNWIND, Flag::LOOP, Flag::UNKNOWN)),
    rt("ts_msg_array_buffer", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The three a response carries besides its status, none of which can be
    // derived from it.
    rt("ts_msg_ok", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_status_text", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_redirected", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_type", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // What the upgrade request a `WebSocketServer` hands over answers beside
    // its headers: what the peer spoke, and the wire's own rows.
    rt("ts_msg_http_version", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_raw_headers", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `new Request(url, init)`, which is the same object a `Response` is under
    // the other type. It throws where the URL does not parse.
    rt("ts_request_new", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr", "i32"], Flag::LOOP),
    // Two responses over one body. It throws, because cloning one that has
    // been read is a `TypeError` rather than a second empty response.
    rt("ts_msg_clone", "ptr", &["ptr"], Flag::LOOP),
    // The two statics that build a response rather than answering about one.
    // `redirect` throws for a status the standard does not name.
    rt("ts_response_redirect", "ptr", &["ptr", "double"], Flag::LOOP),
    rt("ts_response_error", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // What `[...headers]`, `keys()` and `values()` answer, in the order the
    // standard iterates: sorted by name, `set-cookie` a row at a time.
    // A copy rather than a second name for one set, which is what the
    // standard's "fill a header list" is: mutating either afterwards leaves
    // the other alone.
    rt("ts_headers_copy", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_keys", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_values", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_entries", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The one helper here that calls back into the program, so it is the one
    // that can unwind.
    rt("ts_headers_for_each", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_msg_body_stream", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_headers", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new_bytes", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new_stream", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new_blob", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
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
    // An init that is a value rather than written out at the call: each
    // entry is normalised and validated as the standard's `append` does it,
    // so a name or a value that is no header is a `TypeError` here.
    rt("ts_headers_fill", "void", &["ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_headers_fill_record", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_headers_fill_lists", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_headers_fill_from", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `Response` init read off a value, in the standard's order: the status
    // and the reason phrase, the headers, then the status against the body.
    rt("ts_msg_set_status_text", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_response_init", "void", &["ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_response_init_headers", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_init_done", "void", &["ptr"], Flag::LOOP),
    rt("ts_response_type_last", "void", &["ptr"], Flag::NOUNWIND),
    // And a `Request`'s: made from its input, each member the init has
    // applied, and the checks that need all of it made at the end.
    rt("ts_request_from", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_method", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_request_init_headers", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_body", "void", &["ptr", "ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_blob", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_stream", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_request_init_signal", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_redirect", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_request_init_word", "void", &["ptr", "i32", "ptr"], Flag::LOOP),
    rt("ts_request_init_keepalive", "void", &["ptr", "i32", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_referrer", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_integrity", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_request_init_dispatcher", "void", &["i32"], Flag::LOOP),
    rt("ts_request_init_duplex", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_request_init_duplex_present", "void", &["ptr", "i32"], Flag::LOOP),
    rt("ts_request_init_done", "void", &["ptr", "ptr"], Flag::LOOP),

    rt("ts_msg_header_record", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
];
