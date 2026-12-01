//! `crypto.subtle`, whose algorithm is read at the call.
//!
//! WebCrypto spells an algorithm as a string or as an object whose fields
//! depend on which algorithm it is: `{ name: "AES-GCM", iv }`,
//! `{ name: "PBKDF2", salt, iterations, hash }`, `{ name: "ECDSA", hash }`.
//! There is no type for that, and there does not need to be one: every program
//! writes the name down, so the name is read here and what crosses to the
//! runtime is the parameters that name uses, in fixed positions.
//!
//! A field the algorithm has no use for is refused rather than ignored, which
//! is what stops `{ name: "AES-CBC", tagLength: 128 }` compiling into a mode
//! that has no tag.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// An algorithm as it was written: the name, and the properties beside it.
struct Alg<'a> {
    name: String,
    props: Vec<(String, &'a Expression<'a>)>,
}

impl<'a> Alg<'a> {
    fn get(&self, key: &str) -> Option<&'a Expression<'a>> {
        self.props.iter().find(|(k, _)| k == key).map(|(_, e)| *e)
    }
}

/// The algorithm written at `at`, and nothing computed.
fn read_alg<'a>(b: &Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Alg<'a>> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs an algorithm", cx.name()));
    };
    match crate::infer::settled(b.sem(), e).without_parentheses() {
        Expression::StringLiteral(s) => {
            Ok(Alg { name: s.value.as_str().to_string(), props: Vec::new() })
        }
        Expression::ObjectExpression(o) => {
            let mut name = None;
            let mut props = Vec::new();
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return err(
                        b.file,
                        cx.span,
                        format!("`{}`'s algorithm takes named options, not a spread", cx.name()),
                    );
                };
                let Some(key) = p.key.static_name() else {
                    return err(
                        b.file,
                        cx.span,
                        format!("`{}`'s algorithm option names have to be written out", cx.name()),
                    );
                };
                if key == "name" {
                    let Expression::StringLiteral(s) = crate::infer::settled(b.sem(), &p.value).without_parentheses() else {
                        return err(
                            b.file,
                            cx.span,
                            "an algorithm's `name` has to be written out as a string",
                        );
                    };
                    name = Some(s.value.as_str().to_string());
                    continue;
                }
                props.push((key.to_string(), &p.value));
            }
            let Some(name) = name else {
                return err(b.file, cx.span, "an algorithm object needs a `name`");
            };
            Ok(Alg { name, props })
        }
        _ => err(
            b.file,
            cx.span,
            format!(
                "`{}`'s algorithm has to be written out at the call: what an \
                 algorithm needs beside its name is a different set per algorithm",
                cx.name()
            ),
        ),
    }
}

/// Every property the algorithm carried has to be one this reads. A name that
/// is not in `known` is an error saying so, which is what stops an option
/// being accepted and then dropped.
fn only<'a>(b: &Builder<'a>, cx: &Cx<'a>, alg: &Alg<'a>, known: &[&str]) -> R<()> {
    for (k, _) in &alg.props {
        if !known.contains(&k.as_str()) {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{}` takes {} beside its name, and this object has a `{k}`",
                    alg.name,
                    if known.is_empty() {
                        "nothing".to_string()
                    } else {
                        known.join(", ")
                    }
                ),
            );
        }
    }
    Ok(())
}

fn str_const<'a>(b: &mut Builder<'a>, v: &str) -> Operand {
    let i = b.intern(v);
    Operand::Const(Const::Str(i))
}

/// A string the algorithm names, or the empty string where it named none.
fn opt_name<'a>(b: &mut Builder<'a>, alg: &Alg<'a>, key: &str) -> R<Operand> {
    let Some(e) = alg.get(key) else { return Ok(str_const(b, "")) };
    let Expression::StringLiteral(s) = e.without_parentheses() else {
        let span = e.span();
        return err(b.file, span, format!("`{key}` has to be written out as a string"));
    };
    Ok(str_const(b, s.value.as_str()))
}

/// The bytes an option names, or the null pointer where it named none.
fn opt_bytes<'a>(b: &mut Builder<'a>, alg: &Alg<'a>, key: &str) -> R<Operand> {
    let Some(e) = alg.get(key) else { return Ok(Operand::Const(Const::Undef)) };
    byte_source(b, e, key)
}

/// A number an option names, or zero where it named none. Zero is what every
/// one of these reads as "the default", which each algorithm's own entry in
/// `runtime/subtle.c` decides.
fn opt_num<'a>(b: &mut Builder<'a>, alg: &Alg<'a>, key: &str) -> R<Operand> {
    let Some(e) = alg.get(key) else { return Ok(Operand::Const(Const::F64(0f64.to_bits()))) };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

fn arg_as<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize, want: &Ty) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes more arguments than this", cx.name()),
        );
    };
    let (rv, t, r) = b.expr_as(e, want, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

/// What WebCrypto calls a `BufferSource`: the bytes themselves, or the buffer
/// they are in.
///
/// An `ArrayBuffer` becomes a view over it rather than being handed across as
/// itself. The two are different objects with different layouts, and passing
/// one where the other is expected reads a `TsBuffer`'s view list as a
/// `TsArray`'s payload pointer, which is memory corruption rather than a wrong
/// answer.
///
/// A view of any other width, and a value that is one of several of these,
/// is a byte view over the same range of the same buffer: what the helper is
/// handed is a length in elements, so a `Uint16Array` handed as itself would
/// be half the bytes the program meant.
fn byte_source<'a>(b: &mut Builder<'a>, e: &'a Expression<'a>, what: &str) -> R<Operand> {
    let t = b.node_ty(e.node_id());
    // `data as BufferSource` names the union the standard takes and changes
    // nothing of what `data` is, so the bytes are read off the value written
    // under the assertion.
    if let (Ty::Sum(_), Expression::TSAsExpression(asserted)) = (t.inner(), e.without_parentheses()) {
        let under = b.node_ty(asserted.expression.node_id());
        if matches!(under.inner(), Ty::ArrayBuffer) || matches!(under.inner(), Ty::TypedArray(p) if p.size() == 1) {
            return byte_source(b, &asserted.expression, what);
        }
    }
    match t.inner() {
        Ty::ArrayBuffer => {
            let (rv, t, r) = b.expr_as(e, &Ty::ArrayBuffer, Repr::F64)?;
            let buf = b.materialise(rv, t, r);
            let out = Ty::TypedArray(crate::ty::Prim::U8);
            let rv = b.rt_call(
                "ts_buffer_view",
                vec![
                    buf,
                    Operand::Const(Const::Int(1)),
                    Operand::Const(Const::F64(0f64.to_bits())),
                    Operand::Const(Const::F64(0f64.to_bits())),
                    Operand::Const(Const::Bool(false)),
                ],
                out.clone(),
                Repr::F64,
            );
            Ok(b.into_temp(rv, out, Repr::F64))
        }
        Ty::TypedArray(p) if p.size() == 1 => {
            let want = Ty::TypedArray(*p);
            let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
            Ok(b.materialise(rv, t, r))
        }
        Ty::TypedArray(_) | Ty::DataView | Ty::Sum(_) | Ty::Union(_) => {
            let (rv, t, r) = b.expr(e)?;
            let held = b.materialise(rv, t.clone(), r);
            b.bytes_of_source(held, &t, e.span())
        }
        other => {
            let span = e.span();
            err(
                b.file,
                span,
                format!(
                    "`{what}` reads bytes: a `Uint8Array`, a `Buffer` or an `ArrayBuffer`, and this is a `{other}`"
                ),
            )
        }
    }
}

fn bytes<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes more arguments than this", cx.name()),
        );
    };
    byte_source(b, e, cx.name())
}

fn key<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Operand> {
    arg_as(b, cx, at, &Ty::CryptoKey)
}

fn flag<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return Ok(Operand::Const(Const::Bool(false)));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Bool, Repr::Int)?;
    Ok(b.materialise(rv, t, r))
}

/// The usage list a call wrote, as one comma-separated string.
///
/// The runtime does not act on it: what an operation may be handed is checked
/// against the key's algorithm, which is a stronger statement than the list.
/// It is carried so `key.usages` can answer, and joined here rather than
/// walked there because the runtime would otherwise build a container for a
/// value a program reads once.
fn usages<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        let i = b.intern("");
        return Ok(Operand::Const(Const::Str(i)));
    };
    let want = Ty::Array(Arc::new(Ty::Str));
    let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
    let list = b.materialise(rv, t, r);
    let sep = b.intern(",");
    let rv = b.rt_call(
        "ts_array_join",
        vec![
            list,
            Operand::Const(Const::Str(sep)),
            Operand::Const(Const::Int(crate::rt::elem_kind(&Ty::Str, false) as i64)),
        ],
        Ty::Str,
        Repr::F64,
    );
    Ok(b.into_temp(rv, Ty::Str, Repr::F64))
}

fn promise(inner: Ty) -> Ty {
    Ty::Promise(Arc::new(inner))
}

fn buffer() -> Ty {
    promise(Ty::ArrayBuffer)
}

pub fn digest<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    // A digest needs nothing beside its name, so the name may be one the
    // program arrives at as it runs, `NAMES[algorithm]`: the runtime is asked
    // for the digest of that name and rejects one it has not got, in the
    // standard's words. Every other member's algorithm decides what else it
    // reads, which is why those are written out.
    // `{ name: algorithm.name }` is the same name written inside the
    // dictionary the standard reads it out of.
    let computed = cx.call.arguments.first().and_then(|a| a.as_expression()).and_then(|e| match e.without_parentheses() {
        Expression::StringLiteral(_) => None,
        Expression::ObjectExpression(o) => match o.properties.as_slice() {
            [ObjectPropertyKind::ObjectProperty(p)]
                if p.key.static_name().as_deref() == Some("name")
                    && !matches!(p.value.without_parentheses(), Expression::StringLiteral(_))
                    && b.node_ty(p.value.node_id()).is_str() =>
            {
                Some(&p.value)
            }
            _ => None,
        },
        _ => b.node_ty(e.node_id()).is_str().then_some(e),
    });
    let name = match computed {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => {
            let alg = read_alg(b, &cx, 0)?;
            only(b, &cx, &alg, &[])?;
            str_const(b, &alg.name)
        }
    };
    let data = bytes(b, &cx, 1)?;
    let out = buffer();
    let rv = b.rt_call("ts_subtle_digest", vec![name, data], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `encrypt` and `decrypt`, which differ by one flag.
///
/// Two helpers rather than one: RSA-OAEP reaches an `EVP_PKEY` and the AES
/// modes do not, and which of them a call is, is written down at the call.
pub fn cipher<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let alg = read_alg(b, &cx, 0)?;
    let known: &[&str] = match alg.name.as_str() {
        "AES-GCM" => &["iv", "additionalData", "tagLength"],
        "AES-CBC" => &["iv"],
        "AES-CTR" => &["counter", "length"],
        "RSA-OAEP" => &["label"],
        _ => return err(b.file, cx.span, format!("`{}` does not encrypt", alg.name)),
    };
    only(b, &cx, &alg, known)?;
    let name = str_const(b, &alg.name);
    let k = key(b, &cx, 1)?;
    let data = bytes(b, &cx, 2)?;
    let decrypt = Operand::Const(Const::Bool(cx.name() == "decrypt"));
    let out = buffer();
    if alg.name == "RSA-OAEP" {
        let label = opt_bytes(b, &alg, "label")?;
        let rv = b.rt_call(
            "ts_subtle_rsa_cipher",
            vec![name, k, data, label, decrypt],
            out.clone(),
            Repr::F64,
        );
        return Ok((rv, out, Repr::F64));
    }
    // The block the mode counts from: an iv for CBC and GCM, a counter for
    // CTR. One position, because no mode has two.
    let iv = if alg.name == "AES-CTR" {
        opt_bytes(b, &alg, "counter")?
    } else {
        opt_bytes(b, &alg, "iv")?
    };
    let aad = opt_bytes(b, &alg, "additionalData")?;
    let n0 = match alg.name.as_str() {
        "AES-GCM" => opt_num(b, &alg, "tagLength")?,
        "AES-CTR" => opt_num(b, &alg, "length")?,
        _ => Operand::Const(Const::F64(0f64.to_bits())),
    };
    let rv = b.rt_call(
        "ts_subtle_aes",
        vec![name, k, data, iv, aad, n0, decrypt],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `sign` and `verify`, which take their arguments in a different order and
/// answer different things.
///
/// HMAC is its own pair of helpers: it is a digest over bytes and reaches none
/// of the public-key machinery the other four do.
pub fn sign<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let verify = cx.name() == "verify";
    let alg = read_alg(b, &cx, 0)?;
    let known: &[&str] = match alg.name.as_str() {
        // The key carries its hash, and an HMAC algorithm handed to `sign`
        // reads its name alone, so the object a program imported the key
        // with signs as well: Hono passes one object to both.
        "HMAC" => &["hash", "length"],
        "RSASSA-PKCS1-v1_5" | "Ed25519" => &[],
        "ECDSA" => &["hash"],
        "RSA-PSS" => &["saltLength"],
        _ => return err(b.file, cx.span, format!("`{}` does not sign", alg.name)),
    };
    only(b, &cx, &alg, known)?;
    // Read for what writing them does, as the object literal node builds
    // would read them, and then not used.
    if alg.name == "HMAC" {
        for key in ["hash", "length"] {
            if let Some(e) = alg.get(key) {
                let (rv, t, r) = b.expr(e)?;
                b.materialise(rv, t, r);
            }
        }
    }
    if alg.name == "RSA-PSS" && alg.get("saltLength").is_none() {
        return err(
            b.file,
            cx.span,
            "`RSA-PSS` has no default salt length in the specification; write `saltLength`",
        );
    }
    if alg.name == "ECDSA" && alg.get("hash").is_none() {
        return err(b.file, cx.span, "`ECDSA` needs the `hash` it signs over");
    }
    let name = str_const(b, &alg.name);
    let hash = opt_name(b, &alg, "hash")?;
    let k = key(b, &cx, 1)?;
    let n0 = opt_num(b, &alg, "saltLength")?;
    let mac = alg.name == "HMAC";
    if verify {
        let sig = bytes(b, &cx, 2)?;
        let data = bytes(b, &cx, 3)?;
        let out = promise(Ty::Bool);
        let (helper, args) = if mac {
            ("ts_subtle_hmac_verify", vec![name, k, sig, data])
        } else {
            ("ts_subtle_pkey_verify", vec![name, hash, k, sig, data, n0])
        };
        let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }
    let data = bytes(b, &cx, 2)?;
    let out = buffer();
    let (helper, args) = if mac {
        ("ts_subtle_hmac_sign", vec![name, k, data])
    } else {
        ("ts_subtle_pkey_sign", vec![name, hash, k, data, n0])
    };
    let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `deriveBits` and `deriveKey`, which are one derivation with the answer kept
/// two different ways.
///
/// Four helpers rather than one: a stretch of bytes this runtime already holds
/// and an agreement with another key have nothing in common underneath, and
/// which of the two a call is, is written down at the call.
pub fn derive<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let to_key = cx.name() == "deriveKey";
    let alg = read_alg(b, &cx, 0)?;
    let known: &[&str] = match alg.name.as_str() {
        "HKDF" => &["hash", "salt", "info"],
        "PBKDF2" => &["hash", "salt", "iterations"],
        "ECDH" | "X25519" => &["public"],
        _ => return err(b.file, cx.span, format!("`{}` does not derive bits", alg.name)),
    };
    only(b, &cx, &alg, known)?;
    let agreement = matches!(alg.name.as_str(), "ECDH" | "X25519");
    if !agreement && alg.get("hash").is_none() {
        return err(
            b.file,
            cx.span,
            format!("`{}` needs the `hash` it derives with", alg.name),
        );
    }
    if agreement && alg.get("public").is_none() {
        return err(
            b.file,
            cx.span,
            format!("`{}` needs the `public` key it agrees with", alg.name),
        );
    }
    let name = str_const(b, &alg.name);
    let hash = opt_name(b, &alg, "hash")?;
    let k = key(b, &cx, 1)?;
    let peer = match alg.get("public") {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::CryptoKey, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::Undef),
    };
    let salt = opt_bytes(b, &alg, "salt")?;
    let info = opt_bytes(b, &alg, "info")?;
    let n0 = opt_num(b, &alg, "iterations")?;
    if to_key {
        // The derived algorithm, which is what the bits become rather than
        // something the caller is handed. Its length is what says how many
        // bits to derive, so it is read out of the second algorithm object
        // rather than written twice.
        let to = read_alg(b, &cx, 2)?;
        let to_known: &[&str] = match to.name.as_str() {
            "AES-GCM" | "AES-CBC" | "AES-CTR" => &["length"],
            "HMAC" => &["hash", "length"],
            _ => {
                return err(
                    b.file,
                    cx.span,
                    format!("`deriveKey` cannot make a `{}`: it makes a secret key", to.name),
                )
            }
        };
        only(b, &cx, &to, to_known)?;
        let bits = opt_num(b, &to, "length")?;
        let to_name = str_const(b, &to.name);
        let to_hash = opt_name(b, &to, "hash")?;
        let extractable = flag(b, &cx, 3)?;
        let used = usages(b, &cx, 4)?;
        let out = promise(Ty::CryptoKey);
        let (helper, args) = if agreement {
            (
                "ts_subtle_agree_key",
                vec![name, k, peer, bits, to_name, to_hash, extractable, used],
            )
        } else {
            (
                "ts_subtle_kdf_key",
                vec![name, hash, k, salt, info, n0, bits, to_name, to_hash, extractable, used],
            )
        };
        let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }
    // `deriveBits(alg, key)` with no length is the whole agreement, which the
    // specification allows for ECDH and X25519 alone.
    let bits = match cx.call.arguments.get(2).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None if agreement => Operand::Const(Const::F64(0f64.to_bits())),
        None => {
            return err(
                b.file,
                cx.span,
                format!("`{}` needs the number of bits to derive", alg.name),
            )
        }
    };
    let out = buffer();
    let (helper, args) = if agreement {
        ("ts_subtle_agree", vec![name, k, peer, bits])
    } else {
        ("ts_subtle_kdf", vec![name, hash, k, salt, info, n0, bits])
    };
    let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn generate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let alg = read_alg(b, &cx, 0)?;
    let known: &[&str] = match alg.name.as_str() {
        "AES-GCM" | "AES-CBC" | "AES-CTR" | "AES-KW" => &["length"],
        "HMAC" => &["hash", "length"],
        "RSA-OAEP" | "RSA-PSS" | "RSASSA-PKCS1-v1_5" => {
            &["modulusLength", "publicExponent", "hash"]
        }
        "ECDSA" | "ECDH" => &["namedCurve"],
        "Ed25519" | "X25519" => &[],
        _ => {
            return err(
                b.file,
                cx.span,
                format!("`{}` has no key to generate", alg.name),
            )
        }
    };
    only(b, &cx, &alg, known)?;
    let secret = crate::api::crypto::is_secret(&alg.name);
    if !secret && alg.name.starts_with("RSA") && alg.get("modulusLength").is_none() {
        return err(b.file, cx.span, "an RSA key needs a `modulusLength`");
    }
    if matches!(alg.name.as_str(), "ECDSA" | "ECDH") && alg.get("namedCurve").is_none() {
        return err(b.file, cx.span, "an elliptic-curve key needs a `namedCurve`");
    }
    if matches!(alg.name.as_str(), "AES-GCM" | "AES-CBC" | "AES-CTR" | "AES-KW")
        && alg.get("length").is_none()
    {
        return err(b.file, cx.span, "an AES key needs a `length`");
    }
    let name = str_const(b, &alg.name);
    let hash = opt_name(b, &alg, "hash")?;
    let used = usages(b, &cx, 2)?;
    if secret {
        let n0 = opt_num(b, &alg, "length")?;
        let extractable = flag(b, &cx, 1)?;
        let out = promise(Ty::CryptoKey);
        let rv = b.rt_call(
            "ts_subtle_generate",
            vec![name, hash, n0, extractable, used],
            out.clone(),
            Repr::F64,
        );
        return Ok((rv, out, Repr::F64));
    }
    let curve = opt_name(b, &alg, "namedCurve")?;
    let n0 = opt_num(b, &alg, "modulusLength")?;
    // `publicExponent` is a `Uint8Array` in the specification, and it is 65537
    // in every program anybody has written. What crosses is the number, read
    // from the bytes here: a big-endian integer of at most four bytes is what
    // BoringSSL takes, and anything else is refused by name.
    let n1 = match alg.get("publicExponent") {
        None => Operand::Const(Const::F64(0f64.to_bits())),
        Some(e) => {
            let Some(v) = exponent_of(e) else {
                return err(
                    b.file,
                    cx.span,
                    "`publicExponent` has to be written out, as \
                     `new Uint8Array([1, 0, 1])` or `new Uint8Array([3])`",
                );
            };
            Operand::Const(Const::F64(v.to_bits()))
        }
    };
    let extractable = flag(b, &cx, 1)?;
    let pair = crate::api::record::interned(&b.a.shapes, "CryptoKeyPair");
    let Some(pair) = pair else {
        return err(b.file, cx.span, "the `CryptoKeyPair` layout was not interned");
    };
    let ops = elem_ops_operand(&pair);
    let out = promise(pair);
    let rv = b.rt_call(
        "ts_subtle_generate_pair",
        vec![name, hash, curve, n0, n1, extractable, used, ops],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `new Uint8Array([1, 0, 1])` as the number it spells.
fn exponent_of(e: &Expression<'_>) -> Option<f64> {
    let Expression::NewExpression(n) = e.without_parentheses() else { return None };
    let Expression::Identifier(id) = &n.callee else { return None };
    if id.name.as_str() != "Uint8Array" {
        return None;
    }
    let Some(Expression::ArrayExpression(a)) = n.arguments.first().and_then(|a| a.as_expression())
    else {
        return None;
    };
    let mut v: u64 = 0;
    for el in &a.elements {
        let Some(Expression::NumericLiteral(x)) = el.as_expression() else { return None };
        let byte = x.value;
        if !(0.0..=255.0).contains(&byte) || byte.fract() != 0.0 {
            return None;
        }
        v = v.checked_mul(256)?.checked_add(byte as u64)?;
    }
    (v > 0 && v <= u32::MAX as u64).then_some(v as f64)
}

/// Which of the three formats a name is, as the number the runtime switches
/// on. The declared parameter is the set of three, so nothing else arrives.
fn format_of<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Operand> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a format", cx.name()));
    };
    let Expression::StringLiteral(s) = e.without_parentheses() else {
        return err(
            b.file,
            cx.span,
            format!("`{}`'s format has to be written out", cx.name()),
        );
    };
    let n: f64 = match s.value.as_str() {
        "raw" => 0.0,
        "spki" => 1.0,
        "pkcs8" => 2.0,
        other => {
            return err(
                b.file,
                cx.span,
                format!("`{other}` is not a key format built here: raw, spki and pkcs8 are"),
            )
        }
    };
    Ok(Operand::Const(Const::F64(n.to_bits())))
}

pub fn import_key<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let format = format_of(b, &cx)?;
    let data = bytes(b, &cx, 1)?;
    let alg = read_alg(b, &cx, 2)?;
    let known: &[&str] = match alg.name.as_str() {
        "HMAC" => &["hash"],
        "ECDSA" | "ECDH" => &["namedCurve"],
        "RSA-OAEP" | "RSA-PSS" | "RSASSA-PKCS1-v1_5" => &["hash"],
        _ => &[],
    };
    only(b, &cx, &alg, known)?;
    let name = str_const(b, &alg.name);
    let hash = opt_name(b, &alg, "hash")?;
    let extractable = flag(b, &cx, 3)?;
    let used = usages(b, &cx, 4)?;
    let out = promise(Ty::CryptoKey);
    // A raw secret key is its bytes and nothing else. Splitting it from the
    // key parsers is what keeps a program that imports one from linking every
    // key method BoringSSL has, which is where ML-KEM and ML-DSA came in.
    let secret = crate::api::crypto::is_secret(&alg.name);
    if secret {
        let Operand::Const(Const::F64(bits)) = format else {
            return err(b.file, cx.span, "a format is written out");
        };
        if f64::from_bits(bits) != 0.0 {
            return err(
                b.file,
                cx.span,
                format!("a `{}` key has only a raw form", alg.name),
            );
        }
        let rv = b.rt_call(
            "ts_subtle_import_secret",
            vec![data, name, hash, extractable, used],
            out.clone(),
            Repr::F64,
        );
        return Ok((rv, out, Repr::F64));
    }
    let curve = opt_name(b, &alg, "namedCurve")?;
    let rv = b.rt_call(
        "ts_subtle_import_pkey",
        vec![format, data, name, hash, curve, extractable, used],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

pub fn export_key<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let format = format_of(b, &cx)?;
    let k = key(b, &cx, 1)?;
    let out = buffer();
    let rv = b.rt_call("ts_subtle_export", vec![format, k], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `wrapKey(format, key, wrappingKey, wrapAlgorithm)`.
///
/// An export and an encrypt, which is what the specification says it is. Both
/// happen in one runtime call rather than two: chaining them here would put
/// the encrypt on the loop behind whatever was queued when the export settled,
/// and nothing between the two is observable.
pub fn wrap_key<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let format = format_of(b, &cx)?;
    let subject = key(b, &cx, 1)?;
    let wrapping = key(b, &cx, 2)?;
    let alg = read_alg(b, &cx, 3)?;
    let known: &[&str] = match alg.name.as_str() {
        "AES-GCM" => &["iv", "additionalData", "tagLength"],
        "AES-CBC" => &["iv"],
        "AES-KW" => &[],
        "RSA-OAEP" => &["label"],
        other => {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{other}` does not wrap a key: AES-KW, AES-GCM, AES-CBC and RSA-OAEP do"
                ),
            )
        }
    };
    only(b, &cx, &alg, known)?;
    let name = str_const(b, &alg.name);
    let out = buffer();
    let rv = match alg.name.as_str() {
        "AES-KW" => b.rt_call(
            "ts_subtle_wrap_kw",
            vec![format, name, wrapping, subject],
            out.clone(),
            Repr::F64,
        ),
        "RSA-OAEP" => {
            let label = opt_bytes(b, &alg, "label")?;
            b.rt_call(
                "ts_subtle_wrap_oaep",
                vec![format, name, wrapping, subject, label],
                out.clone(),
                Repr::F64,
            )
        }
        _ => {
            let iv = opt_bytes(b, &alg, "iv")?;
            let aad = opt_bytes(b, &alg, "additionalData")?;
            let tag = opt_num(b, &alg, "tagLength")?;
            b.rt_call(
                "ts_subtle_wrap_aes",
                vec![format, name, wrapping, subject, iv, aad, tag],
                out.clone(),
                Repr::F64,
            )
        }
    };
    Ok((rv, out, Repr::F64))
}

/// `unwrapKey(format, wrapped, unwrappingKey, unwrapAlgorithm, keyAlgorithm,
/// extractable, usages)`.
///
/// A decrypt and an import, in one call for the reason `wrap_key` gives. The
/// second algorithm is the one the key that comes out is for, and whether that
/// key is a secret decides which import runs: a program unwrapping an AES key
/// must not link the key parser an asymmetric one reaches.
pub fn unwrap_key<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let format = format_of(b, &cx)?;
    let data = bytes(b, &cx, 1)?;
    let unwrapping = key(b, &cx, 2)?;
    let wrap = read_alg(b, &cx, 3)?;
    let known: &[&str] = match wrap.name.as_str() {
        "AES-GCM" => &["iv", "additionalData", "tagLength"],
        "AES-CBC" => &["iv"],
        "AES-KW" => &[],
        "RSA-OAEP" => &["label"],
        other => {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{other}` does not unwrap a key: AES-KW, AES-GCM, AES-CBC and \
                     RSA-OAEP do"
                ),
            )
        }
    };
    only(b, &cx, &wrap, known)?;
    let into = read_alg(b, &cx, 4)?;
    let into_known: &[&str] = match into.name.as_str() {
        "HMAC" => &["hash"],
        "ECDSA" | "ECDH" => &["namedCurve"],
        "RSA-OAEP" | "RSA-PSS" | "RSASSA-PKCS1-v1_5" => &["hash"],
        _ => &[],
    };
    only(b, &cx, &into, into_known)?;
    let secret = crate::api::crypto::is_secret(&into.name);
    let wrap_name = str_const(b, &wrap.name);
    let into_name = str_const(b, &into.name);
    let into_hash = opt_name(b, &into, "hash")?;
    let curve = opt_name(b, &into, "namedCurve")?;
    let extractable = flag(b, &cx, 5)?;
    let used = usages(b, &cx, 6)?;
    let pkey = Operand::Const(Const::Bool(!secret));
    let out = promise(Ty::CryptoKey);
    let rv = match wrap.name.as_str() {
        "AES-KW" => b.rt_call(
            "ts_subtle_unwrap_kw",
            vec![
                format, data, wrap_name, unwrapping, into_name, into_hash, curve,
                extractable, used, pkey,
            ],
            out.clone(),
            Repr::F64,
        ),
        "RSA-OAEP" => {
            let label = opt_bytes(b, &wrap, "label")?;
            b.rt_call(
                "ts_subtle_unwrap_oaep",
                vec![
                    format, data, wrap_name, unwrapping, label, into_name, into_hash,
                    curve, extractable, used, pkey,
                ],
                out.clone(),
                Repr::F64,
            )
        }
        _ => {
            let iv = opt_bytes(b, &wrap, "iv")?;
            let aad = opt_bytes(b, &wrap, "additionalData")?;
            let tag = opt_num(b, &wrap, "tagLength")?;
            b.rt_call(
                "ts_subtle_unwrap_aes",
                vec![
                    format, data, wrap_name, unwrapping, iv, aad, tag, into_name,
                    into_hash, curve, extractable, used, pkey,
                ],
                out.clone(),
                Repr::F64,
            )
        }
    };
    Ok((rv, out, Repr::F64))
}
