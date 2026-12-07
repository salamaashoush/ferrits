//! The record layer `lib/node/tls.ts` puts under a stream handle, and what
//! it reads back. Everything here leaves work on the loop, so everything
//! carries `LOOP`.

use super::{Flag, Rt, f, f3, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The context, which reads PEM and can refuse it: a certificate that does
    // not parse is an error where it is written rather than a handshake that
    // fails later, so this one is not `NOUNWIND`.
    rt("ts_tlsctx_new", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32", "i32"], Flag::NONE),
    // The handshake's first move runs here, and a failure there is heard by
    // the program's function on the spot.
    rt("ts_stream_wrap_start_tls", "double",
       &["ptr", "ptr", "i32", "ptr", "i32", "i32", "ptr", "i32", "ptr", "ptr", "ptr"], Flag::LOOP),
    // A paused handshake carried on, which is where `oncert`'s answer runs.
    rt("ts_stream_wrap_cert_done", "void", &["ptr", "ptr"], Flag::LOOP),
    // The context's other options, answering the reason one was refused.
    rt("ts_tlsctx_configure", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr", "double", "ptr", "double"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tlsctx_ticket_keys", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tlsctx_set_ticket_keys", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tlsctx_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_tlsctx_drop", "void", &["ptr"], Flag::NOUNWIND),


    // What the handshake settled. None of these can fail: a socket that never
    // negotiated answers the empty string rather than throwing, which is what
    // node's own do.
    rt("ts_tls_alpn", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_protocol", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cipher", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_verify_code", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_verify_message", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_has_peer_cert", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_servername", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_session_reused", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cipher_standard", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `getPeerCertificate`, a field at a time. One call each rather than one
    // that builds the object, because the object is a shape the compiler
    // interned and the runtime never names a shape; it is also what lets a
    // program that reads one field link one accessor.
    //
    // `subject` and `issuer` carry `unknown`, a distinguished name being
    // allowed two of the same attribute and node answering an array where it
    // has them, which is the rule `querystring.parse` already has.
    rt("ts_tls_cert_subject", "ptr", &["ptr"], f3(Flag::NOUNWIND, Flag::LOOP, Flag::UNKNOWN)),
    rt("ts_tls_cert_issuer", "ptr", &["ptr"], f3(Flag::NOUNWIND, Flag::LOOP, Flag::UNKNOWN)),
    rt("ts_tls_cert_altname", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_info_access", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_ca", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_modulus", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_exponent", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_asn1_curve", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_nist_curve", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_bits", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_pubkey", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_raw", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_valid_from", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_valid_to", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_fingerprint", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_serial", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_cert_ext_key_usage", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The roots this build trusts, read from the store rather than bundled,
    // and the session a connection negotiated. Neither can fail: a machine
    // with no store has nothing trusted and says so with an empty array, and a
    // connection with no ticket has no session.
    rt("ts_tls_root_certificates", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_get_session", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_get_finished", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_get_peer_finished", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_export_keying_material", "ptr", &["ptr", "double", "ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_get_ticket", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_tls_local_cert_raw", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
];
