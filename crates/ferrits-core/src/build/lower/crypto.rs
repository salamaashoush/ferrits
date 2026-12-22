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
        "ml-kem-768" => {
            args.push(Operand::Const(Const::Int(768)));
            "ts_keyobject_gen_mlkem"
        }
        "ml-kem-1024" => {
            args.push(Operand::Const(Const::Int(1024)));
            "ts_keyobject_gen_mlkem"
        }
        other => {
            return err(
                b.file,
                cx.span,
                format!(
                    "`generateKeyPairSync` builds `rsa`, `ec`, `ed25519`, `x25519`, `ml-kem-768` and `ml-kem-1024`, \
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

// ------------------------------------------------ SubtleCrypto.supports

const SUP_HAS_IV: i64 = 1 << 0;
const SUP_HAS_COUNTER: i64 = 1 << 1;
const SUP_HAS_SALT: i64 = 1 << 2;
const SUP_HAS_INFO: i64 = 1 << 3;
const SUP_HAS_PUBLIC: i64 = 1 << 4;
const SUP_HAS_LENGTH: i64 = 1 << 5;
const SUP_HAS_MOD_LEN: i64 = 1 << 6;
const SUP_HAS_TAG_LEN: i64 = 1 << 7;
const SUP_HAS_SALT_LEN: i64 = 1 << 8;
const SUP_HAS_ITERATIONS: i64 = 1 << 9;
const SUP_HAS_THIRD_LEN: i64 = 1 << 10;
const SUP_HAS_THIRD_ALG: i64 = 1 << 11;
const SUP_THIRD_HAS_LEN: i64 = 1 << 12;

const SUP_ABSENT: f64 = -1e300;

fn sup_str_const<'a>(b: &mut Builder<'a>, s: &str) -> Operand {
    let i = b.intern(s);
    Operand::Const(Const::Str(i))
}

fn sup_absent() -> Operand {
    Operand::Const(Const::F64(SUP_ABSENT.to_bits()))
}

fn sup_is_buffer_view_iface(b: &Builder<'_>, ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::Iface(shape)
            if ["buffer", "byteOffset", "byteLength"]
                .iter()
                .all(|name| b.a.shapes[*shape as usize].fields.iter().any(|f| f.name == *name))
    )
}

fn sup_is_buffer_source_ty(b: &Builder<'_>, ty: &Ty) -> bool {
    match ty.inner() {
        Ty::TypedArray(_) | Ty::ArrayBuffer | Ty::SharedArrayBuffer | Ty::DataView => true,
        Ty::Iface(_) => sup_is_buffer_view_iface(b, ty),
        _ => false,
    }
}

fn sup_add_flag<'a>(b: &mut Builder<'a>, flags: Operand, cond: Operand, bit: i64) -> Operand {
    match cond {
        Operand::Const(Const::Bool(false)) => flags,
        Operand::Const(Const::Bool(true)) => match flags {
            Operand::Const(Const::Int(v)) => Operand::Const(Const::Int(v | bit)),
            other => {
                let rv = RValue::Binary(BinOp::Add, other, Operand::Const(Const::Int(bit)));
                b.into_temp(rv, Ty::Num, Repr::Int)
            }
        },
        dyn_cond => {
            let out = b.temp(Ty::Num, Repr::Int);
            let (set_bb, skip_bb, join) = (b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: dyn_cond, then: set_bb, else_: skip_bb });
            b.start(set_bb);
            let added = RValue::Binary(BinOp::Add, flags.clone(), Operand::Const(Const::Int(bit)));
            b.emit(StmtKind::Assign(Place::Local(out), added));
            b.terminate(Term::Goto(join));
            b.start(skip_bb);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(flags)));
            b.terminate(Term::Goto(join));
            b.start(join);
            Operand::Copy(Place::Local(out))
        }
    }
}

fn sup_field<'a>(
    b: &mut Builder<'a>,
    alg_op: &Operand,
    alg_ty: &Ty,
    key: &str,
    span: Span,
) -> R<Option<(Operand, Ty)>> {
    if alg_ty.is_opt() {
        let inner = alg_ty.inner();
        if matches!(
            inner,
            Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::Num
                | Ty::NumSet(_)
                | Ty::Bool
                | Ty::BoolLit(_)
                | Ty::Undef
                | Ty::Null
                | Ty::Void
        ) {
            return Ok(None);
        }
        if let Ty::Shape(s) = inner
            && b.a.shapes[*s as usize].field(key).is_none()
            && crate::infer::shape_rest_slot(b.a, *s).is_none()
            && !b.a.widened.get(s).is_some_and(|ws| {
                ws.iter()
                    .any(|w| *w != *s && b.a.shapes[*w as usize].field(key).is_some())
            })
        {
            return Ok(None);
        }
        let out = b.temp(Ty::Unknown, Repr::F64);
        let is_nil = b.is_nullish(alg_op.clone(), alg_ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) =
            b.convert(RValue::Use(alg_op.clone()), alg_ty.clone(), Repr::F64, inner, Repr::F64);
        let unwrapped = b.into_temp(irv, it, ir);
        let val = match sup_field(b, &unwrapped, inner, key, span)? {
            Some((fv, ft)) => {
                let (urv, ut, ur) =
                    b.convert(RValue::Use(fv), ft, Repr::F64, &Ty::Unknown, Repr::F64);
                b.materialise(urv, ut, ur)
            }
            None => Operand::Const(Const::Undef),
        };
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(val)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Some((Operand::Copy(Place::Local(out)), Ty::Unknown)));
    }
    match alg_ty {
        Ty::Str
        | Ty::StrLit(_)
        | Ty::StrSet(_)
        | Ty::Num
        | Ty::NumSet(_)
        | Ty::Bool
        | Ty::BoolLit(_)
        | Ty::Undef
        | Ty::Null
        | Ty::Void => Ok(None),
        Ty::Shape(s) => {
            if let Some((_, field)) = b.a.shapes[*s as usize].field(key) {
                let fty = field.ty.clone();
                let (rv, got, r) = b.member_value(alg_op.clone(), alg_ty, key, &fty)?;
                let v = b.materialise(rv, got.clone(), r);
                return Ok(Some((v, got)));
            }
            let has_dynamic = crate::infer::shape_rest_slot(b.a, *s).is_some()
                || b.a.widened.get(s).is_some_and(|ws| {
                    ws.iter()
                        .any(|w| *w != *s && b.a.shapes[*w as usize].field(key).is_some())
                });
            if !has_dynamic {
                return Ok(None);
            }
            let getter = b.property_getter(alg_ty)?;
            let k = sup_str_const(b, key);
            let rv = b.user_call(
                getter,
                vec![alg_op.clone(), k, Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            );
            Ok(Some((b.into_temp(rv, Ty::Unknown, Repr::F64), Ty::Unknown)))
        }
        Ty::Iface(s) => {
            if let Some((_, field)) = b.a.shapes[*s as usize].field(key) {
                let fty = field.ty.clone();
                let (rv, got, r) = b.member_value(alg_op.clone(), alg_ty, key, &fty)?;
                let v = b.materialise(rv, got.clone(), r);
                return Ok(Some((v, got)));
            }
            let (rv, got, r) = b.view_property_get(alg_op.clone(), *s, key);
            Ok(Some((b.materialise(rv, got.clone(), r), got)))
        }
        Ty::Dict(v) => {
            let held = (**v).clone().opt();
            let k = sup_str_const(b, key);
            let rv = b.dict_get(alg_op.clone(), k, v, held.clone(), Repr::F64);
            Ok(Some((b.into_temp(rv, held.clone(), Repr::F64), held)))
        }
        Ty::Class(_) => {
            if let Some(fty) = b.a.data_member(alg_ty, key) {
                let (rv, got, r) = b.member_value(alg_op.clone(), alg_ty, key, &fty)?;
                let v = b.materialise(rv, got.clone(), r);
                return Ok(Some((v, got)));
            }
            let getter = b.property_getter(alg_ty)?;
            let k = sup_str_const(b, key);
            let rv = b.user_call(
                getter,
                vec![alg_op.clone(), k, Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            );
            Ok(Some((b.into_temp(rv, Ty::Unknown, Repr::F64), Ty::Unknown)))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let can_hold = match alg_ty {
                Ty::Sum(_) => b.a.tagged_members(alg_ty).is_some_and(|ms| {
                    ms.iter().any(|m| {
                        !matches!(
                            m.inner(),
                            Ty::Str
                                | Ty::StrLit(_)
                                | Ty::StrSet(_)
                                | Ty::Num
                                | Ty::NumSet(_)
                                | Ty::Bool
                                | Ty::BoolLit(_)
                                | Ty::Undef
                                | Ty::Null
                                | Ty::Void
                        )
                    })
                }),
                _ => true,
            };
            if !can_hold {
                return Ok(None);
            }
            let orig = alg_op.clone();
            let (rv, t, r) = b.dispatch_members(
                alg_op.clone(),
                alg_ty,
                Ty::Unknown,
                Repr::F64,
                span,
                |b, mval, mty| {
                    if mty == Ty::Described {
                        let (urv, ut, ur) = b.convert(
                            RValue::Use(orig.clone()),
                            alg_ty.clone(),
                            Repr::F64,
                            &Ty::Unknown,
                            Repr::F64,
                        );
                        let boxed = b.materialise(urv, ut, ur);
                        let getter = b.property_getter(&Ty::Unknown)?;
                        let k = sup_str_const(b, key);
                        let rv = b.user_call(
                            getter,
                            vec![boxed, k, Operand::Const(Const::Int(1))],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        return Ok((rv, Ty::Unknown, Repr::F64));
                    }
                    match sup_field(b, &mval, &mty, key, span)? {
                        Some((fv, ft)) => {
                            Ok(b.convert(RValue::Use(fv), ft, Repr::F64, &Ty::Unknown, Repr::F64))
                        }
                        None => Ok((
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Unknown,
                            Repr::F64,
                        )),
                    }
                },
            )?;
            Ok(Some((b.materialise(rv, t, r), Ty::Unknown)))
        }
        Ty::Unknown | Ty::Any => {
            let out = b.temp(Ty::Unknown, Repr::F64);
            let is_nil = b.is_nullish(alg_op.clone(), &Ty::Unknown);
            let (nil_bb, check_bb, read_bb, join) =
                (b.fresh(), b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: check_bb });
            b.start(nil_bb);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            b.terminate(Term::Goto(join));
            b.start(check_bb);
            if let Some((_, str_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Str) {
                let tag = b.into_temp(RValue::SumTag(alg_op.clone()), Ty::Num, Repr::Int);
                let is_str = b.into_temp(
                    RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(str_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                b.terminate(Term::If { cond: is_str, then: nil_bb, else_: read_bb });
            } else {
                b.terminate(Term::Goto(read_bb));
            }
            b.start(read_bb);
            let getter = b.property_getter(&Ty::Unknown)?;
            let k = sup_str_const(b, key);
            let rv = b.user_call(
                getter,
                vec![alg_op.clone(), k, Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            );
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Some((Operand::Copy(Place::Local(out)), Ty::Unknown)))
        }
        _ => Ok(None),
    }
}

fn sup_extract_str<'a>(b: &mut Builder<'a>, val: Operand, ty: &Ty, span: Span) -> R<Operand> {
    if ty.is_opt() {
        let out = b.temp(Ty::Str, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        let empty = sup_str_const(b, "");
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty)));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) =
            b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let s = sup_extract_str(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    match ty {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (rv, t, r) =
                b.convert(RValue::Use(val), ty.clone(), Repr::F64, &Ty::Str, Repr::F64);
            Ok(b.materialise(rv, t, r))
        }
        Ty::Undef | Ty::Null | Ty::Void => Ok(sup_str_const(b, "")),
        Ty::Unknown | Ty::Any => {
            let Some((_, str_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Str) else {
                return Ok(sup_str_const(b, ""));
            };
            let out = b.temp(Ty::Str, Repr::F64);
            let is_nil = b.is_nullish(val.clone(), &Ty::Unknown);
            let (check_bb, hit_bb, miss_bb, join) =
                (b.fresh(), b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_nil, then: miss_bb, else_: check_bb });
            b.start(check_bb);
            let tag = b.into_temp(RValue::SumTag(val.clone()), Ty::Num, Repr::Int);
            let is_str = b.into_temp(
                RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(str_tag)))),
                Ty::Bool,
                Repr::Int,
            );
            b.terminate(Term::If { cond: is_str, then: hit_bb, else_: miss_bb });
            b.start(hit_bb);
            let s = b.sum_get(&Ty::Unknown, &Ty::Str, val);
            b.emit(StmtKind::Assign(Place::Local(out), s));
            b.terminate(Term::Goto(join));
            b.start(miss_bb);
            let empty = sup_str_const(b, "");
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty)));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Operand::Copy(Place::Local(out)))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let (rv, t, r) =
                b.dispatch_members(val, ty, Ty::Str, Repr::F64, span, |b, mval, mty| {
                    let s = sup_extract_str(b, mval, &mty, span)?;
                    Ok((RValue::Use(s), Ty::Str, Repr::F64))
                })?;
            Ok(b.materialise(rv, t, r))
        }
        _ => Ok(sup_str_const(b, "")),
    }
}

fn sup_extract_name<'a>(b: &mut Builder<'a>, val: Operand, ty: &Ty, span: Span) -> R<Operand> {
    if ty.is_opt() {
        let out = b.temp(Ty::Str, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        let empty = sup_str_const(b, "");
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty)));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) =
            b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let s = sup_extract_name(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    match ty {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (rv, t, r) =
                b.convert(RValue::Use(val), ty.clone(), Repr::F64, &Ty::Str, Repr::F64);
            Ok(b.materialise(rv, t, r))
        }
        Ty::Undef | Ty::Null | Ty::Void => Ok(sup_str_const(b, "")),
        Ty::Shape(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Class(_) => {
            match sup_field(b, &val, ty, "name", span)? {
                Some((fv, ft)) => sup_extract_str(b, fv, &ft, span),
                None => Ok(sup_str_const(b, "")),
            }
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let orig = val.clone();
            let (rv, t, r) =
                b.dispatch_members(val, ty, Ty::Str, Repr::F64, span, |b, mval, mty| {
                    let s = if mty == Ty::Described {
                        let (urv, ut, ur) = b.convert(
                            RValue::Use(orig.clone()),
                            ty.clone(),
                            Repr::F64,
                            &Ty::Unknown,
                            Repr::F64,
                        );
                        let boxed = b.materialise(urv, ut, ur);
                        let getter = b.property_getter(&Ty::Unknown)?;
                        let name_k = sup_str_const(b, "name");
                        let got = b.user_call(
                            getter,
                            vec![boxed, name_k, Operand::Const(Const::Int(1))],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let got = b.into_temp(got, Ty::Unknown, Repr::F64);
                        sup_extract_str(b, got, &Ty::Unknown, span)?
                    } else {
                        sup_extract_name(b, mval, &mty, span)?
                    };
                    Ok((RValue::Use(s), Ty::Str, Repr::F64))
                })?;
            Ok(b.materialise(rv, t, r))
        }
        Ty::Unknown | Ty::Any => {
            let out = b.temp(Ty::Str, Repr::F64);
            let is_nil = b.is_nullish(val.clone(), &Ty::Unknown);
            let (nil_bb, check_bb, obj_bb, join) =
                (b.fresh(), b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: check_bb });
            b.start(nil_bb);
            let empty = sup_str_const(b, "");
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty)));
            b.terminate(Term::Goto(join));
            b.start(check_bb);
            if let Some((_, str_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Str) {
                let str_bb = b.fresh();
                let tag = b.into_temp(RValue::SumTag(val.clone()), Ty::Num, Repr::Int);
                let is_str = b.into_temp(
                    RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(str_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                b.terminate(Term::If { cond: is_str, then: str_bb, else_: obj_bb });
                b.start(str_bb);
                let s = b.sum_get(&Ty::Unknown, &Ty::Str, val.clone());
                b.emit(StmtKind::Assign(Place::Local(out), s));
                b.terminate(Term::Goto(join));
            } else {
                b.terminate(Term::Goto(obj_bb));
            }
            b.start(obj_bb);
            let getter = b.property_getter(&Ty::Unknown)?;
            let name_k = sup_str_const(b, "name");
            let got = b.user_call(
                getter,
                vec![val, name_k, Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            );
            let got = b.into_temp(got, Ty::Unknown, Repr::F64);
            let s = sup_extract_str(b, got, &Ty::Unknown, span)?;
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Operand::Copy(Place::Local(out)))
        }
        _ => Ok(sup_str_const(b, "")),
    }
}

/// Extract a numeric value (`f64`), returning `SUP_ABSENT` when absent/nullish
/// or non-numeric.
fn sup_extract_num<'a>(b: &mut Builder<'a>, val: Operand, ty: &Ty, span: Span) -> R<Operand> {
    if ty.is_opt() {
        let out = b.temp(Ty::Num, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(sup_absent())));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) =
            b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let n = sup_extract_num(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(n)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    if ty.is_num() {
        let (rv, t, r) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, &Ty::Num, Repr::F64);
        return Ok(b.materialise(rv, t, r));
    }
    match ty {
        Ty::Undef | Ty::Null | Ty::Void => Ok(sup_absent()),
        Ty::Unknown | Ty::Any => {
            let Some((_, num_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Num) else {
                return Ok(sup_absent());
            };
            let out = b.temp(Ty::Num, Repr::F64);
            let is_nil = b.is_nullish(val.clone(), &Ty::Unknown);
            let (check_bb, hit_bb, miss_bb, join) =
                (b.fresh(), b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_nil, then: miss_bb, else_: check_bb });
            b.start(check_bb);
            let tag = b.into_temp(RValue::SumTag(val.clone()), Ty::Num, Repr::Int);
            let is_num = b.into_temp(
                RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(num_tag)))),
                Ty::Bool,
                Repr::Int,
            );
            b.terminate(Term::If { cond: is_num, then: hit_bb, else_: miss_bb });
            b.start(hit_bb);
            let n = b.sum_get(&Ty::Unknown, &Ty::Num, val);
            b.emit(StmtKind::Assign(Place::Local(out), n));
            b.terminate(Term::Goto(join));
            b.start(miss_bb);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(sup_absent())));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Operand::Copy(Place::Local(out)))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let (rv, t, r) =
                b.dispatch_members(val, ty, Ty::Num, Repr::F64, span, |b, mval, mty| {
                    let n = sup_extract_num(b, mval, &mty, span)?;
                    Ok((RValue::Use(n), Ty::Num, Repr::F64))
                })?;
            Ok(b.materialise(rv, t, r))
        }
        _ => Ok(sup_absent()),
    }
}

fn sup_bytes_from_described<'a>(
    b: &mut Builder<'a>,
    val: &Operand,
    of: Option<&Ty>,
    span: Span,
) -> R<Operand> {
    let out_ty = Ty::TypedArray(crate::ty::Prim::U8).opt();
    let out = b.temp(out_ty, Repr::F64);
    let join = b.fresh();
    if let Some(of_ty) = of {
        let is_nil = b.is_nullish(val.clone(), of_ty);
        let (nil_bb, check_bb) = (b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: check_bb });
        b.start(nil_bb);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        b.terminate(Term::Goto(join));
        b.start(check_bb);
    }
    b.desc_switch(
        val,
        of,
        join,
        |b, ty| sup_is_buffer_source_ty(b, ty),
        |b, raw, ty| {
            let view = b.bytes_of_source(raw, ty, span)?;
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(view)));
            Ok(())
        },
    )?;
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

fn sup_extract_bytes<'a>(
    b: &mut Builder<'a>,
    val: Operand,
    ty: &Ty,
    span: Span,
) -> R<(Operand, bool)> {
    let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
    if ty.is_opt() {
        let out = b.temp(u8_opt, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) =
            b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let (v, _) = sup_extract_bytes(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok((Operand::Copy(Place::Local(out)), true));
    }
    match ty {
        Ty::Undef | Ty::Null | Ty::Void => Ok((Operand::Const(Const::Undef), true)),
        Ty::TypedArray(p) if p.size() == 1 => Ok((val, false)),
        Ty::ArrayBuffer | Ty::SharedArrayBuffer | Ty::TypedArray(_) | Ty::DataView => {
            Ok((b.bytes_of_source(val, ty, span)?, false))
        }
        Ty::Iface(_) if sup_is_buffer_view_iface(b, ty) => {
            Ok((b.bytes_of_source(val, ty, span)?, false))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let orig = val.clone();
            let (rv, t, r) =
                b.dispatch_members(val, ty, u8_opt.clone(), Repr::F64, span, |b, mval, mty| {
                    let v = if mty == Ty::Described {
                        sup_bytes_from_described(b, &orig, None, span)?
                    } else {
                        sup_extract_bytes(b, mval, &mty, span)?.0
                    };
                    Ok((RValue::Use(v), u8_opt.clone(), Repr::F64))
                })?;
            Ok((b.materialise(rv, t, r), true))
        }
        Ty::Unknown | Ty::Any => {
            Ok((sup_bytes_from_described(b, &val, Some(&Ty::Unknown), span)?, true))
        }
        _ => Ok((Operand::Const(Const::Undef), true)),
    }
}

fn sup_is_present_bytes<'a>(b: &mut Builder<'a>, val: &Operand, maybe_null: bool) -> Operand {
    if matches!(val, Operand::Const(Const::Undef)) {
        return Operand::Const(Const::Bool(false));
    }
    if !maybe_null {
        return Operand::Const(Const::Bool(true));
    }
    let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
    let is_nil = b.is_nullish(val.clone(), &u8_opt);
    b.into_temp(
        RValue::Binary(BinOp::Eq, is_nil, Operand::Const(Const::Bool(false))),
        Ty::Bool,
        Repr::Int,
    )
}

fn sup_is_cryptokey<'a>(b: &mut Builder<'a>, val: Operand, ty: &Ty, span: Span) -> R<Operand> {
    if ty.is_opt() {
        if ty.inner() == &Ty::CryptoKey {
            let is_nil = b.is_nullish(val, ty);
            return Ok(b.into_temp(
                RValue::Binary(BinOp::Eq, is_nil, Operand::Const(Const::Bool(false))),
                Ty::Bool,
                Repr::Int,
            ));
        }
        let out = b.temp(Ty::Bool, Repr::Int);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) =
            b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let ok = sup_is_cryptokey(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(ok)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    match ty {
        Ty::CryptoKey => Ok(Operand::Const(Const::Bool(true))),
        Ty::Sum(_) | Ty::Union(_) => {
            let (rv, t, r) =
                b.dispatch_members(val, ty, Ty::Bool, Repr::Int, span, |b, mval, mty| {
                    let ok = if mty == Ty::CryptoKey {
                        Operand::Const(Const::Bool(true))
                    } else if mty == Ty::Described {
                        Operand::Const(Const::Bool(false))
                    } else {
                        sup_is_cryptokey(b, mval, &mty, span)?
                    };
                    Ok((RValue::Use(ok), Ty::Bool, Repr::Int))
                })?;
            Ok(b.materialise(rv, t, r))
        }
        Ty::Unknown | Ty::Any => {
            let out = b.temp(Ty::Bool, Repr::Int);
            let join = b.fresh();
            let is_nil = b.is_nullish(val.clone(), &Ty::Unknown);
            let (nil_bb, check_bb) = (b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: check_bb });
            b.start(nil_bb);
            b.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Bool(false))),
            ));
            b.terminate(Term::Goto(join));
            b.start(check_bb);
            b.desc_switch(
                &val,
                Some(&Ty::Unknown),
                join,
                |_, t| t.inner() == &Ty::CryptoKey,
                |b, _, _| {
                    b.emit(StmtKind::Assign(
                        Place::Local(out),
                        RValue::Use(Operand::Const(Const::Bool(true))),
                    ));
                    Ok(())
                },
            )?;
            b.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Bool(false))),
            ));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Operand::Copy(Place::Local(out)))
        }
        _ => Ok(Operand::Const(Const::Bool(false))),
    }
}

/// `SubtleCrypto.supports(operation, algorithm, lengthOrAdditionalAlgorithm?)`.
pub fn subtle_supports<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let (Some(p0), Some(p1)) = (cx.at(0), cx.at(1)) else {
        return err(
            b.file,
            cx.span,
            "`SubtleCrypto.supports` takes an operation and an algorithm",
        );
    };
    let op = b.passed_as(p0, &Ty::Str, Repr::F64)?;
    let (alg_val, alg_ty, _) = b.passed(p1)?;
    let span = cx.span;

    let alg_name = sup_extract_name(b, alg_val.clone(), &alg_ty, span)?;
    let hash_name = match sup_field(b, &alg_val, &alg_ty, "hash", span)? {
        Some((fv, ft)) => sup_extract_name(b, fv, &ft, span)?,
        None => sup_str_const(b, ""),
    };
    let curve_name = match sup_field(b, &alg_val, &alg_ty, "namedCurve", span)? {
        Some((fv, ft)) => sup_extract_str(b, fv, &ft, span)?,
        None => sup_str_const(b, ""),
    };

    let mut flags = Operand::Const(Const::Int(0));

    let alg_length = match sup_field(b, &alg_val, &alg_ty, "length", span)? {
        Some((fv, ft)) if !matches!(ft, Ty::Undef | Ty::Null | Ty::Void) => {
            flags = sup_add_flag(b, flags, Operand::Const(Const::Bool(true)), SUP_HAS_LENGTH);
            sup_extract_num(b, fv, &ft, span)?
        }
        _ => sup_absent(),
    };
    let alg_mod_len = match sup_field(b, &alg_val, &alg_ty, "modulusLength", span)? {
        Some((fv, ft)) if !matches!(ft, Ty::Undef | Ty::Null | Ty::Void) => {
            flags = sup_add_flag(b, flags, Operand::Const(Const::Bool(true)), SUP_HAS_MOD_LEN);
            sup_extract_num(b, fv, &ft, span)?
        }
        _ => sup_absent(),
    };

    // `tagLength` (AES-GCM), `saltLength` (RSA-PSS), `iterations` (PBKDF2)
    // belong to mutually exclusive algorithm families; `flags` records which
    // property populated `alg_aux`.
    let mut alg_aux = sup_absent();
    for (field_name, bit) in [
        ("tagLength", SUP_HAS_TAG_LEN),
        ("saltLength", SUP_HAS_SALT_LEN),
        ("iterations", SUP_HAS_ITERATIONS),
    ] {
        if let Some((fv, ft)) = sup_field(b, &alg_val, &alg_ty, field_name, span)?
            && !matches!(ft, Ty::Undef | Ty::Null | Ty::Void)
        {
            flags = sup_add_flag(b, flags, Operand::Const(Const::Bool(true)), bit);
            alg_aux = sup_extract_num(b, fv, &ft, span)?;
        }
    }

    let mut iv_or_counter = Operand::Const(Const::Undef);
    if let Some((fv, ft)) = sup_field(b, &alg_val, &alg_ty, "iv", span)? {
        let (bytes, maybe_null) = sup_extract_bytes(b, fv, &ft, span)?;
        let present = sup_is_present_bytes(b, &bytes, maybe_null);
        flags = sup_add_flag(b, flags, present, SUP_HAS_IV);
        iv_or_counter = bytes;
    }
    if let Some((fv, ft)) = sup_field(b, &alg_val, &alg_ty, "counter", span)? {
        let (bytes, maybe_null) = sup_extract_bytes(b, fv, &ft, span)?;
        let present = sup_is_present_bytes(b, &bytes, maybe_null);
        flags = sup_add_flag(b, flags, present, SUP_HAS_COUNTER);
        iv_or_counter = bytes;
    }

    if let Some((fv, ft)) = sup_field(b, &alg_val, &alg_ty, "salt", span)? {
        let (bytes, maybe_null) = sup_extract_bytes(b, fv, &ft, span)?;
        let present = sup_is_present_bytes(b, &bytes, maybe_null);
        flags = sup_add_flag(b, flags, present, SUP_HAS_SALT);
    }
    if let Some((fv, ft)) = sup_field(b, &alg_val, &alg_ty, "info", span)? {
        let (bytes, maybe_null) = sup_extract_bytes(b, fv, &ft, span)?;
        let present = sup_is_present_bytes(b, &bytes, maybe_null);
        flags = sup_add_flag(b, flags, present, SUP_HAS_INFO);
    }
    if let Some((fv, ft)) = sup_field(b, &alg_val, &alg_ty, "public", span)? {
        let ok = sup_is_cryptokey(b, fv, &ft, span)?;
        flags = sup_add_flag(b, flags, ok, SUP_HAS_PUBLIC);
    }

    let pub_exp = match sup_field(b, &alg_val, &alg_ty, "publicExponent", span)? {
        Some((fv, ft)) => sup_extract_bytes(b, fv, &ft, span)?.0,
        None => Operand::Const(Const::Undef),
    };

    // 3rd argument: either a numeric `length` (for `deriveBits`) or a
    // `derivedKeyAlgorithm` (for `deriveKey`).
    let mut third_name = sup_str_const(b, "");
    let mut third_hash = sup_str_const(b, "");
    let mut third_num = sup_absent();
    if let Some(p2) = cx.at(2) {
        let (tval, tty, _) = b.passed(p2)?;
        if matches!(tty, Ty::Undef | Ty::Null | Ty::Void) {
            // omitted / null / undefined
        } else if tty.is_num() || (tty.is_opt() && tty.inner().is_num()) {
            flags = sup_add_flag(b, flags, Operand::Const(Const::Bool(true)), SUP_HAS_THIRD_LEN);
            third_num = sup_extract_num(b, tval, &tty, span)?;
        } else if matches!(
            tty.inner(),
            Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::Shape(_)
                | Ty::Iface(_)
                | Ty::Dict(_)
                | Ty::Class(_)
        ) {
            flags = sup_add_flag(b, flags, Operand::Const(Const::Bool(true)), SUP_HAS_THIRD_ALG);
            third_name = sup_extract_name(b, tval.clone(), &tty, span)?;
            if let Some((fv, ft)) = sup_field(b, &tval, &tty, "hash", span)? {
                third_hash = sup_extract_name(b, fv, &ft, span)?;
            }
            if let Some((fv, ft)) = sup_field(b, &tval, &tty, "length", span)?
                && !matches!(ft, Ty::Undef | Ty::Null | Ty::Void)
            {
                flags =
                    sup_add_flag(b, flags, Operand::Const(Const::Bool(true)), SUP_THIRD_HAS_LEN);
                third_num = sup_extract_num(b, fv, &ft, span)?;
            }
        } else {
            // Dynamic union / `unknown`: could be either a numeric length or an
            // algorithm object/string.
            let num_val = sup_extract_num(b, tval.clone(), &tty, span)?;
            let is_num = b.into_temp(
                RValue::Binary(BinOp::Ne, num_val.clone(), sup_absent()),
                Ty::Bool,
                Repr::Int,
            );
            let is_not_num = b.into_temp(
                RValue::Binary(BinOp::Eq, is_num.clone(), Operand::Const(Const::Bool(false))),
                Ty::Bool,
                Repr::Int,
            );
            flags = sup_add_flag(b, flags, is_num, SUP_HAS_THIRD_LEN);
            flags = sup_add_flag(b, flags, is_not_num.clone(), SUP_HAS_THIRD_ALG);
            third_name = sup_extract_name(b, tval.clone(), &tty, span)?;
            if let Some((fv, ft)) = sup_field(b, &tval, &tty, "hash", span)? {
                third_hash = sup_extract_name(b, fv, &ft, span)?;
            }
            let obj_len = match sup_field(b, &tval, &tty, "length", span)? {
                Some((fv, ft)) => sup_extract_num(b, fv, &ft, span)?,
                None => sup_absent(),
            };
            let has_obj_len = b.into_temp(
                RValue::Binary(BinOp::Ne, obj_len.clone(), sup_absent()),
                Ty::Bool,
                Repr::Int,
            );
            flags = sup_add_flag(b, flags, has_obj_len, SUP_THIRD_HAS_LEN);
            let chosen = b.temp(Ty::Num, Repr::F64);
            let (alg_bb, len_bb, join) = (b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_not_num, then: alg_bb, else_: len_bb });
            b.start(alg_bb);
            b.emit(StmtKind::Assign(Place::Local(chosen), RValue::Use(obj_len)));
            b.terminate(Term::Goto(join));
            b.start(len_bb);
            b.emit(StmtKind::Assign(Place::Local(chosen), RValue::Use(num_val)));
            b.terminate(Term::Goto(join));
            b.start(join);
            third_num = Operand::Copy(Place::Local(chosen));
        }
    }

    let rv = b.rt_call(
        "ts_subtle_supports",
        vec![
            op,
            alg_name,
            hash_name,
            curve_name,
            alg_length,
            alg_mod_len,
            alg_aux,
            iv_or_counter,
            pub_exp,
            flags,
            third_name,
            third_hash,
            third_num,
        ],
        Ty::Bool,
        Repr::Int,
    );
    Ok((rv, Ty::Bool, Repr::Int))
}
