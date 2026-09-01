//! `node:crypto`, and the WebCrypto surface beside it.
//!
//! The primitives are cheap to vendor and the protocol is not: libsodium adds
//! 34 KB with dead stripping while OpenSSL adds 6.89 MB for one `SSL_CTX_new`,
//! because its provider graph self-registers and defeats the linker. That
//! figure said 4.55 MB until it was measured against `openssl-3.6.3` built
//! static, which is 6,892,224 bytes stripped.
//!
//! `NEXT-TLS.md` settles what to vendor instead, and it is mbedTLS 3.6 under
//! Apache-2.0: 510,528 bytes for a client that verifies a chain, against
//! rustls at 1,491,864 for one that implements none of this file's surface.

use super::*;

members! {
    "crypto" {
        fn randomUUID() -> Str = Lower::Todo;
        fn randomBytes(Num) -> Str = Lower::Todo;
        fn createHash(Str) -> Str = Lower::Todo;
        fn timingSafeEqual(Str, Str) -> Bool = Lower::Todo;
    }
}
