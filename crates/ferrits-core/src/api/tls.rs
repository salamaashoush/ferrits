//! What `lib/node/tls.ts` makes its contexts with, the one piece of `node:tls`
//! that is a table: a socket's record layer is its stream handle's, in
//! `api/stream_wrap.rs`.
//!
//! **Trust anchors are the system's.** Node bundles Mozilla's list, which is
//! 69,632 bytes in every binary and a list that goes stale between releases;
//! this reads the store the platform keeps up to date, as every other native
//! toolchain does. It is a divergence, it is named in `ROADMAP.md`, and a
//! program that wants an exact set passes `ca`.

use super::*;

members! {
    // The certificate, the key, the roots and the ALPN list as PEM and
    // comma-separated text, an empty string where the option is absent,
    // whether a client's roots are loaded and whether it is a server's.
    "ferrits:internal/tls_wrap" {
        fn createContext(Str, Str, Str, Str, Bool, Bool) -> SecureContext =
            Lower::Rt("ts_tlsctx_new", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        // What this build trusts, each entry the PEM text as it is stored, so
        // a program can hand one straight back as `ca`.
        prop rootCertificates() -> [Str] = Lower::Rt("ts_tls_root_certificates", &[]);
    }

    "SecureContext.prototype" {
        // `minVersion`, `maxVersion`, the TLS 1.2 `ciphers`, `ecdhCurve`,
        // `secureOptions` with `honorCipherOrder` folded in,
        // `sessionIdContext` and `sessionTimeout`, an empty string or zero
        // where the option is absent. The answer is the reason one was
        // refused, empty where none was.
        fn configure(Str, Str, Str, Str, Num, Str, Num) -> Str =
            Lower::Rt("ts_tlsctx_configure", &[Recv, At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn getTicketKeys() -> Buffer = Lower::Rt("ts_tlsctx_ticket_keys", &[Recv]);
        fn setTicketKeys(Bytes) -> Void = Lower::Rt("ts_tlsctx_set_ticket_keys", &[Recv, At(0)]);
    }
}
