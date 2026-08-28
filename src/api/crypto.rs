//! `node:crypto`, and the WebCrypto surface beside it.
//!
//! The primitives are cheap to vendor and the protocol is not: libsodium adds
//! 34 KB with dead stripping while OpenSSL adds 4.55 MB for one `SSL_CTX_new`,
//! because its provider graph self-registers and defeats the linker.

use super::*;

members! {
    "crypto" {
        fn randomUUID() -> Str = Lower::Todo;
        fn randomBytes(Num) -> Str = Lower::Todo;
        fn createHash(Str) -> Str = Lower::Todo;
        fn timingSafeEqual(Str, Str) -> Bool = Lower::Todo;
    }
}
