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

use std::sync::Arc;
use super::*;

members! {
    "crypto" {
        // Node 21's one-shot, and the shape a compiled program should reach
        // for: no `Hash` object, no streaming state, one call.
        // The data is a string or bytes, and the third argument decides what
        // comes back: hex where it is left off, a `Buffer` for `"buffer"`, and
        // any other encoding a `Buffer` can be read in.
        opt2 hash(Str, _, Str) -> _ from hash_ty = Lower::Custom(crate::build::lower::crypto::hash);
        fn randomUUID() -> Str = Lower::Rt("ts_crypto_random_uuid", &[]);
        fn randomBytes(Num) -> Buffer = Lower::Rt("ts_crypto_random_bytes", &[At(0)]);
        fn timingSafeEqual(Bytes, Bytes) -> Bool =
            Lower::Rt("ts_crypto_timing_safe_equal", &[At(0), At(1)]);
        // Web Crypto's, which fills what it is handed and answers the same
        // view rather than a copy.
        fn getRandomValues(_) -> _ from random_values_ty =
            Lower::Args(crate::build::lower::crypto::get_random_values);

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

        // node's own key API, which is `crypto.subtle`'s under other names: a
        // key is an `EVP_PKEY` or a run of bytes whichever produced it, so
        // `KeyObject` is a second type over the same `TsCryptoKey` rather than
        // a second key.
        //
        // The type is written out at the call and the lowering picks the
        // generator from it, which is where every algorithm here is chosen.
        opt1 generateKeyPairSync(Str, Opts) -> _ from key_pair_ty =
            Lower::Custom(crate::build::lower::crypto::generate_key_pair);
        fn createSecretKey(Bytes) -> KeyObject =
            Lower::Rt("ts_keyobject_secret", &[At(0)]);
        // A key read from PEM, given as a string or its bytes.
        fn createPrivateKey(_) -> _ from pem_key_ty =
            Lower::Custom(crate::build::lower::crypto::create_private_key);
        fn createPublicKey(_) -> _ from pem_key_ty =
            Lower::Custom(crate::build::lower::crypto::create_public_key);

        // Internal thin BoringSSL primitives consumed by `lib/node/crypto.ts`.
        fn _scrypt(Bytes, Bytes, Num, Num, Num, Num, Num) -> Buffer =
            Lower::Rt("ts_crypto_scrypt", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn _argon2(Num, Bytes, Bytes, Bytes, Bytes, Num, Num, Num, Num) -> Buffer =
            Lower::Rt("ts_crypto_argon2", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8)]);
        fn _parsePKCS12(Bytes, Str, Bool) -> Str =
            Lower::Rt("ts_crypto_parse_pkcs12", &[At(0), At(1), At(2)]);
        fn _encapsulate(KeyObject) -> Buffer =
            Lower::Rt("ts_crypto_encapsulate", &[At(0)]);
        fn _decapsulate(KeyObject, Bytes) -> Buffer =
            Lower::Rt("ts_crypto_decapsulate", &[At(0), At(1)]);
        fn _rsaCrypt(KeyObject, Bytes, Num, Num, Str, Bytes) -> Buffer =
            Lower::Rt("ts_crypto_rsa_crypt", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn _signKey(Str, Bytes, KeyObject) -> Buffer =
            Lower::Rt("ts_crypto_sign_key", &[At(0), At(1), At(2)]);
        fn _verifyKey(Str, Bytes, KeyObject, Bytes) -> Bool =
            Lower::Rt("ts_crypto_verify_key", &[At(0), At(1), At(2), At(3)]);
        fn _diffieHellman(KeyObject, KeyObject) -> Buffer =
            Lower::Rt("ts_crypto_diffie_hellman", &[At(0), At(1)]);
        fn _ecdhGenPriv(Str) -> Buffer =
            Lower::Rt("ts_ecdh_gen_priv", &[At(0)]);
        fn _ecdhPubFromPriv(Str, Bytes, Num) -> Buffer =
            Lower::Rt("ts_ecdh_pub_from_priv", &[At(0), At(1), At(2)]);
        fn _ecdhCompute(Str, Bytes, Bytes) -> Buffer =
            Lower::Rt("ts_ecdh_compute", &[At(0), At(1), At(2)]);
        fn _ecdhConvert(Bytes, Str, Num) -> Buffer =
            Lower::Rt("ts_ecdh_convert", &[At(0), At(1), At(2)]);
        fn _x509Info(Bytes) -> Str =
            Lower::Rt("ts_x509_info", &[At(0)]);
        fn _x509Verify(Bytes, KeyObject) -> Bool =
            Lower::Rt("ts_x509_verify", &[At(0), At(1)]);
        fn _x509CheckPrivateKey(Bytes, KeyObject) -> Bool =
            Lower::Rt("ts_x509_check_private_key", &[At(0), At(1)]);
        fn _genKeyPairRsa(Num, Num) -> _ from key_pair_ty =
            Lower::Rt("ts_keyobject_gen_rsa", &[At(0), At(1), Ops]);
        fn _genKeyPairEc(Str) -> _ from key_pair_ty =
            Lower::Rt("ts_keyobject_gen_ec", &[At(0), Ops]);
        fn _genKeyPairEd25519() -> _ from key_pair_ty =
            Lower::Rt("ts_keyobject_gen_ed25519", &[Ops]);
        fn _genKeyPairX25519() -> _ from key_pair_ty =
            Lower::Rt("ts_keyobject_gen_x25519", &[Ops]);
        fn _genKeyPairMlKem(Num) -> _ from key_pair_ty =
            Lower::Rt("ts_keyobject_gen_mlkem", &[At(0), Ops]);

        // Declared and refused so callers get a named error.
        opt1 setEngine(Str, Num) -> Void =
            Lower::Refused("BoringSSL has no OpenSSL ENGINE loader");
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
        opt0 setAutoPadding(Bool) -> Self =
            Lower::Rt("ts_cipher_set_auto_padding", &[Recv, AtOr(0, B(true))]);
    }

    "Decipher.prototype" {
        fn update(Bytes) -> Buffer = Lower::Rt("ts_cipher_update", &[Recv, At(0)]);
        fn final() -> Buffer = Lower::Rt("ts_cipher_final", &[Recv]);
        fn setAAD(Bytes) -> Void = Lower::Rt("ts_cipher_set_aad", &[Recv, At(0)]);
        // Before `final`, which is what verifies it.
        fn setAuthTag(Bytes) -> Void = Lower::Rt("ts_cipher_set_tag", &[Recv, At(0)]);
        opt0 setAutoPadding(Bool) -> Self =
            Lower::Rt("ts_cipher_set_auto_padding", &[Recv, AtOr(0, B(true))]);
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
        opt2 digest(Opts, _) -> _ from bytes_ty =
            Lower::Args(crate::build::lower::subtle::digest);
        fn encrypt(Opts, CryptoKey, _) -> _ from cipher_ty =
            Lower::Args(crate::build::lower::subtle::cipher);
        fn decrypt(Opts, CryptoKey, _) -> _ from cipher_ty =
            Lower::Args(crate::build::lower::subtle::cipher);
        fn sign(Opts, CryptoKey, _) -> _ from sign_ty =
            Lower::Args(crate::build::lower::subtle::sign);
        fn verify(Opts, CryptoKey, _, _) -> _ from verify_ty =
            Lower::Args(crate::build::lower::subtle::sign);
        // `deriveBits(alg, key, null)` takes the whole agreement, which is
        // what the specification added for ECDH and X25519, so the length is
        // optional here as it is there.
        opt2 deriveBits(Opts, CryptoKey, _) -> _ from derive_ty =
            Lower::Args(crate::build::lower::subtle::derive);
        fn deriveKey(Opts, CryptoKey, Opts, Bool, _) -> _ from key_ty =
            Lower::Args(crate::build::lower::subtle::derive);
        fn generateKey(Opts, Bool, _) -> _ from generate_ty =
            Lower::Args(crate::build::lower::subtle::generate);
        fn importKey(Str, _, Opts, Bool, _) -> _ from key_ty =
            Lower::Args(crate::build::lower::subtle::import_key);
        fn exportKey(Str, CryptoKey) -> _ from bytes_ty =
            Lower::Args(crate::build::lower::subtle::export_key);

        // An export and an encrypt, and a decrypt and an import, which is what
        // the specification says each is. One runtime call rather than two, so
        // the second half does not queue behind whatever the first settled in
        // front of. AES-KW is here too, being the wrapping algorithm neither
        // `encrypt` nor `decrypt` reaches.
        fn wrapKey(Str, CryptoKey, CryptoKey, Opts) -> _ from bytes_ty =
            Lower::Args(crate::build::lower::subtle::wrap_key);
        fn unwrapKey(Str, _, CryptoKey, Opts, Opts, Bool, _) -> _ from key_ty =
            Lower::Args(crate::build::lower::subtle::unwrap_key);

        // Node 27 WebCrypto Modern Algorithms (KEM encapsulation & public key
        // derivation).
        fn encapsulateBits(Opts, CryptoKey) -> _ from encapsulate_bits_ty =
            Lower::Args(crate::build::lower::subtle::encapsulate_bits);
        fn encapsulateKey(Opts, CryptoKey, Opts, Bool, _) -> _ from encapsulate_key_ty =
            Lower::Args(crate::build::lower::subtle::encapsulate_key);
        fn decapsulateBits(Opts, CryptoKey, _) -> _ from decapsulate_bits_ty =
            Lower::Args(crate::build::lower::subtle::decapsulate_bits);
        fn decapsulateKey(Opts, CryptoKey, _, Opts, Bool, _) -> _ from decapsulate_key_ty =
            Lower::Args(crate::build::lower::subtle::decapsulate_key);
        fn getPublicKey(CryptoKey, _) -> (Promise<CryptoKey>) =
            Lower::Args(crate::build::lower::subtle::get_public_key);
    }

    // Node 27 WebCrypto Modern Algorithms static feature-detection surface.
    "SubtleCrypto" {
        opt2 supports(Str, Opts, _) -> Bool =
            Lower::Args(crate::build::lower::crypto::subtle_supports);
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

        // The WebCrypto `KeyAlgorithm` object for this key, built as a normal-
        // prototype `Record<string, unknown>` carrying the fields for the key's
        // algorithm family (`name`, plus `length`/`hash`/`namedCurve`/
        // `modulusLength`/`publicExponent` as appropriate).
        prop algorithm() -> (Record<Unknown>) =
            Lower::CustomProp(crate::build::lower::subtle::key_algorithm);
    }

    // node's key, which `crypto` hands out where `crypto.subtle` hands out a
    // `CryptoKey`. The same object underneath; what differs is the surface and
    // the names the two APIs give an algorithm.
    "KeyObject" {
        fn from(CryptoKey) -> KeyObject =
            Lower::Rt("ts_keyobject_from_cryptokey", &[At(0)]);
    }

    "KeyObject.prototype" {
        // Shared with `CryptoKey`, the question and the answer being the same
        // one: which of the three kinds of key this is.
        prop type() -> Str = Lower::Rt("ts_cryptokey_type", &[Recv]);
        // node's name for the family, which is not WebCrypto's: `rsa` where
        // `CryptoKey.algorithmName` answers `RSA-OAEP`. The empty string for a
        // secret key, which node reports as `undefined`.
        prop asymmetricKeyType() -> Str = Lower::Rt("ts_keyobject_asym_type", &[Recv]);
        // The bytes a secret key holds, and zero for a key that has none.
        prop symmetricKeySize() -> Num = Lower::Rt("ts_keyobject_size", &[Recv]);
        fn equals(KeyObject) -> Bool = Lower::Rt("ts_keyobject_equals", &[Recv, At(0)]);
        opt0 toCryptoKey(_, Bool, [Str]) -> CryptoKey =
            Lower::Rt("ts_keyobject_from_cryptokey", &[Recv]);
        // `format: "pem"` answers a string and `format: "der"` a `Buffer`, so
        // what this answers is a question about what the call wrote rather
        // than about a type. `written_opt` is what reads it, and a format that
        // is not written out has nothing to read: the lowering says so by
        // name.
        fn export(Opts) -> _ from export_ty =
            Lower::Custom(crate::build::lower::crypto::key_export);
    }
}

/// `crypto.getRandomValues(array)`: accepts any `ArrayBufferView` (typed array,
/// `DataView`, `ArrayBufferView` interface, or union of views), never a bare
/// `ArrayBuffer` / `SharedArrayBuffer`, and answers the same view type it was
/// handed.
fn random_values_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let [given] = r.args() else {
        return Err("`getRandomValues` takes one typed array or `ArrayBufferView`".into());
    };
    if !given.is_opt() {
        let held = given.inner().clone();
        let members = r.tagged_members(&held).unwrap_or_else(|| vec![held]);
        if !members.is_empty()
            && members
                .iter()
                .all(|m| !matches!(m, Ty::ArrayBuffer | Ty::SharedArrayBuffer) && r.buffer_source(m))
        {
            return Ok(given.clone());
        }
    }
    Err(format!(
        "`getRandomValues` takes a typed array or `ArrayBufferView`, and this is a `{}`",
        r.show(given)
    ))
}

/// The pair `generateKeyPairSync` answers, interned into this program's shape
/// table like every other record.
fn key_pair_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "KeyObjectPair")
}

/// `createPrivateKey(pem)` and `createPublicKey(pem)`: the PEM as a string or
/// as its bytes. node's `{ key, format, type, passphrase }` form is not built.
fn pem_key_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args() {
        [one] if matches!(one.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_)) => Ok(Ty::KeyObject),
        [_] => Err("a key is read here from PEM, a string or a `Buffer`; node's \
                    `{ key, format, type, passphrase }` form is not built"
            .into()),
        _ => Err("this takes the PEM a key is read from".into()),
    }
}

/// What `KeyObject.export` answers, which the `format` option decides.
///
/// Read rather than typed, for the reason `written_name` is: an option that
/// arrives as a value has nothing behind it to read, and there is no one type
/// covering both answers that a program would not immediately have to narrow.
fn export_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.written_opt(0, "format").as_deref() {
        Some("pem") => Ok(Ty::Str),
        Some("der") => Ok(Ty::TypedArray(crate::ty::Prim::U8B)),
        Some(other) => Err(format!(
            "`KeyObject.export` takes `format: \"pem\"` or `format: \"der\"`, not `{other}`"
        )),
        None => Err("`KeyObject.export` needs its `format` written out, as \
                     `export({ format: \"pem\" })`: a string and a `Buffer` are \
                     two types, and which one this answers is what the format says"
            .into()),
    }
}

/// The algorithms this implements, which is WebCrypto's own list.
const ALGORITHMS: &[&str] = &[
    "AES-CBC", "AES-CTR", "AES-GCM", "AES-KW", "ECDH", "ECDSA", "Ed25519", "HKDF",
    "HMAC", "ML-KEM-768", "ML-KEM-1024", "PBKDF2", "RSA-OAEP", "RSA-PSS",
    "RSASSA-PKCS1-v1_5", "X25519",
];

/// The algorithm written at `at`, when statically known at the call site.
/// Returns `Ok(None)` for dynamic / `SubtleCrypto`-interface calls where the
/// algorithm name is resolved at run time.
fn named_opt(r: &dyn Ret, at: usize, member: &str) -> Result<Option<String>, String> {
    if r.args().len() <= at {
        return Err(format!("`{member}` needs an algorithm"));
    }
    let Some(name) = r.written_name(at) else {
        return Ok(None);
    };
    if !ALGORITHMS.contains(&name.as_str()) && !DIGESTS.contains(&name.as_str()) {
        return Err(format!(
            "`{name}` is not one of the algorithms built here. One of {}",
            ALGORITHMS.join(", ")
        ));
    }
    Ok(Some(name))
}

/// The four digests WebCrypto names, which are not the same spellings
/// `createHash` takes: SHA-3 and MD5 are not in the specification at all, and
/// the hyphen is.
const DIGESTS: &[&str] = &["SHA-1", "SHA-256", "SHA-384", "SHA-512"];

fn buffer() -> Ty {
    Ty::Promise(Arc::new(Ty::ArrayBuffer))
}

fn bytes_ty(_r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(buffer())
}

fn cipher_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    if let Some(name) = named_opt(r, 0, "encrypt")?
        && !matches!(name.as_str(), "AES-GCM" | "AES-CBC" | "AES-CTR" | "RSA-OAEP")
    {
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
    Ok(Ty::Promise(Arc::new(Ty::Bool)))
}

fn signs(r: &mut dyn Ret) -> Result<(), String> {
    if let Some(name) = named_opt(r, 0, "sign")?
        && !matches!(
            name.as_str(),
            "HMAC" | "ECDSA" | "Ed25519" | "RSA-PSS" | "RSASSA-PKCS1-v1_5"
        )
    {
        return Err(format!("`{name}` does not sign"));
    }
    Ok(())
}

fn derive_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    derives(r)?;
    Ok(buffer())
}

fn derives(r: &mut dyn Ret) -> Result<(), String> {
    if let Some(name) = named_opt(r, 0, "deriveBits")?
        && !matches!(name.as_str(), "HKDF" | "PBKDF2" | "ECDH" | "X25519")
    {
        return Err(format!("`{name}` does not derive bits"));
    }
    Ok(())
}

fn kem_alg(r: &dyn Ret, member: &str) -> Result<(), String> {
    if let Some(name) = named_opt(r, 0, member)?
        && !matches!(name.as_str(), "ML-KEM-768" | "ML-KEM-1024")
    {
        return Err(format!("`{name}` does not support `{member}`"));
    }
    Ok(())
}

/// `subtle.encapsulateBits(alg, key)` -> `Promise<{ sharedKey: ArrayBuffer, ciphertext: ArrayBuffer }>`.
fn encapsulate_bits_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    kem_alg(r, "encapsulateBits")?;
    let shape = r.intern_shape(vec![
        crate::infer::Field {
            optional: false,
            name: "sharedKey".into(),
            ty: Ty::ArrayBuffer,
            repr: crate::ty::Repr::F64,
        },
        crate::infer::Field {
            optional: false,
            name: "ciphertext".into(),
            ty: Ty::ArrayBuffer,
            repr: crate::ty::Repr::F64,
        },
    ]);
    Ok(Ty::Promise(Arc::new(Ty::Shape(shape))))
}

/// `subtle.encapsulateKey(alg, key, derivedKeyAlg, extractable, usages)` ->
/// `Promise<{ ciphertext: ArrayBuffer, sharedKey: CryptoKey }>`.
fn encapsulate_key_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    kem_alg(r, "encapsulateKey")?;
    let shape = r.intern_shape(vec![
        crate::infer::Field {
            optional: false,
            name: "ciphertext".into(),
            ty: Ty::ArrayBuffer,
            repr: crate::ty::Repr::F64,
        },
        crate::infer::Field {
            optional: false,
            name: "sharedKey".into(),
            ty: Ty::CryptoKey,
            repr: crate::ty::Repr::F64,
        },
    ]);
    Ok(Ty::Promise(Arc::new(Ty::Shape(shape))))
}

fn decapsulate_bits_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    kem_alg(r, "decapsulateBits")?;
    Ok(buffer())
}

fn decapsulate_key_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    kem_alg(r, "decapsulateKey")?;
    Ok(Ty::Promise(Arc::new(Ty::CryptoKey)))
}

/// `deriveKey` and `importKey`, both of which answer one key.
fn key_ty(_r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(Ty::CryptoKey)))
}

/// Whether a key of this algorithm is a run of bytes rather than an `EVP_PKEY`.
///
/// It decides three separate things: what `generateKey` answers, which import
/// the lowering emits, and which half of an unwrap runs. Those were three
/// lists, and a name in two of them was answered as a key pair by the checker
/// and as one key by the runtime: the program then released a record's two
/// pointers out of a single key, which segfaulted where it was dropped.
pub fn is_secret(name: &str) -> bool {
    matches!(name, "AES-CBC" | "AES-CTR" | "AES-GCM" | "AES-KW" | "HKDF" | "HMAC" | "PBKDF2")
}

fn generate_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(name) = named_opt(r, 0, "generateKey")? else {
        let pair = record::ty(r, "CryptoKeyPair")?;
        let both = r.intern_sum(vec![Ty::CryptoKey, pair]);
        return Ok(Ty::Promise(Arc::new(both)));
    };
    if matches!(name.as_str(), "HKDF" | "PBKDF2") {
        return Err(format!(
            "`{name}` has no key to generate: it derives from one that was \
             imported as raw bytes"
        ));
    }
    if is_secret(&name) {
        return Ok(Ty::Promise(Arc::new(Ty::CryptoKey)));
    }
    let pair = record::ty(r, "CryptoKeyPair")?;
    Ok(Ty::Promise(Arc::new(pair)))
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

/// `hash(alg, data, outputEncoding)`.
fn hash_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args();
    if let Some(data) = args.get(1)
        && !matches!(data.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_))
    {
        return Err(format!("`hash` digests a string or a typed array, and this is a `{data}`"));
    }
    if r.written_name(2).as_deref() == Some("buffer") {
        return Ok(Ty::TypedArray(crate::ty::Prim::U8B));
    }
    match args.get(2).map(Ty::inner) {
        None => Ok(Ty::Str),
        Some(Ty::StrLit(e)) if e == "buffer" => Ok(Ty::TypedArray(crate::ty::Prim::U8B)),
        Some(Ty::StrSet(es)) if es.iter().any(|e| e == "buffer") => {
            Err("`hash` answers a `Buffer` for `\"buffer\"` and a string otherwise, so which one has to be written at the call".into())
        }
        Some(_) => Ok(Ty::Str),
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
