//! `node:crypto`'s streaming half, and the reduction that keeps the chain most
//! code writes from allocating a context at all.

use super::super::*;
use super::Cx;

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
                (crate::api::normalise(module) == Some("crypto")).then_some(member.as_str())
            }
            Expression::StaticMemberExpression(m) => {
                (self.surface_target(&m.object) == Some("crypto"))
                    .then_some(m.property.name.as_str())
            }
            _ => None,
        }
    }
}
