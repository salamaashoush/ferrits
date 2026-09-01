//! `node:tls`. Everything here leaves work on the loop, so everything carries
//! `LOOP`.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `https.createServer`, which is `http.createServer` with a context on it.
    rt("ts_https_create_server", "ptr", &["ptr"], Flag::LOOP),
    // The context, which reads PEM and can refuse it: a certificate that does
    // not parse is an error where it is written rather than a handshake that
    // fails later, so this one is not `NOUNWIND`.
    rt("ts_tlsctx_new", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32", "i32"], Flag::NONE),
    rt("ts_tlsctx_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_tlsctx_drop", "void", &["ptr"], Flag::NOUNWIND),

    // The connect and the accept, each of which is a TCP operation and the
    // handshake over it, chained in C so the program awaits one promise.
    rt("ts_tls_connect", "ptr", &["ptr", "double", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_accept", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // What the handshake settled. None of these can fail: a socket that never
    // negotiated answers the empty string rather than throwing, which is what
    // node's own do.
    rt("ts_tls_alpn", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_authorized", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_auth_error", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_protocol", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cipher", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_peer_subject", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_peer_issuer", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The roots this build trusts, read from the store rather than bundled,
    // and the session a connection negotiated. Neither can fail: a machine
    // with no store has nothing trusted and says so with an empty array, and a
    // connection with no ticket has no session.
    rt("ts_tls_root_certificates", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_get_session", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
];
