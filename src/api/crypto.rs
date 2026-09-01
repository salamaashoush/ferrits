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

        // The streaming half. `createHash(a).update(b).digest()` written as
        // one expression never reaches the object at all: `lower::crypto`
        // reduces it to the one-shot above, which is most of the 3.4x between
        // this and C.
        fn createHash(Str) -> Hash = Lower::Rt("ts_hash_new", &[At(0)]);
        // The key is a string or bytes, which one declared parameter cannot
        // say, so the rule reads it and the lowering picks the helper.
        fn createHmac(Str, _) -> _ from hmac_ty =
            Lower::Custom(crate::build::lower::crypto::create_hmac);

        // Declared and not built. Each of these is an object with streaming
        // `update`, which is the shape `Hash` now has, over a cipher or a
        // key rather than a digest.
        fn createCipheriv(Str, Str, Str) -> Str = Lower::Todo;
        fn createDecipheriv(Str, Str, Str) -> Str = Lower::Todo;
        fn pbkdf2Sync(Str, Str, Num, Num, Str) -> Str = Lower::Todo;
        fn randomInt(Num, Num) -> Num = Lower::Todo;
        fn generateKeyPairSync(Str, Str) -> Str = Lower::Todo;
    }

    // The two streaming surfaces. They share every helper, because they are
    // one runtime object; what differs is that node gives `copy` to a digest
    // and not to a keyed one, and declaring them apart is what makes writing
    // the second an error naming it.
    "Hash.prototype" {
        fn update(_) -> _ from hash_update_ty =
            Lower::Custom(crate::build::lower::crypto::update);
        opt0 digest(DigestEnc) -> _ from digest_ty =
            Lower::Custom(crate::build::lower::crypto::digest);
        fn copy() -> Hash = Lower::Rt("ts_hash_copy", &[Recv]);
    }

    "Hmac.prototype" {
        fn update(_) -> _ from hmac_update_ty =
            Lower::Custom(crate::build::lower::crypto::update);
        opt0 digest(DigestEnc) -> _ from digest_ty =
            Lower::Custom(crate::build::lower::crypto::digest);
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

/// What `update` takes: the bytes, or a string this hashes as UTF-8.
///
/// One declared parameter cannot say both, and the two lower to different
/// helpers, so the rule is what checks it. Node also takes an input encoding
/// beside a string; that is a second spelling of the same bytes and is not
/// read here, so writing one is an error naming it rather than an argument
/// accepted and ignored.
fn update_arg(r: &dyn Ret, recv: Ty) -> Result<Ty, String> {
    match r.args().len() {
        1 => {}
        0 => return Err("`update` needs something to hash".into()),
        _ => {
            return Err(
                "`update` here takes the data alone: a string is hashed as UTF-8, and \
                 any other encoding is the caller's own conversion"
                    .into(),
            )
        }
    }
    let arg = &r.args()[0];
    match arg.inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_) => Ok(recv),
        other => Err(format!(
            "`update` hashes a string or a typed array, and this is a `{other}`"
        )),
    }
}

fn hash_update_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    update_arg(r, Ty::Hash)
}

fn hmac_update_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    update_arg(r, Ty::Hmac)
}

/// `digest()` answers a `Buffer` and `digest(enc)` its spelling, which is a
/// result the receiver cannot describe.
fn digest_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        None => Ok(Ty::TypedArray(crate::ty::Prim::U8B)),
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => Ok(Ty::Str),
        Some(other) => Err(format!(
            "`digest` takes an encoding written out, and this is a `{other}`"
        )),
    }
}

/// `createHmac(alg, key)`, whose key is a string or the bytes of one.
fn hmac_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args();
    if args.len() != 2 {
        return Err("`createHmac` takes a digest name and a key".into());
    }
    if !matches!(args[0].inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
        return Err(format!(
            "`createHmac`'s digest name is a string, and this is a `{}`",
            args[0]
        ));
    }
    match args[1].inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_) => Ok(Ty::Hmac),
        other => Err(format!(
            "`createHmac`'s key is a string or a typed array, and this is a `{other}`"
        )),
    }
}
