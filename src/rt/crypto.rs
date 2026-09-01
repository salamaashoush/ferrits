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
];
