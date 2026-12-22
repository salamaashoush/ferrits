//! `crypto.subtle`, whose operations run on the threadpool.
//!
//! Every one of these answers a pending promise and settles it in a later
//! turn, which is what node and bun both do: a `.then` on a digest lands after
//! the microtask queue has drained, and a program that interleaves the two can
//! see it. So they all carry `LOOP`, and `subtle.c` is a loop unit.
//!
//! None of them throws. WebCrypto reports every failure as a rejection,
//! including an algorithm it does not know, so a `try` around one of these
//! would never take anything and the unwind edge would be dead code.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_subtle_digest", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // One entry per algorithm family rather than one per member. A switch on
    // which algorithm it is would be a branch the linker cannot resolve, so a
    // single entry makes every algorithm reachable from every call: an
    // AES-GCM program linked ML-KEM and ML-DSA at 929,512 bytes, because one
    // arm of that switch reached `EVP_parse_public_key` and that walks every
    // key method there is. The algorithm is written out at the call in every
    // case, so the choice belongs here.
    //
    // Each cipher takes its mode's parameters in fixed positions: the iv or
    // counter, the additional data, and the one number the mode needs.
    rt("ts_subtle_aes", "ptr",
       &["ptr", "ptr", "ptr", "ptr", "ptr", "double", "i32"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_rsa_cipher", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32"],
       f(Flag::NOUNWIND, Flag::LOOP)),

    rt("ts_subtle_hmac_sign", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_hmac_verify", "ptr", &["ptr", "ptr", "ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_pkey_sign", "ptr", &["ptr", "ptr", "ptr", "ptr", "double"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_pkey_verify", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr", "double"],
       f(Flag::NOUNWIND, Flag::LOOP)),

    // HKDF and PBKDF2 stretch bytes this runtime already holds; ECDH and
    // X25519 agree with another key. Each has a second entry that keeps the
    // answer as a key rather than handing it back, which is `deriveKey`.
    rt("ts_subtle_kdf", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr", "double", "double"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_kdf_key", "ptr",
       &["ptr", "ptr", "ptr", "ptr", "ptr", "double", "double", "ptr", "ptr", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_agree", "ptr", &["ptr", "ptr", "ptr", "double"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_agree_key", "ptr", &["ptr", "ptr", "ptr", "double", "ptr", "ptr", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),

    // Two entries for one member again, because the promise carries a
    // different thing: a secret key is one `CryptoKey` and the rest are the
    // record holding two, whose counting pair travels as the last argument.
    rt("ts_subtle_generate", "ptr", &["ptr", "ptr", "double", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_generate_into", "ptr", &["ptr", "ptr", "double", "i32", "ptr", "i32"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_generate_pair", "ptr",
       &["ptr", "ptr", "ptr", "double", "double", "i32", "ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_generate_pair_into", "ptr",
       &["ptr", "ptr", "ptr", "double", "double", "i32", "ptr", "ptr", "i32"],
       f(Flag::NOUNWIND, Flag::LOOP)),

    // Dynamic dispatch helpers for `crypto.subtle` behind `SubtleCrypto`.
    rt("ts_subtle_alg_of", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_subtle_format_of", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_subtle_reject", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_bytes_to_u32", "double", &["ptr"], Flag::NOUNWIND),

    rt("ts_subtle_import_secret", "ptr", &["ptr", "ptr", "ptr", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_import_pkey", "ptr", &["double", "ptr", "ptr", "ptr", "ptr", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),
    // The one that cannot be split at the call: `exportKey("raw", k)` is a
    // secret key's bytes or a public point, and which of the two is the key's
    // own business. The two DER forms are split from it, so a program that
    // only exports raw links no key marshaller.
    rt("ts_subtle_export", "ptr", &["double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_get_public_key", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_encapsulate_bits", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_encapsulate_key", "ptr", &["ptr", "ptr", "ptr", "ptr", "i32", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_decapsulate_bits", "ptr", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_subtle_decapsulate_key", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr", "i32", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // The key itself, which holds no work and so carries no flag.
    rt("ts_cryptokey_type", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_cryptokey_extractable", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_cryptokey_algorithm", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_cryptokey_hash", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_cryptokey_curve", "ptr", &["ptr"], Flag::NOUNWIND),
    // The array of strings the call named, built in the runtime: every
    // `string[]` walks `ts_elem_str`, which is a table it already has, so
    // there is no shape here for it to be unable to name.
    rt("ts_cryptokey_usages", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_cryptokey_length", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_cryptokey_algorithm_obj", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_cryptokey_public_exponent", "ptr", &["ptr"], Flag::NOUNWIND),
    // Wrap and unwrap, one per cipher family and, for the unwrap, per kind of
    // key that comes out: a program unwrapping an AES key must not link the
    // parser `run_import_pkey` reaches.
    rt("ts_subtle_wrap_aes", "ptr",
       &["double", "ptr", "ptr", "ptr", "ptr", "ptr", "double"], Flag::NONE),
    rt("ts_subtle_wrap_oaep", "ptr", &["double", "ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_subtle_wrap_kw", "ptr", &["double", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_subtle_unwrap_aes", "ptr",
       &["double", "ptr", "ptr", "ptr", "ptr", "ptr", "double", "ptr", "ptr", "ptr",
         "i32", "ptr", "i32"], Flag::NONE),
    rt("ts_subtle_unwrap_oaep", "ptr",
       &["double", "ptr", "ptr", "ptr", "ptr", "ptr", "ptr", "ptr", "i32", "ptr", "i32"],
       Flag::NONE),
    rt("ts_subtle_unwrap_kw", "ptr",
       &["double", "ptr", "ptr", "ptr", "ptr", "ptr", "ptr", "i32", "ptr", "i32"],
       Flag::NONE),
    // A second key over the same material, which is what a structured clone of
    // one is. Here rather than in `clone.c` because a `TsCryptoKey` is
    // `runtime/subtle.c`'s and opaque everywhere else.
    rt("ts_clone_cryptokey", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_cryptokey_dup", "void", &["ptr"], Flag::NOUNWIND),
    // node's own key API over the same `TsCryptoKey`. One generator per family
    // rather than one taking the name, so the algorithm is chosen at the call
    // like every other one here. It saves no size: `runtime/subtle.c` has the
    // measurement and why `EVP_PKEY` is what costs.
    rt("ts_keyobject_gen_rsa", "ptr", &["double", "double", "ptr"], Flag::NONE),
    rt("ts_keyobject_gen_ec", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_keyobject_gen_ed25519", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_gen_x25519", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_gen_mlkem", "ptr", &["i32", "ptr"], Flag::NONE),
    rt("ts_keyobject_secret", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_keyobject_private", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_private_str", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_public", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_public_str", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_asym_type", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_keyobject_size", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_keyobject_equals", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_keyobject_export_pem", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_export_der", "ptr", &["ptr"], Flag::NONE),
    rt("ts_keyobject_from_cryptokey", "ptr", &["ptr"], Flag::NONE),
    rt("ts_crypto_sign_key", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_crypto_verify_key", "i32", &["ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_crypto_diffie_hellman", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_ecdh_gen_priv", "ptr", &["ptr"], Flag::NONE),
    rt("ts_ecdh_pub_from_priv", "ptr", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_ecdh_compute", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_ecdh_convert", "ptr", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_x509_info", "ptr", &["ptr"], Flag::NONE),
    rt("ts_x509_verify", "i32", &["ptr", "ptr"], Flag::NONE),
    rt("ts_x509_check_private_key", "i32", &["ptr", "ptr"], Flag::NONE),
    rt("ts_crypto_parse_pkcs12", "ptr", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_crypto_encapsulate", "ptr", &["ptr"], Flag::NONE),
    rt("ts_crypto_decapsulate", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_cryptokey_drop", "void", &["ptr"], Flag::NOUNWIND),
];
