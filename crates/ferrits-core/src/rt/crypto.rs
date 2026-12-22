//! `node:crypto`, and the Web Crypto surface beside it.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // A digest name this runtime does not implement is an `Error` naming it,
    // so none of these can claim `NOUNWIND`.
    rt("ts_crypto_hash_hex", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_crypto_hash_str_hex", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_crypto_hash_bytes", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_crypto_hash_str_bytes", "ptr", &["ptr", "ptr"], Flag::NONE),
    // A negative or absurd length is a `RangeError`, as node's is.
    rt("ts_crypto_random_bytes", "ptr", &["double"], Flag::NONE),
    // The Web Crypto cap of 65,536 bytes a call, which throws past it.
    rt("ts_crypto_random_fill", "ptr", &["ptr"], Flag::NONE),
    rt("ts_crypto_random_uuid", "ptr", &[], Flag::NONE),
    // Differing lengths are a `RangeError` rather than `false`, because a
    // length is not the secret and a mismatch there is the caller's bug.
    rt("ts_crypto_timing_safe_equal", "i32", &["ptr", "ptr"], Flag::NONE),

    // The streaming pair. One object over both, so one set of helpers: which
    // BoringSSL context it holds is the object's business. `digest` finalises
    // and frees the context, so a second call throws rather than answering
    // the same bytes again, which is what node does and what a program can
    // see.
    rt("ts_hash_new", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hmac_new", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hmac_new_str", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hash_update", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hash_update_str", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hash_digest", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hash_digest_enc", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_hash_copy", "ptr", &["ptr"], Flag::NONE),
    rt("ts_hash_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_hash_drop", "void", &["ptr"], Flag::NOUNWIND),

    // The two node spells synchronously and `crypto.subtle` spells with a
    // promise and a key object. A digest name this runtime does not have and a
    // count out of range are both errors naming themselves, so neither is
    // `NOUNWIND`.
    rt("ts_crypto_pbkdf2", "ptr", &["ptr", "ptr", "double", "double", "ptr"], Flag::NONE),
    rt("ts_crypto_scrypt", "ptr", &["ptr", "ptr", "double", "double", "double", "double", "double"], Flag::NONE),
    rt("ts_crypto_argon2", "ptr", &["i32", "ptr", "ptr", "ptr", "ptr", "double", "double", "double", "double"], Flag::NONE),
    rt("ts_crypto_rsa_crypt", "ptr", &["ptr", "ptr", "i32", "i32", "ptr", "ptr"], Flag::NONE),
    rt("ts_crypto_random_int", "double", &["double", "double"], Flag::NONE),

    // The streaming cipher, which is the `Hash` shape over an
    // `EVP_CIPHER_CTX`. None of these can claim `NOUNWIND`: a key of the wrong
    // length, a tag that does not check out and a member called out of order
    // are each an error naming itself.
    rt("ts_cipher_new", "ptr", &["ptr", "ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_cipher_update", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_cipher_final", "ptr", &["ptr"], Flag::NONE),
    rt("ts_cipher_set_aad", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_cipher_set_tag", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_cipher_get_tag", "ptr", &["ptr"], Flag::NONE),
    rt("ts_cipher_set_auto_padding", "ptr", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_cipher_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_cipher_drop", "void", &["ptr"], Flag::NOUNWIND),

    // Node 27 `SubtleCrypto.supports(operation, algorithm, length?)`: synchronous
    // feature detection (throws TypeError only on out-of-range 3rd-arg length).
    rt(
        "ts_subtle_supports",
        "i32",
        &[
            "ptr", "ptr", "ptr", "ptr", "double", "double", "double", "ptr", "ptr", "i64", "ptr",
            "ptr", "double",
        ],
        Flag::NONE,
    ),
];
