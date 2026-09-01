//! The HTTP/1.1 client, which answers the `Response` `runtime/http.c` lays out.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `fetch`, which is the one entry that can speak either scheme: the URL
    // says which at run time, so this is where the record layer is linked
    // from. `runtime/httpc.c` carries the rule that keeps it out of every
    // other program.
    // Three body slots and never more than one filled: a string, some bytes,
    // or a stream pulled a chunk at a time. Which it is decides the framing
    // and the media type, and the lowering knows because it has the type.
    rt("ts_fetch", "ptr",
       &["ptr", "ptr", "ptr", "ptr", "ptr", "ptr", "i32", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    // The same, where the program built the request rather than writing an
    // init at the call. Everything is read off the message.
    rt("ts_fetch_request", "ptr", &["ptr", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    // `http.request` and `https.request`, which hand the program a request
    // rather than a promise: it is written into, ended, and answers through a
    // `response` event. The object is the same one `fetch` drives, so the
    // writer, the parser, the pool and the redirects are one implementation
    // and only the report differs.
    rt("ts_http_request", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_https_request", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_headers", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_write", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_write_bytes", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_end", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_end_str", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_end_bytes", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_destroy", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The two events a request has. A listener registers and returns, and the
    // answer arrives after that, which is the rule every emitter here follows.
    rt("ts_creq_on_response", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_on_error", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
];
