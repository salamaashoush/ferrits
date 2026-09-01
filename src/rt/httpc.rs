//! The HTTP/1.1 client, which answers the `Response` `runtime/http.c` lays out.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `fetch`, which is the one entry that can speak either scheme: the URL
    // says which at run time, so this is where the record layer is linked
    // from. `runtime/httpc.c` carries the rule that keeps it out of every
    // other program.
    rt("ts_fetch", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr", "i32"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    // `http.request` and `http.get`, which are plaintext by definition: node's
    // `https` half is a different module and would be a different entry.
    rt("ts_http_client_request", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
];
