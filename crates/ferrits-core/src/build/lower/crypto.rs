//! `node:crypto`'s streaming half, and the reduction that keeps the chain most
//! code writes from allocating a context at all.

use super::super::*;
use super::{Args, Cx};

/// `crypto.getRandomValues(array)`: fills `array` in place with cryptographic
/// random bytes and returns the same view it was handed.
///
/// Byte-oriented typed arrays (`Uint8Array`, `Buffer`, `Uint8ClampedArray`) go
/// straight into `ts_crypto_random_fill`. Any other `TypedArray`, `DataView`,
/// `ArrayBufferView` interface, or union of views builds a `Uint8Array` view
/// over the same backing buffer range via `bytes_of_source`, fills through that
/// view, drops the temporary view, and returns the original operand.
pub fn get_random_values<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.at(0) else {
        return err(b.file, cx.span, "`getRandomValues` takes a typed array or `ArrayBufferView`");
    };
    let (orig, ty, _repr) = b.passed(arg)?;
    if matches!(
        ty.inner(),
        Ty::TypedArray(crate::ty::Prim::U8 | crate::ty::Prim::U8B | crate::ty::Prim::U8C)
    ) {
        let rv = b.rt_call("ts_crypto_random_fill", vec![orig], ty.clone(), Repr::F64);
        return Ok((rv, ty, Repr::F64));
    }
    let view = b.bytes_of_source(orig.clone(), &ty, cx.span)?;
    let filled = b.rt_call(
        "ts_crypto_random_fill",
        vec![view],
        Ty::TypedArray(crate::ty::Prim::U8),
        Repr::F64,
    );
    let _ = b.into_temp(filled, Ty::TypedArray(crate::ty::Prim::U8), Repr::F64);
    Ok((RValue::Use(orig), ty, Repr::F64))
}

/// `createHmac(alg, key)`, whose key is a string or the bytes of one.
///
/// Two helpers rather than one taking a tagged value: which it is, is a
/// compile-time question everywhere it is asked, so the branch is here and
/// not in the runtime.
pub fn create_hmac<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (Some(alg), Some(key)) = (arg_at(&cx, 0), arg_at(&cx, 1)) else {
        return err(b.file, cx.span, "`createHmac` takes a digest name and a key");
    };
    let (rv, t, r) = b.expr_as(alg, &Ty::Str, Repr::F64)?;
    let alg = b.materialise(rv, t, r);
    let (name, want) = data_helper(b, key, "ts_hmac_new_str", "ts_hmac_new");
    let (rv, t, r) = b.expr_as(key, &want, Repr::F64)?;
    let key = b.materialise(rv, t, r);
    let rv = b.rt_call(name, vec![alg, key], Ty::Hmac, Repr::F64);
    Ok((rv, Ty::Hmac, Repr::F64))
}

/// `update(data)` on either surface, answering the object it was called on.
pub fn update<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, "`update` needs something to hash");
    };
    let (name, want) = data_helper(b, e, "ts_hash_update_str", "ts_hash_update");
    let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
    let data = b.materialise(rv, t, r);
    let out = cx.recv_ty.clone();
    let rv = b.rt_call(name, vec![recv, data], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

pub fn create_private_key<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    pem_key(b, cx, "ts_keyobject_private_str", "ts_keyobject_private")
}

pub fn create_public_key<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    pem_key(b, cx, "ts_keyobject_public_str", "ts_keyobject_public")
}

fn pem_key<'a>(b: &mut Builder<'a>, cx: Cx<'a>, string: &'static str, bytes: &'static str) -> R<(RValue, Ty, Repr)> {
    let Some(e) = arg_at(&cx, 0) else {
        return err(b.file, cx.span, "this takes the PEM a key is read from");
    };
    let (name, want) = data_helper(b, e, string, bytes);
    let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
    let pem = b.materialise(rv, t, r);
    let rv = b.rt_call(name, vec![pem], Ty::KeyObject, Repr::F64);
    Ok((rv, Ty::KeyObject, Repr::F64))
}

/// `digest()` answers the bytes and `digest(enc)` their spelling.
pub fn digest<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    match arg_at(&cx, 0) {
        None => {
            let out = Ty::TypedArray(crate::ty::Prim::U8B);
            let rv = b.rt_call("ts_hash_digest", vec![recv], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            let enc = b.materialise(rv, t, r);
            let rv = b.rt_call("ts_hash_digest_enc", vec![recv, enc], Ty::Str, Repr::F64);
            Ok((rv, Ty::Str, Repr::F64))
        }
    }
}

/// `hash(alg, data, outputEncoding)`, one `EVP_Digest`.
///
/// Hex has a helper of its own, `"buffer"` is the digest's bytes, and any
/// other encoding is those bytes read the way `Buffer.prototype.toString`
/// reads them.
pub fn hash<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (Some(alg), Some(data)) = (arg_at(&cx, 0), arg_at(&cx, 1)) else {
        return err(b.file, cx.span, "`hash` takes an algorithm and the data to digest");
    };
    let enc = arg_at(&cx, 2);
    let hex = match enc.map(Expression::without_parentheses) {
        None => true,
        Some(Expression::StringLiteral(s)) => s.value == "hex",
        Some(_) => false,
    };
    let buffer = cx.ty.inner() == &Ty::TypedArray(crate::ty::Prim::U8B);
    let (rv, t, r) = b.expr_as(alg, &Ty::Str, Repr::F64)?;
    let alg = b.materialise(rv, t, r);
    let (name, want) = match (hex, b.node_ty(data.node_id()).inner()) {
        (true, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => ("ts_crypto_hash_str_hex", Ty::Str),
        (true, _) => ("ts_crypto_hash_hex", Ty::TypedArray(crate::ty::Prim::U8)),
        (false, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => ("ts_crypto_hash_str_bytes", Ty::Str),
        (false, _) => ("ts_crypto_hash_bytes", Ty::TypedArray(crate::ty::Prim::U8)),
    };
    let (rv, t, r) = b.expr_as(data, &want, Repr::F64)?;
    let data = b.materialise(rv, t, r);
    if hex {
        let rv = b.rt_call(name, vec![alg, data], Ty::Str, Repr::F64);
        return Ok((rv, Ty::Str, Repr::F64));
    }
    let bytes_ty = Ty::TypedArray(crate::ty::Prim::U8B);
    let rv = b.rt_call(name, vec![alg, data], bytes_ty.clone(), Repr::F64);
    if buffer {
        return Ok((rv, bytes_ty, Repr::F64));
    }
    let bytes = b.materialise(rv, bytes_ty, Repr::F64);
    let Some(enc) = enc else { return err(b.file, cx.span, "`hash` needs an encoding here") };
    let (rv, t, r) = b.expr_as(enc, &Ty::Str, Repr::F64)?;
    let enc = b.materialise(rv, t, r);
    let rv = b.rt_call(
        "ts_buf_to_str",
        vec![bytes, enc, Operand::Const(Const::F64(0f64.to_bits())), Operand::Const(Const::F64(f64::INFINITY.to_bits()))],
        Ty::Str,
        Repr::F64,
    );
    Ok((rv, Ty::Str, Repr::F64))
}

/// `randomInt(max)` and `randomInt(min, max)`, which is node's overloading of
/// one function on how many arguments were written.
///
/// A default cannot stand in for the missing one: the argument that is left
/// off is the *first*, so `randomInt(6)` is `randomInt(0, 6)` and reading a
/// default at position one would answer `randomInt(6, 0)`.
pub fn random_int<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let n = cx.call.arguments.len();
    let (lo, hi) = match n {
        1 => (None, arg_at(&cx, 0)),
        2 => (arg_at(&cx, 0), arg_at(&cx, 1)),
        _ => return err(b.file, cx.span, "`randomInt` takes a max, or a min and a max"),
    };
    let min = match lo {
        None => Operand::Const(Const::F64(0f64.to_bits())),
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            b.materialise(rv, t, r)
        }
    };
    let Some(hi) = hi else {
        return err(b.file, cx.span, "`randomInt` needs a max");
    };
    let (rv, t, r) = b.expr_as(hi, &Ty::Num, Repr::F64)?;
    let max = b.materialise(rv, t, r);
    let rv = b.rt_call("ts_crypto_random_int", vec![min, max], Ty::Num, Repr::F64);
    Ok((rv, Ty::Num, Repr::F64))
}

fn arg_at<'a>(cx: &Cx<'a>, i: usize) -> Option<&'a Expression<'a>> {
    cx.call.arguments.get(i).and_then(|a| a.as_expression())
}

/// Which of a pair of helpers takes this expression, and at what type.
///
/// A string is hashed as its UTF-8 bytes, which is what node does with one and
/// what the bytes half already holds; the two are separate helpers because
/// `TsString` and `TsArray` are different objects, not because the digest
/// differs.
fn data_helper<'a>(
    b: &Builder<'a>,
    e: &'a Expression<'a>,
    string: &'static str,
    bytes: &'static str,
) -> (&'static str, Ty) {
    match b.node_ty(e.node_id()).inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => (string, Ty::Str),
        _ => (bytes, Ty::TypedArray(crate::ty::Prim::U8)),
    }
}

impl<'a> Builder<'a> {
    /// `createHash(alg).update(data).digest(...)`, written as one expression,
    /// as `EVP_Digest` rather than as a context.
    ///
    /// The chain is what most code writes and it is the whole of the 3.4x
    /// between this and the same digest in C: node's cost is a JavaScript
    /// object per operation and a Buffer around the answer, and an object
    /// nothing else can reach needs neither. Written out this way the two
    /// intermediates are anonymous, so nothing can observe them and the
    /// reduction cannot change what the program sees.
    ///
    /// It has to be decided before the receiver is lowered, which is why it is
    /// here and not in `digest` above: lowering the receiver is what allocates
    /// the context this exists to avoid.
    pub(in crate::build) fn one_shot_digest(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        span: Span,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        if m.property.name.as_str() != "digest" {
            return Ok(None);
        }
        // The receiver is an `update` on something that is a `Hash`, and that
        // something is the `createHash` call itself.
        let Expression::CallExpression(up) = m.object.without_parentheses() else {
            return Ok(None);
        };
        let Expression::StaticMemberExpression(um) = &up.callee else { return Ok(None) };
        if um.property.name.as_str() != "update" {
            return Ok(None);
        }
        if self.node_ty(um.object.node_id()).inner() != &Ty::Hash {
            return Ok(None);
        }
        let Expression::CallExpression(mk) = um.object.without_parentheses() else {
            return Ok(None);
        };
        if self.crypto_member(mk) != Some("createHash") {
            return Ok(None);
        }
        let (Some(alg), Some(data)) = (
            mk.arguments.first().and_then(|a| a.as_expression()),
            up.arguments.first().and_then(|a| a.as_expression()),
        ) else {
            return Ok(None);
        };
        // The spelling, which decides the helper. `digest()` with no argument
        // answers the bytes; the three encodings are the ones the surface
        // declares, and hex is the only one with a one-shot of its own.
        let enc = match c.arguments.first().and_then(|a| a.as_expression()) {
            None => None,
            // Written out, because it decides which helper this becomes. A
            // computed one would have to branch on it here, which is the
            // context path the reduction exists to avoid, so the object is
            // built and the ordinary members run.
            Some(Expression::StringLiteral(s)) => Some(s.value.as_str()),
            Some(_) => return Ok(None),
        };
        // Only hex has a one-shot of its own. base64 would be the digest
        // followed by the encoder, which is the streaming path with an extra
        // copy rather than a shorter one.
        if matches!(enc, Some(e) if e != "hex") {
            return Ok(None);
        }
        let (rv, t, r) = self.expr_as(alg, &Ty::Str, Repr::F64)?;
        let alg = self.materialise(rv, t, r);
        let string = matches!(
            self.node_ty(data.node_id()).inner(),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)
        );
        let want = if string { Ty::Str } else { Ty::TypedArray(crate::ty::Prim::U8) };
        let (rv, t, r) = self.expr_as(data, &want, Repr::F64)?;
        let data = self.materialise(rv, t, r);
        let (name, out) = match (enc.is_some(), string) {
            (true, true) => ("ts_crypto_hash_str_hex", Ty::Str),
            (true, false) => ("ts_crypto_hash_hex", Ty::Str),
            (false, true) => {
                ("ts_crypto_hash_str_bytes", Ty::TypedArray(crate::ty::Prim::U8B))
            }
            (false, false) => {
                ("ts_crypto_hash_bytes", Ty::TypedArray(crate::ty::Prim::U8B))
            }
        };
        let _ = span;
        let rv = self.rt_call(name, vec![alg, data], out.clone(), Repr::F64);
        Ok(Some((rv, out, Repr::F64)))
    }

    /// The `node:crypto` member a call names, where it names one.
    ///
    /// Both spellings: `createHash(a)` through an import and
    /// `crypto.createHash(a)` through the namespace. A function of the
    /// program's own that happens to be called `createHash` is not one of
    /// these, which is what makes the reduction above sound: it is the
    /// module's member or it is nothing.
    fn crypto_member(&self, c: &'a CallExpression<'a>) -> Option<&str> {
        match &c.callee {
            Expression::Identifier(id) => {
                let sym = self.sym_of_ref(id)?;
                let (module, member) = self.a.imports.get(&sym)?;
                (crate::api::resolved(module) == Some("crypto")).then_some(member.as_str())
            }
            Expression::StaticMemberExpression(m) => {
                (self.surface_target(&m.object) == Some("crypto"))
                    .then_some(m.property.name.as_str())
            }
            _ => None,
        }
    }
}

/// `generateKeyPairSync(type, options)`, whose type picks the generator.
///
/// One entry per family rather than one taking the name, which is where every
/// algorithm here is chosen. Measured, it saves nothing: `runtime/subtle.c`
/// carries the numbers and why `EVP_PKEY` rather than the family is what a
/// keypair program pays for.
pub fn generate_key_pair<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(kind) = arg_at(&cx, 0).and_then(crate::infer::written_name) else {
        return err(
            b.file,
            cx.span,
            "`generateKeyPairSync` needs its key type written out, as \
             `generateKeyPairSync(\"ed25519\")`: which one it is decides which \
             generator the program links",
        );
    };
    let ops = Operand::Const(Const::ElemOps(cx.ty.inner().clone()));
    let opts = arg_at(&cx, 1);
    let mut args = Vec::new();
    let helper = match kind.as_str() {
        "rsa" => {
            let bits = num_option(b, opts, "modulusLength", &cx)?;
            let exp = opts.and_then(|o| written_num(o, "publicExponent")).unwrap_or(65537.0);
            args.push(Operand::Const(Const::F64(bits.to_bits())));
            args.push(Operand::Const(Const::F64(exp.to_bits())));
            "ts_keyobject_gen_rsa"
        }
        "ec" => {
            let Some(curve) = opts.and_then(|o| crate::infer::written_prop(o, "namedCurve")) else {
                return err(
                    b.file,
                    cx.span,
                    "`generateKeyPairSync(\"ec\")` needs its `namedCurve` written out, as \
                     `{ namedCurve: \"P-256\" }`",
                );
            };
            let s = b.intern(&curve);
            args.push(Operand::Const(Const::Str(s)));
            "ts_keyobject_gen_ec"
        }
        "ed25519" => "ts_keyobject_gen_ed25519",
        "x25519" => "ts_keyobject_gen_x25519",
        other => {
            return err(
                b.file,
                cx.span,
                format!(
                    "`generateKeyPairSync` builds `rsa`, `ec`, `ed25519` and `x25519`, \
                     not `{other}`: BoringSSL is what is linked here and a key type it \
                     lacks is a gap rather than something to approximate"
                ),
            )
        }
    };
    args.push(ops);
    let rv = b.rt_call(helper, args, cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty.clone(), cx.repr))
}

/// The number an option was written with, which a key size has to be.
fn num_option<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    cx: &Cx<'a>,
) -> R<f64> {
    match opts.and_then(|o| written_num(o, key)) {
        Some(n) => Ok(n),
        None => err(
            b.file,
            cx.span,
            format!("`generateKeyPairSync` needs `{key}` written out as a number"),
        ),
    }
}

/// The number an object literal writes at `key`, where it writes a literal one.
///
/// The numeric half of `written_prop`, which reads strings: a key size is
/// written out at the call in every program that has one, and reading it here
/// is what lets the generator take it as a constant.
fn written_num(e: &Expression<'_>, key: &str) -> Option<f64> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else { return None };
    o.properties.iter().find_map(|p| {
        let ObjectPropertyKind::ObjectProperty(p) = p else { return None };
        if p.key.static_name()? != key {
            return None;
        }
        match p.value.without_parentheses() {
            Expression::NumericLiteral(n) => Some(n.value),
            _ => None,
        }
    })
}

/// `key.export({ format })`, whose format decides both the helper and the type.
///
/// The encoding is the key's own half: SPKI for a public key and PKCS#8 for a
/// private one, which are node's `spki` and `pkcs8`. A `type` written at the
/// call has to agree with that, so a mismatch is a compile error naming it
/// rather than an encoding nobody asked for.
pub fn key_export<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let opts = arg_at(&cx, 0);
    let format = opts.and_then(|o| crate::infer::written_prop(o, "format"));
    let helper = match format.as_deref() {
        Some("pem") => "ts_keyobject_export_pem",
        Some("der") => "ts_keyobject_export_der",
        // The checker answered the type from the same option, so anything
        // else stopped there and this cannot be reached with one.
        _ => return err(b.file, cx.span, "`export` needs `format: \"pem\"` or `format: \"der\"`"),
    };
    if let Some(kind) = opts.and_then(|o| crate::infer::written_prop(o, "type"))
        && !matches!(kind.as_str(), "spki" | "pkcs8")
    {
        return err(
            b.file,
            cx.span,
            format!(
                "`export` writes a public key as `spki` and a private one as `pkcs8`, \
                 not `{kind}`: the older encodings are per algorithm and this is not"
            ),
        );
    }
    let rv = b.rt_call(helper, vec![recv], cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty.clone(), cx.repr))
}
