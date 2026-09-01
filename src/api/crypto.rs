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

        // The streaming cipher, which is what node's own name is: a transform
        // fed a piece at a time, where `crypto.subtle.encrypt` takes the whole
        // message. The key and the iv are bytes; node also takes a string and
        // reads it as latin1, which is a spelling this runtime does not hold.
        fn createCipheriv(Str, Bytes, Bytes) -> Cipher =
            Lower::Rt("ts_cipher_new", &[At(0), At(1), At(2), Const(B(true))]);
        fn createDecipheriv(Str, Bytes, Bytes) -> Decipher =
            Lower::Rt("ts_cipher_new", &[At(0), At(1), At(2), Const(B(false))]);

        // The password stretch, which is `subtle.deriveBits` without the
        // promise or the key object. The password is a string here and bytes
        // there, which is node's own split between the two APIs.
        fn pbkdf2Sync(Str, Bytes, Num, Num, Str) -> Buffer =
            Lower::Rt("ts_crypto_pbkdf2", &[At(0), At(1), At(2), At(3), At(4)]);
        // A uniform integer in `[min, max)`. `randomInt(max)` is the one-
        // argument form node also has, and it is this with a zero written in.
        opt1 randomInt(Num, Num) -> Num =
            Lower::Custom(crate::build::lower::crypto::random_int);

        // Declared and not built. `generateKeyPairSync` answers a pair of
        // `KeyObject`s, which is node's own key type and is not `CryptoKey`:
        // it carries a PEM or DER encoding and the encoding options that
        // produced it, and nothing here has one.
        fn generateKeyPairSync(Str, Opts) -> _ = Lower::Todo;
    }

    // The cipher's two halves. They share every helper, being one object;
    // what differs is that a tag is produced by one and given to the other,
    // and declaring them apart is what makes reading the wrong one an error
    // naming it rather than a state the runtime refuses at run time.
    "Cipher.prototype" {
        fn update(Bytes) -> Buffer = Lower::Rt("ts_cipher_update", &[Recv, At(0)]);
        fn final() -> Buffer = Lower::Rt("ts_cipher_final", &[Recv]);
        // The additional data a GCM message authenticates without encrypting,
        // which has to go in before any plaintext does.
        fn setAAD(Bytes) -> Void = Lower::Rt("ts_cipher_set_aad", &[Recv, At(0)]);
        // Only after `final`: the tag authenticates the whole message, and
        // there is no whole message before then.
        fn getAuthTag() -> Buffer = Lower::Rt("ts_cipher_get_tag", &[Recv]);
    }

    "Decipher.prototype" {
        fn update(Bytes) -> Buffer = Lower::Rt("ts_cipher_update", &[Recv, At(0)]);
        fn final() -> Buffer = Lower::Rt("ts_cipher_final", &[Recv]);
        fn setAAD(Bytes) -> Void = Lower::Rt("ts_cipher_set_aad", &[Recv, At(0)]);
        // Before `final`, which is what verifies it.
        fn setAuthTag(Bytes) -> Void = Lower::Rt("ts_cipher_set_tag", &[Recv, At(0)]);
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

    // `crypto.subtle`, which is promise-returning by specification and runs on
    // the threadpool for the reason node does: a `.then` on a digest lands
    // after the microtask queue has drained, and settling here and now would
    // print in the wrong order.
    //
    // Every member's algorithm is `Opts`: WebCrypto spells one as a string or
    // as an object whose shape depends on which algorithm it is, and neither
    // is a type this table can write. The rule beside each reads the name and
    // says what the call answers; the lowering reads the same object from the
    // source and passes the parameters that name uses.
    "crypto.subtle" {
        opt2 digest(Opts, Bytes) -> _ from bytes_ty =
            Lower::Custom(crate::build::lower::subtle::digest);
        fn encrypt(Opts, CryptoKey, Bytes) -> _ from cipher_ty =
            Lower::Custom(crate::build::lower::subtle::cipher);
        fn decrypt(Opts, CryptoKey, Bytes) -> _ from cipher_ty =
            Lower::Custom(crate::build::lower::subtle::cipher);
        fn sign(Opts, CryptoKey, Bytes) -> _ from sign_ty =
            Lower::Custom(crate::build::lower::subtle::sign);
        fn verify(Opts, CryptoKey, Bytes, Bytes) -> _ from verify_ty =
            Lower::Custom(crate::build::lower::subtle::sign);
        // `deriveBits(alg, key, null)` takes the whole agreement, which is
        // what the specification added for ECDH and X25519, so the length is
        // optional here as it is there.
        opt2 deriveBits(Opts, CryptoKey, Num) -> _ from derive_ty =
            Lower::Custom(crate::build::lower::subtle::derive);
        fn deriveKey(Opts, CryptoKey, Opts, Bool, [Str]) -> _ from key_ty =
            Lower::Custom(crate::build::lower::subtle::derive);
        fn generateKey(Opts, Bool, [Str]) -> _ from generate_ty =
            Lower::Custom(crate::build::lower::subtle::generate);
        fn importKey(KeyFormat, Bytes, Opts, Bool, [Str]) -> _ from key_ty =
            Lower::Custom(crate::build::lower::subtle::import_key);
        fn exportKey(KeyFormat, CryptoKey) -> _ from bytes_ty =
            Lower::Custom(crate::build::lower::subtle::export_key);

        // Declared and not built. Both are `encrypt` and `decrypt` over a key
        // that has been exported first, and AES-KW is the wrapping algorithm
        // neither of those two reaches.
        fn wrapKey(Str, CryptoKey, CryptoKey, Opts) -> _ = Lower::Todo;
        fn unwrapKey(Str, Bytes, CryptoKey, Opts, Opts, Bool, [Str]) -> _ = Lower::Todo;
    }

    // What a key answers about itself. `algorithm` and `usages` are objects in
    // the specification, so the parts of them this can spell are named one at
    // a time rather than a shape being invented for them.
    "CryptoKey.prototype" {
        prop type() -> Str = Lower::Rt("ts_cryptokey_type", &[Recv]);
        prop extractable() -> Bool = Lower::Rt("ts_cryptokey_extractable", &[Recv]);
        // `key.algorithm.name` as a member of its own, because `algorithm` is
        // an object whose fields differ per algorithm and a record cannot say
        // that. The three that are the same question everywhere are here.
        prop algorithmName() -> Str = Lower::Rt("ts_cryptokey_algorithm", &[Recv]);
        prop hashName() -> Str = Lower::Rt("ts_cryptokey_hash", &[Recv]);
        prop namedCurve() -> Str = Lower::Rt("ts_cryptokey_curve", &[Recv]);
        prop length() -> Num = Lower::Rt("ts_cryptokey_length", &[Recv]);

        // The list the call named, which the specification enumerates and
        // this does not act on: what an operation may be handed is checked
        // against the key's algorithm, which is the stronger statement.
        prop usages() -> [Str] = Lower::Rt("ts_cryptokey_usages", &[Recv]);

        // Declared and not built: an object whose fields are a different set
        // per algorithm, which no one record can be. The three questions that
        // are the same everywhere are the properties above.
        prop algorithm() -> _ = Lower::Todo;
    }
}

/// The algorithms this implements, which is WebCrypto's own list.
const ALGORITHMS: &[&str] = &[
    "AES-CBC", "AES-CTR", "AES-GCM", "ECDH", "ECDSA", "Ed25519", "HKDF", "HMAC",
    "PBKDF2", "RSA-OAEP", "RSA-PSS", "RSASSA-PKCS1-v1_5", "X25519",
];

/// The algorithm written at `at`, which every one of these members is a
/// different operation for.
fn named(r: &dyn Ret, at: usize, member: &str) -> Result<String, String> {
    if r.args().len() <= at {
        return Err(format!("`{member}` needs an algorithm"));
    }
    let Some(name) = r.written_name(at) else {
        return Err(format!(
            "`{member}`'s algorithm has to be written out at the call, as a \
             name or as an object carrying one: what an algorithm needs \
             beside its name is a different set per algorithm"
        ));
    };
    if !ALGORITHMS.contains(&name.as_str()) && !DIGESTS.contains(&name.as_str()) {
        return Err(format!(
            "`{name}` is not one of the algorithms built here. One of {}",
            ALGORITHMS.join(", ")
        ));
    }
    Ok(name)
}

/// The four digests WebCrypto names, which are not the same spellings
/// `createHash` takes: SHA-3 and MD5 are not in the specification at all, and
/// the hyphen is.
const DIGESTS: &[&str] = &["SHA-1", "SHA-256", "SHA-384", "SHA-512"];

fn buffer() -> Ty {
    Ty::Promise(Box::new(Ty::ArrayBuffer))
}

fn bytes_ty(_r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(buffer())
}

fn cipher_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let name = named(r, 0, "encrypt")?;
    if !matches!(name.as_str(), "AES-GCM" | "AES-CBC" | "AES-CTR" | "RSA-OAEP") {
        return Err(format!("`{name}` does not encrypt"));
    }
    Ok(buffer())
}

fn sign_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    signs(r)?;
    Ok(buffer())
}

fn verify_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    signs(r)?;
    Ok(Ty::Promise(Box::new(Ty::Bool)))
}

fn signs(r: &mut dyn Ret) -> Result<(), String> {
    let name = named(r, 0, "sign")?;
    if !matches!(
        name.as_str(),
        "HMAC" | "ECDSA" | "Ed25519" | "RSA-PSS" | "RSASSA-PKCS1-v1_5"
    ) {
        return Err(format!("`{name}` does not sign"));
    }
    Ok(())
}

fn derive_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    derives(r)?;
    Ok(buffer())
}

fn derives(r: &mut dyn Ret) -> Result<(), String> {
    let name = named(r, 0, "deriveBits")?;
    if !matches!(name.as_str(), "HKDF" | "PBKDF2" | "ECDH" | "X25519") {
        return Err(format!("`{name}` does not derive bits"));
    }
    Ok(())
}

/// `deriveKey` and `importKey`, both of which answer one key.
fn key_ty(_r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(Ty::CryptoKey)))
}

/// `generateKey` answers one key for the symmetric algorithms and the pair for
/// the rest, which is the one place the result is a function of the name.
fn generate_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let name = named(r, 0, "generateKey")?;
    if matches!(name.as_str(), "AES-GCM" | "AES-CBC" | "AES-CTR" | "HMAC") {
        return Ok(Ty::Promise(Box::new(Ty::CryptoKey)));
    }
    if matches!(name.as_str(), "HKDF" | "PBKDF2") {
        return Err(format!(
            "`{name}` has no key to generate: it derives from one that was \
             imported as raw bytes"
        ));
    }
    let pair = record::ty(r, "CryptoKeyPair")?;
    Ok(Ty::Promise(Box::new(pair)))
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
