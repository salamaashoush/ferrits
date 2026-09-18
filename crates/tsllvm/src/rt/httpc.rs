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
    rt("ts_creq_destroy", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_abort", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_header_record", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_header_names", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_set_no_delay", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_set_keep_alive", "void", &["ptr", "i32", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_path", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_method", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_host", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_protocol", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_sent", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_finished", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_destroyed", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_reused", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The two events a request has. A listener registers and returns, and the
    // answer arrives after that, which is the rule every emitter here follows.
    rt("ts_creq_on_response", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_on_error", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_on_timeout", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_on_close", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_on_finish", "void", &["ptr", "ptr", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    // Node's request options, each applied before `end` sends anything, and
    // the URL node's `(options)` shape assembles from its parts. That one
    // throws for a protocol the module does not speak, which is node's own
    // `TypeError` at the call.
    rt("ts_creq_set_timeout", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_set_signal", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_set_agent", "void", &["ptr", "ptr", "i1"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `http.Agent`: a pool and its policy. The two globals are the modules'
    // own, and one made with `new` starts from node's defaults for one.
    rt("ts_agent_global", "ptr", &["i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_keep_alive", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_set_keep_alive", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_keep_alive_msecs", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_set_keep_alive_msecs", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_max_sockets", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_set_max_sockets", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_max_free", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_set_max_free", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_max_total", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_set_max_total", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_timeout", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_set_timeout", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_scheduling", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_set_scheduling", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_agent_protocol", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_default_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agent_destroy", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_set_host", "void", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_set_auth", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_creq_set_tls", "void", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_url_from", "ptr", &["ptr", "ptr", "ptr", "double", "ptr", "double", "i32"],
       Flag::LOOP),
];
