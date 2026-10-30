//! The HTTP/1.1 client, which answers the `Response` `runtime/http.c` lays out.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `fetch`, which speaks either scheme: the URL says which at run time,
    // so this is where the record layer is linked from.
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
];
