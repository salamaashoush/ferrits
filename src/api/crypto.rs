//! `node:crypto`, and the WebCrypto surface beside it.
//!
//! BoringSSL is underneath, and `runtime/vendor/NOTICE` carries why it rather
//! than the smaller libraries: measured in C on one harness, mbedTLS and
//! libsodium hash at about 590 MB/s against BoringSSL's 2,573, and mbedTLS
//! does AES-256-GCM at 586 MB/s against 27,115.
//!
//! What that buys against the engines is not the primitive, which is the same
//! silicon for everyone, but the boundary around it. Node hashes two million
//! 64-byte messages in 1,176 ms and bun in 345, where the same BoringSSL call
//! from C takes 105: the difference is an object per digest and a Buffer
//! around the answer. Nothing here allocates a context per call.

use super::*;

members! {
    "crypto" {
        // Node 21's one-shot, and the shape a compiled program should reach
        // for: no `Hash` object, no streaming state, one call.
        fn hash(Str, Bytes) -> Str = Lower::Rt("ts_crypto_hash_hex", &[At(0), At(1)]);
        fn randomUUID() -> Str = Lower::Rt("ts_crypto_random_uuid", &[]);
        fn randomBytes(Num) -> Buffer = Lower::Rt("ts_crypto_random_bytes", &[At(0)]);
        fn timingSafeEqual(Bytes, Bytes) -> Bool =
            Lower::Rt("ts_crypto_timing_safe_equal", &[At(0), At(1)]);
        // Web Crypto's, which fills what it is handed and answers the same
        // array rather than a copy.
        fn getRandomValues(Bytes) -> Bytes = Lower::Rt("ts_crypto_random_fill", &[At(0)]);

        // Declared and not built. Each of these is a `Hash` or `Hmac` object
        // with streaming `update`, which is a builtin type this compiler does
        // not have yet rather than a call.
        fn createHash(Str) -> Str = Lower::Todo;
        fn createHmac(Str, Str) -> Str = Lower::Todo;
        fn createCipheriv(Str, Str, Str) -> Str = Lower::Todo;
        fn createDecipheriv(Str, Str, Str) -> Str = Lower::Todo;
        fn pbkdf2Sync(Str, Str, Num, Num, Str) -> Str = Lower::Todo;
        fn randomInt(Num, Num) -> Num = Lower::Todo;
        fn generateKeyPairSync(Str, Str) -> Str = Lower::Todo;
    }

    // `crypto.subtle`, which is promise-returning by specification. Only
    // `digest` is built; the rest need a `CryptoKey`, which is a builtin type
    // this compiler does not have.
    "crypto.subtle" {
        fn digest(Str, Bytes) -> (Promise<Bytes>) = Lower::Todo;
        fn importKey(Str, Bytes, Str, Bool, [Str]) -> Str = Lower::Todo;
        fn encrypt(Str, Str, Bytes) -> Str = Lower::Todo;
        fn decrypt(Str, Str, Bytes) -> Str = Lower::Todo;
        fn sign(Str, Str, Bytes) -> Str = Lower::Todo;
        fn verify(Str, Str, Bytes, Bytes) -> Str = Lower::Todo;
        fn deriveBits(Str, Str, Num) -> Str = Lower::Todo;
        fn generateKey(Str, Bool, [Str]) -> Str = Lower::Todo;
    }
}
