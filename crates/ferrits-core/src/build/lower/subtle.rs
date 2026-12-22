//! `crypto.subtle`, with zero-overhead static specialization for literal
//! algorithms and runtime dispatch for dynamic `SubtleCrypto` callers.
//!
//! WebCrypto spells an algorithm as a string or as an object whose fields
//! depend on which algorithm it is: `{ name: "AES-GCM", iv }`,
//! `{ name: "PBKDF2", salt, iterations, hash }`, `{ name: "ECDSA", hash }`.
//!
//! When the algorithm is written out as a literal at the call site, we read
//! its name at compile time and emit a direct call to the single runtime
//! helper for that algorithm family so unrelated crypto families are never
//! linked. When the algorithm arrives dynamically (a variable, parameter, or
//! `Passed::Held` through a `SubtleCrypto` interface), we extract its fields
//! at runtime and switch on `ts_subtle_alg_of(name)`.

use std::sync::Arc;
use super::super::*;
use super::{Args, Passed};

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

/// Try to read a statically written algorithm at `at`: a string literal or an
/// object literal with static property names and a static string `name`.
/// Returns `None` when the algorithm is dynamic and must be dispatched at run
/// time.
fn try_read_alg<'a>(b: &Builder<'a>, cx: &Args<'a>, at: usize) -> Option<Alg<'a>> {
    let Passed::Written(e) = cx.at(at)? else { return None };
    match crate::infer::settled(b.sem(), e).without_parentheses() {
        Expression::StringLiteral(s) => {
            Some(Alg { name: s.value.as_str().to_string(), props: Vec::new() })
        }
        Expression::ObjectExpression(o) => {
            let mut name = None;
            let mut props = Vec::new();
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return None;
                };
                let key = p.key.static_name()?;
                if key == "name" {
                    let Expression::StringLiteral(s) =
                        crate::infer::settled(b.sem(), &p.value).without_parentheses()
                    else {
                        return None;
                    };
                    name = Some(s.value.as_str().to_string());
                    continue;
                }
                props.push((key.to_string(), &p.value));
            }
            Some(Alg { name: name?, props })
        }
        _ => None,
    }
}

/// Every property a statically written algorithm carried has to be one this
/// reads. A name that is not in `known` is an error saying so, which is what
/// stops an option being accepted and then dropped.
fn only<'a>(b: &Builder<'a>, cx: &Args<'a>, alg: &Alg<'a>, known: &[&str]) -> R<()> {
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

fn reject<'a>(b: &mut Builder<'a>, msg: &str, out: Ty) -> RValue {
    let s = str_const(b, msg);
    b.rt_call("ts_subtle_reject", vec![s], out, Repr::F64)
}

fn alg_kind<'a>(b: &mut Builder<'a>, name: &Operand) -> Operand {
    let rv = b.rt_call("ts_subtle_alg_of", vec![name.clone()], Ty::Num, Repr::Int);
    b.into_temp(rv, Ty::Num, Repr::Int)
}

/// A string (or `{ name: string }`) option from a statically written algorithm,
/// or the empty string where it named none.
fn opt_name<'a>(b: &mut Builder<'a>, alg: &Alg<'a>, key: &str) -> R<Operand> {
    let Some(e) = alg.get(key) else { return Ok(str_const(b, "")) };
    match crate::infer::settled(b.sem(), e).without_parentheses() {
        Expression::StringLiteral(s) => Ok(str_const(b, s.value.as_str())),
        Expression::ObjectExpression(o) => {
            for p in &o.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = p
                    && p.key.static_name().as_deref() == Some("name")
                    && let Expression::StringLiteral(s) =
                        crate::infer::settled(b.sem(), &p.value).without_parentheses()
                {
                    return Ok(str_const(b, s.value.as_str()));
                }
            }
            let (rv, t, r) = b.expr(e)?;
            let v = b.materialise(rv, t.clone(), r);
            extract_name_from_value(b, v, &t, e.span())
        }
        _ => {
            let (rv, t, r) = b.expr(e)?;
            let v = b.materialise(rv, t.clone(), r);
            extract_name_from_value(b, v, &t, e.span())
        }
    }
}

/// The bytes an option names, or the null pointer where it named none.
fn opt_bytes<'a>(b: &mut Builder<'a>, alg: &Alg<'a>, key: &str) -> R<Operand> {
    let Some(e) = alg.get(key) else { return Ok(Operand::Const(Const::Undef)) };
    byte_source_expr(b, e, key)
}

/// A number an option names, or zero where it named none. Zero is what every
/// one of these reads as "the default", which each algorithm's own entry in
/// `runtime/subtle.c` decides.
fn opt_num<'a>(b: &mut Builder<'a>, alg: &Alg<'a>, key: &str) -> R<Operand> {
    let Some(e) = alg.get(key) else { return Ok(Operand::Const(Const::F64(0f64.to_bits()))) };
    let (rv, t, r) = b.expr(e)?;
    let v = b.materialise(rv, t.clone(), r);
    extract_num_from_value(b, v, &t, 0.0, e.span())
}

fn arg_as<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize, want: &Ty) -> R<Operand> {
    let Some(p) = cx.at(at) else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes more arguments than this", cx.name()),
        );
    };
    b.passed_as(p, want, Repr::F64)
}

fn is_buffer_view_iface(b: &Builder<'_>, ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::Iface(shape)
            if ["buffer", "byteOffset", "byteLength"]
                .iter()
                .all(|name| b.a.shapes[*shape as usize].fields.iter().any(|f| f.name == *name))
    )
}

fn is_buffer_source_ty(b: &Builder<'_>, ty: &Ty) -> bool {
    match ty.inner() {
        Ty::TypedArray(_) | Ty::ArrayBuffer | Ty::SharedArrayBuffer | Ty::DataView => true,
        Ty::Iface(_) => is_buffer_view_iface(b, ty),
        _ => false,
    }
}

/// Extract a byte view (`TsArray*` or `NULL`) from a `Described` / `Unknown`
/// tagged value by switching on its described type id.
fn opt_bytes_from_described<'a>(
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
        |b, ty| is_buffer_source_ty(b, ty),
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

/// Extract a `Uint8Array` view (`TsArray*`) from a runtime value of any type,
/// answering `(operand, maybe_null)`. Non-buffer values (including `undefined`,
/// `null`, or a `JsonWebKey` object) answer `Const::Undef` (`NULL`) with
/// `maybe_null == true`.
fn opt_bytes_from_value<'a>(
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
        let (irv, it, ir) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let (v, _) = opt_bytes_from_value(b, inner, ty.inner(), span)?;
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
        Ty::Iface(_) if is_buffer_view_iface(b, ty) => {
            Ok((b.bytes_of_source(val, ty, span)?, false))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let all_bytes = match ty {
                Ty::Sum(_) => b
                    .a
                    .tagged_members(ty)
                    .is_some_and(|ms| !ms.is_empty() && ms.iter().all(|m| is_buffer_source_ty(b, m))),
                _ => false,
            };
            let out_ty = if all_bytes {
                Ty::TypedArray(crate::ty::Prim::U8)
            } else {
                u8_opt
            };
            let orig = val.clone();
            let (rv, t, r) = b.dispatch_members(val, ty, out_ty.clone(), Repr::F64, span, |b, mval, mty| {
                let v = if mty == Ty::Described {
                    opt_bytes_from_described(b, &orig, None, span)?
                } else {
                    opt_bytes_from_value(b, mval, &mty, span)?.0
                };
                Ok((RValue::Use(v), out_ty.clone(), Repr::F64))
            })?;
            Ok((b.materialise(rv, t, r), !all_bytes))
        }
        Ty::Unknown | Ty::Any => {
            Ok((opt_bytes_from_described(b, &val, Some(&Ty::Unknown), span)?, true))
        }
        _ => Ok((Operand::Const(Const::Undef), true)),
    }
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
fn byte_source_expr<'a>(b: &mut Builder<'a>, e: &'a Expression<'a>, what: &str) -> R<Operand> {
    let t = b.node_ty(e.node_id());
    // `data as BufferSource` names the union the standard takes and changes
    // nothing of what `data` is, so the bytes are read off the value written
    // under the assertion.
    if let (Ty::Sum(_), Expression::TSAsExpression(asserted)) = (t.inner(), e.without_parentheses()) {
        let under = b.node_ty(asserted.expression.node_id());
        if matches!(under.inner(), Ty::ArrayBuffer)
            || matches!(under.inner(), Ty::TypedArray(p) if p.size() == 1)
        {
            return byte_source_expr(b, &asserted.expression, what);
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
        Ty::SharedArrayBuffer
        | Ty::TypedArray(_)
        | Ty::DataView
        | Ty::Sum(_)
        | Ty::Union(_)
        | Ty::Unknown
        | Ty::Any
        | Ty::Undef
        | Ty::Null => {
            let (rv, t, r) = b.expr(e)?;
            let held = b.materialise(rv, t.clone(), r);
            Ok(opt_bytes_from_value(b, held, &t, e.span())?.0)
        }
        Ty::Iface(_) if is_buffer_view_iface(b, &t) => {
            let (rv, t, r) = b.expr(e)?;
            let held = b.materialise(rv, t.clone(), r);
            Ok(opt_bytes_from_value(b, held, &t, e.span())?.0)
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

fn bytes_arg<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<Operand> {
    let Some(p) = cx.at(at) else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes more arguments than this", cx.name()),
        );
    };
    match p {
        Passed::Written(e) => byte_source_expr(b, e, cx.name()),
        Passed::Held(..) => {
            let (val, ty, _) = b.passed(p)?;
            Ok(opt_bytes_from_value(b, val, &ty, cx.span)?.0)
        }
    }
}

/// Like `bytes_arg`, but also accepts `JsonWebKey` / union-with-JWK (as
/// `importKey` does) and returns `(operand, maybe_null)`.
fn opt_bytes_arg<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<(Operand, bool)> {
    let Some(p) = cx.at(at) else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes more arguments than this", cx.name()),
        );
    };
    if let Passed::Written(e) = p {
        let t = b.node_ty(e.node_id());
        if let (Ty::Sum(_), Expression::TSAsExpression(asserted)) =
            (t.inner(), e.without_parentheses())
        {
            let under = b.node_ty(asserted.expression.node_id());
            if matches!(under.inner(), Ty::ArrayBuffer)
                || matches!(under.inner(), Ty::TypedArray(p) if p.size() == 1)
            {
                let v = byte_source_expr(b, &asserted.expression, cx.name())?;
                return Ok((v, false));
            }
        }
    }
    let (val, ty, _) = b.passed(p)?;
    opt_bytes_from_value(b, val, &ty, cx.span)
}

fn key<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<Operand> {
    arg_as(b, cx, at, &Ty::CryptoKey)
}

fn flag<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<Operand> {
    let Some(p) = cx.at(at) else {
        return Ok(Operand::Const(Const::Bool(false)));
    };
    b.passed_as(p, &Ty::Bool, Repr::Int)
}

/// The usage list a call wrote, as one comma-separated string.
///
/// The runtime does not act on it: what an operation may be handed is checked
/// against the key's algorithm, which is a stronger statement than the list.
/// It is carried so `key.usages` can answer, and joined here rather than
/// walked there because the runtime would otherwise build a container for a
/// value a program reads once.
fn usages<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<Operand> {
    let Some(p) = cx.at(at) else {
        return Ok(str_const(b, ""));
    };
    let ty = b.passed_ty(p);
    if matches!(ty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
        let _ = b.passed(p)?;
        return Ok(str_const(b, ""));
    }
    let want = Ty::Array(Arc::new(Ty::Str));
    let list = b.passed_as(p, &want, Repr::F64)?;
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

/// Which of the three formats a name is, as the number the runtime switches
/// on (`FMT_RAW = 0`, `FMT_SPKI = 1`, `FMT_PKCS8 = 2`, or `-1` for unknown).
/// Returns `(format_f64_operand, static_known_f64)`.
fn format_of<'a>(b: &mut Builder<'a>, cx: &Args<'a>) -> R<(Operand, Option<f64>)> {
    let Some(p) = cx.at(0) else {
        return err(b.file, cx.span, format!("`{}` needs a format", cx.name()));
    };
    if let Passed::Written(e) = p
        && let Expression::StringLiteral(s) = crate::infer::settled(b.sem(), e).without_parentheses()
    {
        let n: f64 = match s.value.as_str() {
            "raw" => 0.0,
            "spki" => 1.0,
            "pkcs8" => 2.0,
            "raw-public" => 3.0,
            "raw-seed" => 4.0,
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`{other}` is not a key format built here: raw, spki, pkcs8, raw-public and raw-seed are"
                    ),
                );
            }
        };
        return Ok((Operand::Const(Const::F64(n.to_bits())), Some(n)));
    }
    let fmt_str = b.passed_as(p, &Ty::Str, Repr::F64)?;
    let rv = b.rt_call("ts_subtle_format_of", vec![fmt_str], Ty::Num, Repr::F64);
    Ok((b.into_temp(rv, Ty::Num, Repr::F64), None))
}

fn promise(inner: Ty) -> Ty {
    Ty::Promise(Arc::new(inner))
}

fn buffer() -> Ty {
    promise(Ty::ArrayBuffer)
}

// ------------------------------------------------ dynamic algorithm extraction

/// Read an optional property `key` off an already-evaluated algorithm value
/// (`Shape`, `Iface`, `Dict`, `Class`, `Sum`, `Union`, `Unknown`, or `Opt`).
/// Returns `Ok(None)` when the type statically cannot hold `key`.
fn dyn_alg_field<'a>(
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
        let val = match dyn_alg_field(b, &unwrapped, inner, key, span)? {
            Some((fv, ft)) => {
                let (urv, ut, ur) = b.convert(RValue::Use(fv), ft, Repr::F64, &Ty::Unknown, Repr::F64);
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
            let k = str_const(b, key);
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
            // An interface such as `Algorithm { name: string }` may stand over
            // a wider concrete params object (`AesGcmParams`, `HmacImportParams`,
            // etc.), so ask the witness for the property dynamically.
            let (rv, got, r) = b.view_property_get(alg_op.clone(), *s, key);
            Ok(Some((b.materialise(rv, got.clone(), r), got)))
        }
        Ty::Dict(v) => {
            let held = (**v).clone().opt();
            let k = str_const(b, key);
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
            let k = str_const(b, key);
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
                        let (urv, ut, ur) =
                            b.convert(RValue::Use(orig.clone()), alg_ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                        let boxed = b.materialise(urv, ut, ur);
                        let getter = b.property_getter(&Ty::Unknown)?;
                        let k = str_const(b, key);
                        let rv = b.user_call(
                            getter,
                            vec![boxed, k, Operand::Const(Const::Int(1))],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        return Ok((rv, Ty::Unknown, Repr::F64));
                    }
                    match dyn_alg_field(b, &mval, &mty, key, span)? {
                        Some((fv, ft)) => Ok(b.convert(RValue::Use(fv), ft, Repr::F64, &Ty::Unknown, Repr::F64)),
                        None => Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Unknown, Repr::F64)),
                    }
                },
            )?;
            Ok(Some((b.materialise(rv, t, r), Ty::Unknown)))
        }
        Ty::Unknown | Ty::Any => {
            let out = b.temp(Ty::Unknown, Repr::F64);
            let is_nil = b.is_nullish(alg_op.clone(), &Ty::Unknown);
            let (nil_bb, check_bb, read_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: check_bb });
            b.start(nil_bb);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            b.terminate(Term::Goto(join));
            b.start(check_bb);
            // A string algorithm (e.g. `"AES-GCM"`) has `.length`, which is not
            // an algorithm `length` option; skip string values when reading
            // object properties.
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
            let k = str_const(b, key);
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

/// Extract a string (`TsString*`), or `""` when absent or non-string.
fn extract_str_from_value<'a>(
    b: &mut Builder<'a>,
    val: Operand,
    ty: &Ty,
    span: Span,
) -> R<Operand> {
    if ty.is_opt() {
        let out = b.temp(Ty::Str, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        let empty = str_const(b, "");
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty)));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let s = extract_str_from_value(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    match ty {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (rv, t, r) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, &Ty::Str, Repr::F64);
            Ok(b.materialise(rv, t, r))
        }
        Ty::Undef | Ty::Null | Ty::Void => Ok(str_const(b, "")),
        Ty::Unknown | Ty::Any => {
            let Some((_, str_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Str) else {
                return Ok(str_const(b, ""));
            };
            let out = b.temp(Ty::Str, Repr::F64);
            let is_nil = b.is_nullish(val.clone(), &Ty::Unknown);
            let (check_bb, hit_bb, miss_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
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
            let empty = str_const(b, "");
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty)));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Operand::Copy(Place::Local(out)))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let (rv, t, r) = b.dispatch_members(val, ty, Ty::Str, Repr::F64, span, |b, mval, mty| {
                let s = extract_str_from_value(b, mval, &mty, span)?;
                Ok((RValue::Use(s), Ty::Str, Repr::F64))
            })?;
            Ok(b.materialise(rv, t, r))
        }
        _ => Ok(str_const(b, "")),
    }
}

/// Extract an algorithm/hash name (`TsString*`) from either a string or an
/// object carrying `.name` (`string | { name: string }`), or `""` if absent.
fn extract_name_from_value<'a>(
    b: &mut Builder<'a>,
    val: Operand,
    ty: &Ty,
    span: Span,
) -> R<Operand> {
    if ty.is_opt() {
        let out = b.temp(Ty::Str, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        let empty = str_const(b, "");
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty)));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let s = extract_name_from_value(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    match ty {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (rv, t, r) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, &Ty::Str, Repr::F64);
            Ok(b.materialise(rv, t, r))
        }
        Ty::Undef | Ty::Null | Ty::Void => Ok(str_const(b, "")),
        Ty::Shape(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Class(_) => {
            match dyn_alg_field(b, &val, ty, "name", span)? {
                Some((fv, ft)) => extract_str_from_value(b, fv, &ft, span),
                None => Ok(str_const(b, "")),
            }
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let orig = val.clone();
            let (rv, t, r) = b.dispatch_members(val, ty, Ty::Str, Repr::F64, span, |b, mval, mty| {
                let s = if mty == Ty::Described {
                    let (urv, ut, ur) =
                        b.convert(RValue::Use(orig.clone()), ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                    let boxed = b.materialise(urv, ut, ur);
                    let getter = b.property_getter(&Ty::Unknown)?;
                    let name_k = str_const(b, "name");
                    let got = b.user_call(
                        getter,
                        vec![boxed, name_k, Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let got = b.into_temp(got, Ty::Unknown, Repr::F64);
                    extract_str_from_value(b, got, &Ty::Unknown, span)?
                } else {
                    extract_name_from_value(b, mval, &mty, span)?
                };
                Ok((RValue::Use(s), Ty::Str, Repr::F64))
            })?;
            Ok(b.materialise(rv, t, r))
        }
        Ty::Unknown | Ty::Any => {
            let out = b.temp(Ty::Str, Repr::F64);
            let is_nil = b.is_nullish(val.clone(), &Ty::Unknown);
            let (nil_bb, check_bb, obj_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: check_bb });
            b.start(nil_bb);
            let empty = str_const(b, "");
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
            let name_k = str_const(b, "name");
            let got = b.user_call(
                getter,
                vec![val, name_k, Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            );
            let got = b.into_temp(got, Ty::Unknown, Repr::F64);
            let s = extract_str_from_value(b, got, &Ty::Unknown, span)?;
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Operand::Copy(Place::Local(out)))
        }
        _ => Ok(str_const(b, "")),
    }
}

/// Extract a `double` (`Ty::Num, Repr::F64`), or `default` when absent or
/// non-numeric.
fn extract_num_from_value<'a>(
    b: &mut Builder<'a>,
    val: Operand,
    ty: &Ty,
    default: f64,
    span: Span,
) -> R<Operand> {
    let def_op = Operand::Const(Const::F64(default.to_bits()));
    if ty.is_opt() {
        let out = b.temp(Ty::Num, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(def_op)));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let n = extract_num_from_value(b, inner, ty.inner(), default, span)?;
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
        Ty::Undef | Ty::Null | Ty::Void => Ok(def_op),
        Ty::Unknown | Ty::Any => {
            let Some((_, num_tag)) = b.a.slot_of(&Ty::Unknown, &Ty::Num) else {
                return Ok(def_op);
            };
            let out = b.temp(Ty::Num, Repr::F64);
            let is_nil = b.is_nullish(val.clone(), &Ty::Unknown);
            let (check_bb, hit_bb, miss_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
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
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(def_op)));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok(Operand::Copy(Place::Local(out)))
        }
        Ty::Sum(_) | Ty::Union(_) => {
            let (rv, t, r) = b.dispatch_members(val, ty, Ty::Num, Repr::F64, span, |b, mval, mty| {
                let n = extract_num_from_value(b, mval, &mty, default, span)?;
                Ok((RValue::Use(n), Ty::Num, Repr::F64))
            })?;
            Ok(b.materialise(rv, t, r))
        }
        _ => Ok(def_op),
    }
}

/// Extract an optional `CryptoKey` (`TsCryptoKey*` or `NULL`) from a value.
fn extract_key_from_described<'a>(
    b: &mut Builder<'a>,
    val: &Operand,
    of: Option<&Ty>,
) -> R<Operand> {
    let out_ty = Ty::CryptoKey.opt();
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
        |_, ty| *ty == Ty::CryptoKey,
        |b, raw, _| {
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(raw)));
            Ok(())
        },
    )?;
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

fn extract_key_from_value<'a>(
    b: &mut Builder<'a>,
    val: Operand,
    ty: &Ty,
    span: Span,
) -> R<Operand> {
    let key_opt = Ty::CryptoKey.opt();
    if ty.is_opt() {
        let out = b.temp(key_opt, Repr::F64);
        let is_nil = b.is_nullish(val.clone(), ty);
        let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
        b.start(nil_bb);
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        b.terminate(Term::Goto(join));
        b.start(present_bb);
        let (irv, it, ir) = b.convert(RValue::Use(val), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
        let inner = b.materialise(irv, it, ir);
        let k = extract_key_from_value(b, inner, ty.inner(), span)?;
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(k)));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    match ty {
        Ty::CryptoKey => Ok(val),
        Ty::Undef | Ty::Null | Ty::Void => Ok(Operand::Const(Const::Undef)),
        Ty::Sum(_) | Ty::Union(_) => {
            let orig = val.clone();
            let (rv, t, r) = b.dispatch_members(val, ty, key_opt.clone(), Repr::F64, span, |b, mval, mty| {
                let k = if mty == Ty::Described {
                    extract_key_from_described(b, &orig, None)?
                } else {
                    extract_key_from_value(b, mval, &mty, span)?
                };
                Ok((RValue::Use(k), key_opt.clone(), Repr::F64))
            })?;
            Ok(b.materialise(rv, t, r))
        }
        Ty::Unknown | Ty::Any => extract_key_from_described(b, &val, Some(&Ty::Unknown)),
        _ => Ok(Operand::Const(Const::Undef)),
    }
}

/// An algorithm argument evaluated once at runtime, with its extracted name.
struct DynAlg {
    val: Operand,
    ty: Ty,
    name: Operand,
}

impl DynAlg {
    fn open<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<Self> {
        let Some(p) = cx.at(at) else {
            return err(b.file, cx.span, format!("`{}` needs an algorithm", cx.name()));
        };
        let (val, ty, repr) = b.passed(p)?;
        let val = match val.place() {
            Some(Place::Local(_)) => val,
            _ => b.into_temp(RValue::Use(val), ty.clone(), repr),
        };
        let name = extract_name_from_value(b, val.clone(), &ty, cx.span)?;
        Ok(DynAlg { val, ty, name })
    }

    /// Read a string or `{ name: string }` field (e.g. `hash`, `namedCurve`),
    /// defaulting to `""` when absent.
    fn opt_str<'a>(&self, b: &mut Builder<'a>, key: &str, span: Span) -> R<Operand> {
        match dyn_alg_field(b, &self.val, &self.ty, key, span)? {
            Some((v, t)) => extract_name_from_value(b, v, &t, span),
            None => Ok(str_const(b, "")),
        }
    }

    /// Read a numeric field (`length`, `tagLength`, `modulusLength`,
    /// `iterations`, `saltLength`), defaulting to `default` when absent.
    fn opt_num<'a>(&self, b: &mut Builder<'a>, key: &str, default: f64, span: Span) -> R<Operand> {
        match dyn_alg_field(b, &self.val, &self.ty, key, span)? {
            Some((v, t)) => extract_num_from_value(b, v, &t, default, span),
            None => Ok(Operand::Const(Const::F64(default.to_bits()))),
        }
    }

    /// Read a byte-source field (`iv`, `counter`, `additionalData`, `salt`,
    /// `info`, `label`), defaulting to `NULL` (`Const::Undef`) when absent.
    fn opt_bytes<'a>(&self, b: &mut Builder<'a>, key: &str, span: Span) -> R<Operand> {
        match dyn_alg_field(b, &self.val, &self.ty, key, span)? {
            Some((v, t)) => Ok(opt_bytes_from_value(b, v, &t, span)?.0),
            None => Ok(Operand::Const(Const::Undef)),
        }
    }

    /// Read a `CryptoKey` field (`public`), defaulting to `NULL` when absent.
    fn opt_key<'a>(&self, b: &mut Builder<'a>, key: &str, span: Span) -> R<Operand> {
        match dyn_alg_field(b, &self.val, &self.ty, key, span)? {
            Some((v, t)) => extract_key_from_value(b, v, &t, span),
            None => Ok(Operand::Const(Const::Undef)),
        }
    }

    /// Read `publicExponent` (`Uint8Array`) via `ts_subtle_bytes_to_u32`,
    /// defaulting to `65537.0` when absent.
    fn opt_exponent<'a>(&self, b: &mut Builder<'a>, span: Span) -> R<Operand> {
        let exp_bytes = self.opt_bytes(b, "publicExponent", span)?;
        bytes_to_exponent(b, exp_bytes, 65537.0)
    }
}

fn bytes_to_exponent<'a>(b: &mut Builder<'a>, exp_bytes: Operand, default: f64) -> R<Operand> {
    if matches!(exp_bytes, Operand::Const(Const::Undef)) {
        return Ok(Operand::Const(Const::F64(default.to_bits())));
    }
    let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
    let out = b.temp(Ty::Num, Repr::F64);
    let is_nil = b.is_nullish(exp_bytes.clone(), &u8_opt);
    let (nil_bb, present_bb, join) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::If { cond: is_nil, then: nil_bb, else_: present_bb });
    b.start(nil_bb);
    b.emit(StmtKind::Assign(
        Place::Local(out),
        RValue::Use(Operand::Const(Const::F64(default.to_bits()))),
    ));
    b.terminate(Term::Goto(join));
    b.start(present_bb);
    let n = b.rt_call("ts_subtle_bytes_to_u32", vec![exp_bytes], Ty::Num, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), n));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

/// If `primary` is `NULL`, fall back to `fallback`.
fn opt_bytes_or<'a>(
    b: &mut Builder<'a>,
    primary: Operand,
    fallback: impl FnOnce(&mut Builder<'a>) -> R<Operand>,
) -> R<Operand> {
    if matches!(primary, Operand::Const(Const::Undef)) {
        return fallback(b);
    }
    let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
    let out = b.temp(u8_opt.clone(), Repr::F64);
    let is_nil = b.is_nullish(primary.clone(), &u8_opt);
    let (miss_bb, hit_bb, join) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::If { cond: is_nil, then: miss_bb, else_: hit_bb });
    b.start(hit_bb);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(primary)));
    b.terminate(Term::Goto(join));
    b.start(miss_bb);
    let alt = fallback(b)?;
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(alt)));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

/// If `primary == 0.0`, fall back to `fallback`.
fn opt_num_or<'a>(
    b: &mut Builder<'a>,
    primary: Operand,
    fallback: impl FnOnce(&mut Builder<'a>) -> R<Operand>,
) -> R<Operand> {
    if matches!(primary, Operand::Const(Const::F64(bits)) if f64::from_bits(bits) == 0.0) {
        return fallback(b);
    }
    let out = b.temp(Ty::Num, Repr::F64);
    let is_zero = b.into_temp(
        RValue::Binary(BinOp::Eq, primary.clone(), Operand::Const(Const::F64(0f64.to_bits()))),
        Ty::Bool,
        Repr::Int,
    );
    let (miss_bb, hit_bb, join) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::If { cond: is_zero, then: miss_bb, else_: hit_bb });
    b.start(hit_bb);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(primary)));
    b.terminate(Term::Goto(join));
    b.start(miss_bb);
    let alt = fallback(b)?;
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(alt)));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

fn opt_num_from_passed<'a>(
    b: &mut Builder<'a>,
    p: Option<&Passed<'a>>,
    default: f64,
    span: Span,
) -> R<Operand> {
    let Some(p) = p else {
        return Ok(Operand::Const(Const::F64(default.to_bits())));
    };
    let (val, ty, _) = b.passed(p)?;
    extract_num_from_value(b, val, &ty, default, span)
}

/// Guard a dynamic format `double`: if `format < 0.0`, reject; else run `ok`.
fn guard_format<'a>(
    b: &mut Builder<'a>,
    format: &Operand,
    static_fmt: Option<f64>,
    out: Ty,
    ok: impl FnOnce(&mut Builder<'a>) -> R<RValue>,
) -> R<(RValue, Ty, Repr)> {
    if static_fmt.is_some() {
        let rv = ok(b)?;
        return Ok((rv, out, Repr::F64));
    }
    let res = b.temp(out.clone(), Repr::F64);
    let bad = b.into_temp(
        RValue::Binary(BinOp::Lt, format.clone(), Operand::Const(Const::F64(0f64.to_bits()))),
        Ty::Bool,
        Repr::Int,
    );
    let (bad_bb, ok_bb, join) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::If { cond: bad, then: bad_bb, else_: ok_bb });
    b.start(bad_bb);
    let rej = reject(b, "unsupported key format", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));
    b.start(ok_bb);
    let rv = ok(b)?;
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64))
}

// ------------------------------------------------ CryptoKey.prototype.algorithm

/// `CryptoKey.prototype.algorithm`.
///
/// Builds the `Record<string, unknown>` `KeyAlgorithm` object via
/// `ts_cryptokey_algorithm_obj`, and attaches `publicExponent` (`Uint8Array`
/// boxed into `unknown`) for RSA keys.
pub fn key_algorithm<'a>(
    b: &mut Builder<'a>,
    recv: Option<(Operand, Ty)>,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((k, _)) = recv else {
        return err(b.file, span, "`algorithm` needs a receiver");
    };
    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
    let obj = b.rt_call("ts_cryptokey_algorithm_obj", vec![k.clone()], dict_ty.clone(), Repr::F64);
    let obj = b.into_temp(obj, dict_ty.clone(), Repr::F64);
    let u8_ty = Ty::TypedArray(crate::ty::Prim::U8);
    let opt_u8_ty = u8_ty.clone().opt();
    let exp = b.rt_call("ts_cryptokey_public_exponent", vec![k], opt_u8_ty.clone(), Repr::F64);
    let exp = b.into_temp(exp, opt_u8_ty.clone(), Repr::F64);
    let is_null = b.is_nullish(exp.clone(), &opt_u8_ty);
    let (has_exp, done) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond: is_null, then: done, else_: has_exp });
    b.start(has_exp);
    let (boxed_rv, boxed_ty, boxed_repr) =
        b.convert(RValue::Use(exp), u8_ty, Repr::F64, &Ty::Unknown, Repr::F64);
    let boxed = b.materialise(boxed_rv, boxed_ty, boxed_repr);
    let exp_k = str_const(b, "publicExponent");
    b.dict_set(obj.clone(), exp_k, boxed);
    b.terminate(Term::Goto(done));
    b.start(done);
    Ok((RValue::Use(obj), dict_ty, Repr::F64))
}

// ------------------------------------------------ crypto.subtle operations

pub fn digest<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let name = if let Some(alg) = try_read_alg(b, &cx, 0) {
        only(b, &cx, &alg, &[])?;
        str_const(b, &alg.name)
    } else {
        DynAlg::open(b, &cx, 0)?.name
    };
    let data = bytes_arg(b, &cx, 1)?;
    let out = buffer();
    let rv = b.rt_call("ts_subtle_digest", vec![name, data], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `encrypt` and `decrypt`, which differ by one flag.
pub fn cipher<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let decrypt = Operand::Const(Const::Bool(cx.name() == "decrypt"));
    let out = buffer();
    if let Some(alg) = try_read_alg(b, &cx, 0) {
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
        let data = bytes_arg(b, &cx, 2)?;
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
        return Ok((rv, out, Repr::F64));
    }

    let alg = DynAlg::open(b, &cx, 0)?;
    let k = key(b, &cx, 1)?;
    let data = bytes_arg(b, &cx, 2)?;
    let kind = alg_kind(b, &alg.name);
    let res = b.temp(out.clone(), Repr::F64);
    let (aes_bb, rsa_bb, def_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::Switch {
        scrutinee: kind,
        arms: vec![(Const::Int(1), aes_bb), (Const::Int(3), rsa_bb)],
        default: def_bb,
    });

    b.start(aes_bb);
    let iv_primary = alg.opt_bytes(b, "iv", cx.span)?;
    let iv = opt_bytes_or(b, iv_primary, |b| alg.opt_bytes(b, "counter", cx.span))?;
    let aad = alg.opt_bytes(b, "additionalData", cx.span)?;
    let tag_primary = alg.opt_num(b, "tagLength", 0.0, cx.span)?;
    let n0 = opt_num_or(b, tag_primary, |b| alg.opt_num(b, "length", 0.0, cx.span))?;
    let rv = b.rt_call(
        "ts_subtle_aes",
        vec![alg.name.clone(), k.clone(), data.clone(), iv, aad, n0, decrypt.clone()],
        out.clone(),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(rsa_bb);
    let label = alg.opt_bytes(b, "label", cx.span)?;
    let rv = b.rt_call(
        "ts_subtle_rsa_cipher",
        vec![alg.name, k, data, label, decrypt],
        out.clone(),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(def_bb);
    let rej = reject(b, "unsupported algorithm", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64))
}

/// `sign` and `verify`, which take their arguments in a different order and
/// answer different things.
pub fn sign<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let verify = cx.name() == "verify";
    let out = if verify { promise(Ty::Bool) } else { buffer() };
    if let Some(alg) = try_read_alg(b, &cx, 0) {
        let known: &[&str] = match alg.name.as_str() {
            "HMAC" => &["hash", "length"],
            "RSASSA-PKCS1-v1_5" | "Ed25519" | "ML-DSA-44" | "ML-DSA-65" | "ML-DSA-87" => &[],
            "ECDSA" => &["hash"],
            "RSA-PSS" => &["saltLength"],
            _ => return err(b.file, cx.span, format!("`{}` does not sign", alg.name)),
        };
        only(b, &cx, &alg, known)?;
        if alg.name == "HMAC" {
            for prop in ["hash", "length"] {
                if let Some(e) = alg.get(prop) {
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
            let sig = bytes_arg(b, &cx, 2)?;
            let data = bytes_arg(b, &cx, 3)?;
            let (helper, args) = if mac {
                ("ts_subtle_hmac_verify", vec![name, k, sig, data])
            } else {
                ("ts_subtle_pkey_verify", vec![name, hash, k, sig, data, n0])
            };
            let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
            return Ok((rv, out, Repr::F64));
        }
        let data = bytes_arg(b, &cx, 2)?;
        let (helper, args) = if mac {
            ("ts_subtle_hmac_sign", vec![name, k, data])
        } else {
            ("ts_subtle_pkey_sign", vec![name, hash, k, data, n0])
        };
        let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }

    let alg = DynAlg::open(b, &cx, 0)?;
    let k = key(b, &cx, 1)?;
    let (sig_op, data) = if verify {
        (Some(bytes_arg(b, &cx, 2)?), bytes_arg(b, &cx, 3)?)
    } else {
        (None, bytes_arg(b, &cx, 2)?)
    };
    let kind = alg_kind(b, &alg.name);
    let res = b.temp(out.clone(), Repr::F64);
    let (hmac_bb, pkey_bb, def_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::Switch {
        scrutinee: kind,
        arms: vec![
            (Const::Int(4), hmac_bb),
            (Const::Int(5), pkey_bb),
            (Const::Int(6), pkey_bb),
            (Const::Int(7), pkey_bb),
            (Const::Int(8), pkey_bb),
            (Const::Int(13), pkey_bb),
        ],
        default: def_bb,
    });

    b.start(hmac_bb);
    let rv = if let Some(sig) = &sig_op {
        b.rt_call(
            "ts_subtle_hmac_verify",
            vec![alg.name.clone(), k.clone(), sig.clone(), data.clone()],
            out.clone(),
            Repr::F64,
        )
    } else {
        b.rt_call(
            "ts_subtle_hmac_sign",
            vec![alg.name.clone(), k.clone(), data.clone()],
            out.clone(),
            Repr::F64,
        )
    };
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(pkey_bb);
    let hash = alg.opt_str(b, "hash", cx.span)?;
    let n0 = alg.opt_num(b, "saltLength", 0.0, cx.span)?;
    let rv = if let Some(sig) = sig_op {
        b.rt_call(
            "ts_subtle_pkey_verify",
            vec![alg.name, hash, k, sig, data, n0],
            out.clone(),
            Repr::F64,
        )
    } else {
        b.rt_call(
            "ts_subtle_pkey_sign",
            vec![alg.name, hash, k, data, n0],
            out.clone(),
            Repr::F64,
        )
    };
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(def_bb);
    let rej = reject(b, "unsupported algorithm", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64))
}

/// `deriveBits` and `deriveKey`, which are one derivation with the answer kept
/// two different ways.
pub fn derive<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let to_key = cx.name() == "deriveKey";
    let static_alg = try_read_alg(b, &cx, 0);
    let static_to = if to_key { try_read_alg(b, &cx, 2) } else { None };

    if let Some(alg) = static_alg
        && (!to_key || static_to.is_some())
    {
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
        if let Some(to) = static_to {
            let to_known: &[&str] = match to.name.as_str() {
                "AES-GCM" | "AES-CBC" | "AES-CTR" | "AES-KW" => &["length"],
                "HMAC" => &["hash", "length"],
                _ => {
                    return err(
                        b.file,
                        cx.span,
                        format!("`deriveKey` cannot make a `{}`: it makes a secret key", to.name),
                    );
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
        let bits = match cx.at(2) {
            Some(p) => opt_num_from_passed(b, Some(p), 0.0, cx.span)?,
            None if agreement => Operand::Const(Const::F64(0f64.to_bits())),
            None => {
                return err(
                    b.file,
                    cx.span,
                    format!("`{}` needs the number of bits to derive", alg.name),
                );
            }
        };
        let out = buffer();
        let (helper, args) = if agreement {
            ("ts_subtle_agree", vec![name, k, peer, bits])
        } else {
            ("ts_subtle_kdf", vec![name, hash, k, salt, info, n0, bits])
        };
        let rv = b.rt_call(helper, args, out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    }

    let alg = DynAlg::open(b, &cx, 0)?;
    let k = key(b, &cx, 1)?;
    let kind = alg_kind(b, &alg.name);
    if to_key {
        let to = DynAlg::open(b, &cx, 2)?;
        let bits = to.opt_num(b, "length", 0.0, cx.span)?;
        let to_hash = to.opt_str(b, "hash", cx.span)?;
        let extractable = flag(b, &cx, 3)?;
        let used = usages(b, &cx, 4)?;
        let out = promise(Ty::CryptoKey);
        let res = b.temp(out.clone(), Repr::F64);
        let (kdf_bb, agree_bb, def_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::Switch {
            scrutinee: kind,
            arms: vec![
                (Const::Int(11), kdf_bb),
                (Const::Int(12), kdf_bb),
                (Const::Int(9), agree_bb),
                (Const::Int(10), agree_bb),
            ],
            default: def_bb,
        });

        b.start(kdf_bb);
        let hash = alg.opt_str(b, "hash", cx.span)?;
        let salt = alg.opt_bytes(b, "salt", cx.span)?;
        let info = alg.opt_bytes(b, "info", cx.span)?;
        let iters = alg.opt_num(b, "iterations", 0.0, cx.span)?;
        let rv = b.rt_call(
            "ts_subtle_kdf_key",
            vec![
                alg.name.clone(),
                hash,
                k.clone(),
                salt,
                info,
                iters,
                bits.clone(),
                to.name.clone(),
                to_hash.clone(),
                extractable.clone(),
                used.clone(),
            ],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(agree_bb);
        let peer = alg.opt_key(b, "public", cx.span)?;
        let rv = b.rt_call(
            "ts_subtle_agree_key",
            vec![alg.name, k, peer, bits, to.name, to_hash, extractable, used],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(def_bb);
        let rej = reject(b, "unsupported algorithm", out.clone());
        b.emit(StmtKind::Assign(Place::Local(res), rej));
        b.terminate(Term::Goto(join));

        b.start(join);
        return Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64));
    }

    let bits = opt_num_from_passed(b, cx.at(2), 0.0, cx.span)?;
    let out = buffer();
    let res = b.temp(out.clone(), Repr::F64);
    let (kdf_bb, agree_bb, def_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::Switch {
        scrutinee: kind,
        arms: vec![
            (Const::Int(11), kdf_bb),
            (Const::Int(12), kdf_bb),
            (Const::Int(9), agree_bb),
            (Const::Int(10), agree_bb),
        ],
        default: def_bb,
    });

    b.start(kdf_bb);
    let hash = alg.opt_str(b, "hash", cx.span)?;
    let salt = alg.opt_bytes(b, "salt", cx.span)?;
    let info = alg.opt_bytes(b, "info", cx.span)?;
    let iters = alg.opt_num(b, "iterations", 0.0, cx.span)?;
    let rv = b.rt_call(
        "ts_subtle_kdf",
        vec![alg.name.clone(), hash, k.clone(), salt, info, iters, bits.clone()],
        out.clone(),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(agree_bb);
    let peer = alg.opt_key(b, "public", cx.span)?;
    let rv = b.rt_call(
        "ts_subtle_agree",
        vec![alg.name, k, peer, bits],
        out.clone(),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(def_bb);
    let rej = reject(b, "unsupported algorithm", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64))
}

pub fn generate<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let sum_inner = match &cx.ty {
        Ty::Promise(inner) if matches!(**inner, Ty::Sum(_)) => Some((**inner).clone()),
        _ => None,
    };
    if let Some(alg) = try_read_alg(b, &cx, 0) {
        let known: &[&str] = match alg.name.as_str() {
            "AES-GCM" | "AES-CBC" | "AES-CTR" | "AES-KW" => &["length"],
            "HMAC" => &["hash", "length"],
            "RSA-OAEP" | "RSA-PSS" | "RSASSA-PKCS1-v1_5" => {
                &["modulusLength", "publicExponent", "hash"]
            }
            "ECDSA" | "ECDH" => &["namedCurve"],
            "Ed25519" | "X25519" | "ML-DSA-44" | "ML-DSA-65" | "ML-DSA-87"
            | "ML-KEM-512" | "ML-KEM-768" | "ML-KEM-1024" => &[],
            _ => {
                return err(
                    b.file,
                    cx.span,
                    format!("`{}` has no key to generate", alg.name),
                );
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
            if let Some(ref sum) = sum_inner
                && let Some((_, tag)) = b.a.slot_of(sum, &Ty::CryptoKey)
            {
                let out = cx.ty.clone();
                let rv = b.rt_call(
                    "ts_subtle_generate_into",
                    vec![name, hash, n0, extractable, used, Operand::Const(Const::Int(i64::from(tag)))],
                    out.clone(),
                    Repr::F64,
                );
                return Ok((rv, out, Repr::F64));
            }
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
        let n1 = match alg.get("publicExponent") {
            None => Operand::Const(Const::F64(0f64.to_bits())),
            Some(e) => match exponent_of(e) {
                Some(v) => Operand::Const(Const::F64(v.to_bits())),
                None => {
                    let exp_bytes = byte_source_expr(b, e, "publicExponent")?;
                    bytes_to_exponent(b, exp_bytes, 65537.0)?
                }
            },
        };
        let extractable = flag(b, &cx, 1)?;
        let Some(pair) = crate::api::record::interned(&b.a.shapes, "CryptoKeyPair") else {
            return err(b.file, cx.span, "the `CryptoKeyPair` layout was not interned");
        };
        if let Some(ref sum) = sum_inner
            && let Some((_, tag)) = b.a.slot_of(sum, &pair)
        {
            let ops = elem_ops_operand(sum);
            let out = cx.ty.clone();
            let rv = b.rt_call(
                "ts_subtle_generate_pair_into",
                vec![
                    name,
                    hash,
                    curve,
                    n0,
                    n1,
                    extractable,
                    used,
                    ops,
                    Operand::Const(Const::Int(i64::from(tag))),
                ],
                out.clone(),
                Repr::F64,
            );
            return Ok((rv, out, Repr::F64));
        }
        let ops = elem_ops_operand(&pair);
        let out = promise(pair);
        let rv = b.rt_call(
            "ts_subtle_generate_pair",
            vec![name, hash, curve, n0, n1, extractable, used, ops],
            out.clone(),
            Repr::F64,
        );
        return Ok((rv, out, Repr::F64));
    }

    let alg = DynAlg::open(b, &cx, 0)?;
    let extractable = flag(b, &cx, 1)?;
    let used = usages(b, &cx, 2)?;
    let out = cx.ty.clone();
    let pair_ty = crate::api::record::interned(&b.a.shapes, "CryptoKeyPair").or_else(|| {
        sum_inner.as_ref().and_then(|s| {
            b.a.tagged_members(s)?
                .into_iter()
                .find(|m| matches!(m, Ty::Shape(_)))
        })
    });
    let kind = alg_kind(b, &alg.name);
    let res = b.temp(out.clone(), Repr::F64);
    let (secret_bb, pair_bb, def_bb, join) = (b.fresh(), b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::Switch {
        scrutinee: kind,
        arms: vec![
            (Const::Int(1), secret_bb),
            (Const::Int(2), secret_bb),
            (Const::Int(4), secret_bb),
            (Const::Int(3), pair_bb),
            (Const::Int(5), pair_bb),
            (Const::Int(6), pair_bb),
            (Const::Int(7), pair_bb),
            (Const::Int(8), pair_bb),
            (Const::Int(9), pair_bb),
            (Const::Int(10), pair_bb),
            (Const::Int(13), pair_bb),
            (Const::Int(14), pair_bb),
        ],
        default: def_bb,
    });

    b.start(secret_bb);
    let hash_s = alg.opt_str(b, "hash", cx.span)?;
    let length = alg.opt_num(b, "length", 0.0, cx.span)?;
    let rv = if let Some(ref sum) = sum_inner {
        if let Some((_, tag)) = b.a.slot_of(sum, &Ty::CryptoKey) {
            b.rt_call(
                "ts_subtle_generate_into",
                vec![
                    alg.name.clone(),
                    hash_s,
                    length,
                    extractable.clone(),
                    used.clone(),
                    Operand::Const(Const::Int(i64::from(tag))),
                ],
                out.clone(),
                Repr::F64,
            )
        } else {
            reject(b, "unsupported algorithm", out.clone())
        }
    } else if matches!(&cx.ty, Ty::Promise(inner) if **inner == Ty::CryptoKey) {
        b.rt_call(
            "ts_subtle_generate",
            vec![alg.name.clone(), hash_s, length, extractable.clone(), used.clone()],
            out.clone(),
            Repr::F64,
        )
    } else {
        reject(b, "expected asymmetric key algorithm", out.clone())
    };
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(pair_bb);
    let hash_p = alg.opt_str(b, "hash", cx.span)?;
    let curve = alg.opt_str(b, "namedCurve", cx.span)?;
    let modulus = alg.opt_num(b, "modulusLength", 0.0, cx.span)?;
    let exponent = alg.opt_exponent(b, cx.span)?;
    let rv = if let Some(ref sum) = sum_inner {
        if let Some(ref pair) = pair_ty
            && let Some((_, tag)) = b.a.slot_of(sum, pair)
        {
            b.rt_call(
                "ts_subtle_generate_pair_into",
                vec![
                    alg.name,
                    hash_p,
                    curve,
                    modulus,
                    exponent,
                    extractable,
                    used,
                    elem_ops_operand(sum),
                    Operand::Const(Const::Int(i64::from(tag))),
                ],
                out.clone(),
                Repr::F64,
            )
        } else {
            reject(b, "unsupported algorithm", out.clone())
        }
    } else if let Some(ref pair) = pair_ty
        && matches!(&cx.ty, Ty::Promise(inner) if **inner == *pair)
    {
        b.rt_call(
            "ts_subtle_generate_pair",
            vec![
                alg.name,
                hash_p,
                curve,
                modulus,
                exponent,
                extractable,
                used,
                elem_ops_operand(pair),
            ],
            out.clone(),
            Repr::F64,
        )
    } else {
        reject(b, "expected secret key algorithm", out.clone())
    };
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(def_bb);
    let rej = reject(b, "unsupported algorithm", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64))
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

pub fn import_key<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let (format, static_fmt) = format_of(b, &cx)?;
    let (data, data_maybe_null) = opt_bytes_arg(b, &cx, 1)?;
    let out = promise(Ty::CryptoKey);

    if let Some(alg) = try_read_alg(b, &cx, 2) {
        let known: &[&str] = match alg.name.as_str() {
            "HMAC" => &["hash", "length"],
            "ECDSA" | "ECDH" => &["namedCurve"],
            "RSA-OAEP" | "RSA-PSS" | "RSASSA-PKCS1-v1_5" => &["hash"],
            _ => &[],
        };
        only(b, &cx, &alg, known)?;
        let name = str_const(b, &alg.name);
        let hash = opt_name(b, &alg, "hash")?;
        let extractable = flag(b, &cx, 3)?;
        let used = usages(b, &cx, 4)?;
        let secret = crate::api::crypto::is_secret(&alg.name);
        if secret {
            if let Some(f) = static_fmt
                && f != 0.0
            {
                return err(
                    b.file,
                    cx.span,
                    format!("a `{}` key has only a raw form", alg.name),
                );
            }
            if !data_maybe_null && static_fmt.is_some() {
                let rv = b.rt_call(
                    "ts_subtle_import_secret",
                    vec![data, name, hash, extractable, used],
                    out.clone(),
                    Repr::F64,
                );
                return Ok((rv, out, Repr::F64));
            }
            let res = b.temp(out.clone(), Repr::F64);
            let (bad_bb, ok_bb, join) = (b.fresh(), b.fresh(), b.fresh());
            let bad = match (data_maybe_null, static_fmt.is_none()) {
                (true, true) => {
                    let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
                    let nil = b.is_nullish(data.clone(), &u8_opt);
                    let not_raw = b.into_temp(
                        RValue::Binary(BinOp::Ne, format, Operand::Const(Const::F64(0f64.to_bits()))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    b.into_temp(RValue::Binary(BinOp::BitOr, nil, not_raw), Ty::Bool, Repr::Int)
                }
                (true, false) => {
                    let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
                    b.is_nullish(data.clone(), &u8_opt)
                }
                (false, true) => b.into_temp(
                    RValue::Binary(BinOp::Ne, format, Operand::Const(Const::F64(0f64.to_bits()))),
                    Ty::Bool,
                    Repr::Int,
                ),
                (false, false) => unreachable!("handled by fast path above"),
            };
            b.terminate(Term::If { cond: bad, then: bad_bb, else_: ok_bb });
            b.start(bad_bb);
            let rej = reject(b, "unsupported key format or JWK input", out.clone());
            b.emit(StmtKind::Assign(Place::Local(res), rej));
            b.terminate(Term::Goto(join));
            b.start(ok_bb);
            let rv = b.rt_call(
                "ts_subtle_import_secret",
                vec![data, name, hash, extractable, used],
                out.clone(),
                Repr::F64,
            );
            b.emit(StmtKind::Assign(Place::Local(res), rv));
            b.terminate(Term::Goto(join));
            b.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64));
        }
        let curve = opt_name(b, &alg, "namedCurve")?;
        if !data_maybe_null && static_fmt.is_some() {
            let rv = b.rt_call(
                "ts_subtle_import_pkey",
                vec![format, data, name, hash, curve, extractable, used],
                out.clone(),
                Repr::F64,
            );
            return Ok((rv, out, Repr::F64));
        }
        let res = b.temp(out.clone(), Repr::F64);
        let (bad_bb, ok_bb, join) = (b.fresh(), b.fresh(), b.fresh());
        let bad = match (data_maybe_null, static_fmt.is_none()) {
            (true, true) => {
                let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
                let nil = b.is_nullish(data.clone(), &u8_opt);
                let neg = b.into_temp(
                    RValue::Binary(BinOp::Lt, format.clone(), Operand::Const(Const::F64(0f64.to_bits()))),
                    Ty::Bool,
                    Repr::Int,
                );
                b.into_temp(RValue::Binary(BinOp::BitOr, nil, neg), Ty::Bool, Repr::Int)
            }
            (true, false) => {
                let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
                b.is_nullish(data.clone(), &u8_opt)
            }
            (false, true) => b.into_temp(
                RValue::Binary(BinOp::Lt, format.clone(), Operand::Const(Const::F64(0f64.to_bits()))),
                Ty::Bool,
                Repr::Int,
            ),
            (false, false) => unreachable!("handled by fast path above"),
        };
        b.terminate(Term::If { cond: bad, then: bad_bb, else_: ok_bb });
        b.start(bad_bb);
        let rej = reject(b, "unsupported key format or JWK input", out.clone());
        b.emit(StmtKind::Assign(Place::Local(res), rej));
        b.terminate(Term::Goto(join));
        b.start(ok_bb);
        let rv = b.rt_call(
            "ts_subtle_import_pkey",
            vec![format, data, name, hash, curve, extractable, used],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64));
    }

    let alg = DynAlg::open(b, &cx, 2)?;
    let extractable = flag(b, &cx, 3)?;
    let used = usages(b, &cx, 4)?;
    let res = b.temp(out.clone(), Repr::F64);
    let (dispatch_bb, secret_bb, pkey_bb, def_bb, join) = (
        b.fresh(),
        b.fresh(),
        b.fresh(),
        b.fresh(),
        b.fresh(),
    );
    if data_maybe_null {
        let jwk_bb = b.fresh();
        let u8_opt = Ty::TypedArray(crate::ty::Prim::U8).opt();
        let is_nil = b.is_nullish(data.clone(), &u8_opt);
        b.terminate(Term::If { cond: is_nil, then: jwk_bb, else_: dispatch_bb });
        b.start(jwk_bb);
        let rej = reject(b, "JWK key format is not supported", out.clone());
        b.emit(StmtKind::Assign(Place::Local(res), rej));
        b.terminate(Term::Goto(join));
    } else {
        b.terminate(Term::Goto(dispatch_bb));
    }

    b.start(dispatch_bb);
    let kind = alg_kind(b, &alg.name);
    b.terminate(Term::Switch {
        scrutinee: kind,
        arms: vec![
            (Const::Int(1), secret_bb),
            (Const::Int(2), secret_bb),
            (Const::Int(4), secret_bb),
            (Const::Int(11), secret_bb),
            (Const::Int(12), secret_bb),
            (Const::Int(3), pkey_bb),
            (Const::Int(5), pkey_bb),
            (Const::Int(6), pkey_bb),
            (Const::Int(7), pkey_bb),
            (Const::Int(8), pkey_bb),
            (Const::Int(9), pkey_bb),
            (Const::Int(10), pkey_bb),
            (Const::Int(13), pkey_bb),
            (Const::Int(14), pkey_bb),
        ],
        default: def_bb,
    });

    b.start(secret_bb);
    let bad_raw = b.into_temp(
        RValue::Binary(BinOp::Ne, format.clone(), Operand::Const(Const::F64(0f64.to_bits()))),
        Ty::Bool,
        Repr::Int,
    );
    let (sec_bad_bb, sec_ok_bb) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond: bad_raw, then: sec_bad_bb, else_: sec_ok_bb });
    b.start(sec_bad_bb);
    let rej = reject(b, "secret key import requires raw format", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));
    b.start(sec_ok_bb);
    let hash_s = alg.opt_str(b, "hash", cx.span)?;
    let rv = b.rt_call(
        "ts_subtle_import_secret",
        vec![data.clone(), alg.name.clone(), hash_s, extractable.clone(), used.clone()],
        out.clone(),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(pkey_bb);
    let bad_fmt = b.into_temp(
        RValue::Binary(BinOp::Lt, format.clone(), Operand::Const(Const::F64(0f64.to_bits()))),
        Ty::Bool,
        Repr::Int,
    );
    let (pk_bad_bb, pk_ok_bb) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond: bad_fmt, then: pk_bad_bb, else_: pk_ok_bb });
    b.start(pk_bad_bb);
    let rej = reject(b, "unsupported key format", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));
    b.start(pk_ok_bb);
    let hash_p = alg.opt_str(b, "hash", cx.span)?;
    let curve = alg.opt_str(b, "namedCurve", cx.span)?;
    let rv = b.rt_call(
        "ts_subtle_import_pkey",
        vec![format, data, alg.name, hash_p, curve, extractable, used],
        out.clone(),
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(res), rv));
    b.terminate(Term::Goto(join));

    b.start(def_bb);
    let rej = reject(b, "unsupported algorithm", out.clone());
    b.emit(StmtKind::Assign(Place::Local(res), rej));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(res))), out, Repr::F64))
}

pub fn export_key<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let (format, static_fmt) = format_of(b, &cx)?;
    let k = key(b, &cx, 1)?;
    let out = buffer();
    guard_format(b, &format, static_fmt, out.clone(), |b| {
        Ok(b.rt_call("ts_subtle_export", vec![format.clone(), k], out, Repr::F64))
    })
}

/// `wrapKey(format, key, wrappingKey, wrapAlgorithm)`.
pub fn wrap_key<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let (format, static_fmt) = format_of(b, &cx)?;
    let subject = key(b, &cx, 1)?;
    let wrapping = key(b, &cx, 2)?;
    let out = buffer();

    if let Some(alg) = try_read_alg(b, &cx, 3) {
        let known: &[&str] = match alg.name.as_str() {
            "AES-GCM" => &["iv", "additionalData", "tagLength"],
            "AES-CBC" => &["iv"],
            "AES-CTR" => &["counter", "length"],
            "AES-KW" => &[],
            "RSA-OAEP" => &["label"],
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`{other}` does not wrap a key: AES-KW, AES-GCM, AES-CBC and RSA-OAEP do"
                    ),
                );
            }
        };
        only(b, &cx, &alg, known)?;
        let name = str_const(b, &alg.name);
        return guard_format(b, &format, static_fmt, out.clone(), |b| {
            let rv = match alg.name.as_str() {
                "AES-KW" => b.rt_call(
                    "ts_subtle_wrap_kw",
                    vec![format.clone(), name, wrapping, subject],
                    out,
                    Repr::F64,
                ),
                "RSA-OAEP" => {
                    let label = opt_bytes(b, &alg, "label")?;
                    b.rt_call(
                        "ts_subtle_wrap_oaep",
                        vec![format.clone(), name, wrapping, subject, label],
                        out,
                        Repr::F64,
                    )
                }
                _ => {
                    let iv = if alg.name == "AES-CTR" {
                        opt_bytes(b, &alg, "counter")?
                    } else {
                        opt_bytes(b, &alg, "iv")?
                    };
                    let aad = opt_bytes(b, &alg, "additionalData")?;
                    let tag = if alg.name == "AES-CTR" {
                        opt_num(b, &alg, "length")?
                    } else {
                        opt_num(b, &alg, "tagLength")?
                    };
                    b.rt_call(
                        "ts_subtle_wrap_aes",
                        vec![format.clone(), name, wrapping, subject, iv, aad, tag],
                        out,
                        Repr::F64,
                    )
                }
            };
            Ok(rv)
        });
    }

    let alg = DynAlg::open(b, &cx, 3)?;
    guard_format(b, &format, static_fmt, out.clone(), |b| {
        let kind = alg_kind(b, &alg.name);
        let res = b.temp(out.clone(), Repr::F64);
        let (aes_bb, kw_bb, oaep_bb, def_bb, join) =
            (b.fresh(), b.fresh(), b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::Switch {
            scrutinee: kind,
            arms: vec![
                (Const::Int(1), aes_bb),
                (Const::Int(2), kw_bb),
                (Const::Int(3), oaep_bb),
            ],
            default: def_bb,
        });

        b.start(aes_bb);
        let iv_primary = alg.opt_bytes(b, "iv", cx.span)?;
        let iv = opt_bytes_or(b, iv_primary, |b| alg.opt_bytes(b, "counter", cx.span))?;
        let aad = alg.opt_bytes(b, "additionalData", cx.span)?;
        let tag_primary = alg.opt_num(b, "tagLength", 0.0, cx.span)?;
        let tag = opt_num_or(b, tag_primary, |b| alg.opt_num(b, "length", 0.0, cx.span))?;
        let rv = b.rt_call(
            "ts_subtle_wrap_aes",
            vec![format.clone(), alg.name.clone(), wrapping.clone(), subject.clone(), iv, aad, tag],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(kw_bb);
        let rv = b.rt_call(
            "ts_subtle_wrap_kw",
            vec![format.clone(), alg.name.clone(), wrapping.clone(), subject.clone()],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(oaep_bb);
        let label = alg.opt_bytes(b, "label", cx.span)?;
        let rv = b.rt_call(
            "ts_subtle_wrap_oaep",
            vec![format.clone(), alg.name, wrapping, subject, label],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(def_bb);
        let rej = reject(b, "unsupported algorithm", out);
        b.emit(StmtKind::Assign(Place::Local(res), rej));
        b.terminate(Term::Goto(join));

        b.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(res))))
    })
}

/// `unwrapKey(format, wrapped, unwrappingKey, unwrapAlgorithm, keyAlgorithm,
/// extractable, usages)`.
pub fn unwrap_key<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let (format, static_fmt) = format_of(b, &cx)?;
    let data = bytes_arg(b, &cx, 1)?;
    let unwrapping = key(b, &cx, 2)?;
    let out = promise(Ty::CryptoKey);

    if let (Some(wrap), Some(into)) = (try_read_alg(b, &cx, 3), try_read_alg(b, &cx, 4)) {
        let known: &[&str] = match wrap.name.as_str() {
            "AES-GCM" => &["iv", "additionalData", "tagLength"],
            "AES-CBC" => &["iv"],
            "AES-CTR" => &["counter", "length"],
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
                );
            }
        };
        only(b, &cx, &wrap, known)?;
        let into_known: &[&str] = match into.name.as_str() {
            "HMAC" => &["hash", "length"],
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
        return guard_format(b, &format, static_fmt, out.clone(), |b| {
            let rv = match wrap.name.as_str() {
                "AES-KW" => b.rt_call(
                    "ts_subtle_unwrap_kw",
                    vec![
                        format.clone(),
                        data,
                        wrap_name,
                        unwrapping,
                        into_name,
                        into_hash,
                        curve,
                        extractable,
                        used,
                        pkey,
                    ],
                    out,
                    Repr::F64,
                ),
                "RSA-OAEP" => {
                    let label = opt_bytes(b, &wrap, "label")?;
                    b.rt_call(
                        "ts_subtle_unwrap_oaep",
                        vec![
                            format.clone(),
                            data,
                            wrap_name,
                            unwrapping,
                            label,
                            into_name,
                            into_hash,
                            curve,
                            extractable,
                            used,
                            pkey,
                        ],
                        out,
                        Repr::F64,
                    )
                }
                _ => {
                    let iv = if wrap.name == "AES-CTR" {
                        opt_bytes(b, &wrap, "counter")?
                    } else {
                        opt_bytes(b, &wrap, "iv")?
                    };
                    let aad = opt_bytes(b, &wrap, "additionalData")?;
                    let tag = if wrap.name == "AES-CTR" {
                        opt_num(b, &wrap, "length")?
                    } else {
                        opt_num(b, &wrap, "tagLength")?
                    };
                    b.rt_call(
                        "ts_subtle_unwrap_aes",
                        vec![
                            format.clone(),
                            data,
                            wrap_name,
                            unwrapping,
                            iv,
                            aad,
                            tag,
                            into_name,
                            into_hash,
                            curve,
                            extractable,
                            used,
                            pkey,
                        ],
                        out,
                        Repr::F64,
                    )
                }
            };
            Ok(rv)
        });
    }

    let wrap = DynAlg::open(b, &cx, 3)?;
    let into = DynAlg::open(b, &cx, 4)?;
    let into_hash = into.opt_str(b, "hash", cx.span)?;
    let curve = into.opt_str(b, "namedCurve", cx.span)?;
    let extractable = flag(b, &cx, 5)?;
    let used = usages(b, &cx, 6)?;

    guard_format(b, &format, static_fmt, out.clone(), |b| {
        let res = b.temp(out.clone(), Repr::F64);
        let pkey_local = b.temp(Ty::Bool, Repr::Int);
        let into_kind = alg_kind(b, &into.name);
        let (sec_into_bb, pk_into_bb, wrap_dispatch_bb, aes_bb, kw_bb, oaep_bb, def_bb, join) = (
            b.fresh(),
            b.fresh(),
            b.fresh(),
            b.fresh(),
            b.fresh(),
            b.fresh(),
            b.fresh(),
            b.fresh(),
        );
        b.terminate(Term::Switch {
            scrutinee: into_kind,
            arms: vec![
                (Const::Int(1), sec_into_bb),
                (Const::Int(2), sec_into_bb),
                (Const::Int(4), sec_into_bb),
                (Const::Int(11), sec_into_bb),
                (Const::Int(12), sec_into_bb),
                (Const::Int(3), pk_into_bb),
                (Const::Int(5), pk_into_bb),
                (Const::Int(6), pk_into_bb),
                (Const::Int(7), pk_into_bb),
                (Const::Int(8), pk_into_bb),
                (Const::Int(9), pk_into_bb),
                (Const::Int(10), pk_into_bb),
                (Const::Int(13), pk_into_bb),
                (Const::Int(14), pk_into_bb),
            ],
            default: def_bb,
        });

        b.start(sec_into_bb);
        b.emit(StmtKind::Assign(
            Place::Local(pkey_local),
            RValue::Use(Operand::Const(Const::Bool(false))),
        ));
        b.terminate(Term::Goto(wrap_dispatch_bb));

        b.start(pk_into_bb);
        b.emit(StmtKind::Assign(
            Place::Local(pkey_local),
            RValue::Use(Operand::Const(Const::Bool(true))),
        ));
        b.terminate(Term::Goto(wrap_dispatch_bb));

        b.start(wrap_dispatch_bb);
        let pkey = Operand::Copy(Place::Local(pkey_local));
        let wrap_kind = alg_kind(b, &wrap.name);
        b.terminate(Term::Switch {
            scrutinee: wrap_kind,
            arms: vec![
                (Const::Int(1), aes_bb),
                (Const::Int(2), kw_bb),
                (Const::Int(3), oaep_bb),
            ],
            default: def_bb,
        });

        b.start(aes_bb);
        let iv_primary = wrap.opt_bytes(b, "iv", cx.span)?;
        let iv = opt_bytes_or(b, iv_primary, |b| wrap.opt_bytes(b, "counter", cx.span))?;
        let aad = wrap.opt_bytes(b, "additionalData", cx.span)?;
        let tag_primary = wrap.opt_num(b, "tagLength", 0.0, cx.span)?;
        let tag = opt_num_or(b, tag_primary, |b| wrap.opt_num(b, "length", 0.0, cx.span))?;
        let rv = b.rt_call(
            "ts_subtle_unwrap_aes",
            vec![
                format.clone(),
                data.clone(),
                wrap.name.clone(),
                unwrapping.clone(),
                iv,
                aad,
                tag,
                into.name.clone(),
                into_hash.clone(),
                curve.clone(),
                extractable.clone(),
                used.clone(),
                pkey.clone(),
            ],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(kw_bb);
        let rv = b.rt_call(
            "ts_subtle_unwrap_kw",
            vec![
                format.clone(),
                data.clone(),
                wrap.name.clone(),
                unwrapping.clone(),
                into.name.clone(),
                into_hash.clone(),
                curve.clone(),
                extractable.clone(),
                used.clone(),
                pkey.clone(),
            ],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(oaep_bb);
        let label = wrap.opt_bytes(b, "label", cx.span)?;
        let rv = b.rt_call(
            "ts_subtle_unwrap_oaep",
            vec![
                format.clone(),
                data,
                wrap.name,
                unwrapping,
                label,
                into.name,
                into_hash,
                curve,
                extractable,
                used,
                pkey,
            ],
            out.clone(),
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(res), rv));
        b.terminate(Term::Goto(join));

        b.start(def_bb);
        let rej = reject(b, "unsupported algorithm", out);
        b.emit(StmtKind::Assign(Place::Local(res), rej));
        b.terminate(Term::Goto(join));

        b.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(res))))
    })
}

/// `crypto.subtle.getPublicKey(key, keyUsages)` (Node 27 WebCrypto Modern Algorithms).
pub fn get_public_key<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let k = key(b, &cx, 0)?;
    let u = usages(b, &cx, 1)?;
    let out = promise(Ty::CryptoKey);
    let rv = b.rt_call("ts_subtle_get_public_key", vec![k, u], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

fn kem_alg_name<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<Operand> {
    if let Some(alg) = try_read_alg(b, cx, at) {
        only(b, cx, &alg, &[])?;
        return Ok(str_const(b, &alg.name));
    }
    Ok(DynAlg::open(b, cx, at)?.name)
}

fn kem_target_alg<'a>(b: &mut Builder<'a>, cx: &Args<'a>, at: usize) -> R<(Operand, Operand)> {
    if let Some(to) = try_read_alg(b, cx, at) {
        let known: &[&str] = match to.name.as_str() {
            "AES-GCM" | "AES-CBC" | "AES-CTR" | "AES-KW" => &["length"],
            "HMAC" => &["hash", "length"],
            "HKDF" | "PBKDF2" => &[],
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!("`{}` cannot make a `{other}` key: it makes a secret key", cx.name()),
                );
            }
        };
        only(b, cx, &to, known)?;
        let to_name = str_const(b, &to.name);
        let to_hash = opt_name(b, &to, "hash")?;
        return Ok((to_name, to_hash));
    }
    let to = DynAlg::open(b, cx, at)?;
    let to_hash = to.opt_str(b, "hash", cx.span)?;
    Ok((to.name, to_hash))
}

/// `crypto.subtle.encapsulateBits(encapsulationAlgorithm, encapsulationKey)`.
pub fn encapsulate_bits<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let name = kem_alg_name(b, &cx, 0)?;
    let k = key(b, &cx, 1)?;
    let Ty::Promise(ref inner) = cx.ty else {
        return err(b.file, cx.span, "`encapsulateBits` result layout was not interned");
    };
    let ops = elem_ops_operand(inner);
    let out = cx.ty.clone();
    let rv = b.rt_call(
        "ts_subtle_encapsulate_bits",
        vec![name, k, ops],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `crypto.subtle.encapsulateKey(encapsulationAlgorithm, encapsulationKey, sharedKeyAlgorithm, extractable, keyUsages)`.
pub fn encapsulate_key<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let name = kem_alg_name(b, &cx, 0)?;
    let k = key(b, &cx, 1)?;
    let (to_name, to_hash) = kem_target_alg(b, &cx, 2)?;
    let extractable = flag(b, &cx, 3)?;
    let used = usages(b, &cx, 4)?;
    let Ty::Promise(ref inner) = cx.ty else {
        return err(b.file, cx.span, "`encapsulateKey` result layout was not interned");
    };
    let ops = elem_ops_operand(inner);
    let out = cx.ty.clone();
    let rv = b.rt_call(
        "ts_subtle_encapsulate_key",
        vec![name, k, to_name, to_hash, extractable, used, ops],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `crypto.subtle.decapsulateBits(decapsulationAlgorithm, decapsulationKey, ciphertext)`.
pub fn decapsulate_bits<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let name = kem_alg_name(b, &cx, 0)?;
    let k = key(b, &cx, 1)?;
    let ct = bytes_arg(b, &cx, 2)?;
    let out = buffer();
    let rv = b.rt_call(
        "ts_subtle_decapsulate_bits",
        vec![name, k, ct],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `crypto.subtle.decapsulateKey(decapsulationAlgorithm, decapsulationKey, ciphertext, sharedKeyAlgorithm, extractable, keyUsages)`.
pub fn decapsulate_key<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let name = kem_alg_name(b, &cx, 0)?;
    let k = key(b, &cx, 1)?;
    let ct = bytes_arg(b, &cx, 2)?;
    let (to_name, to_hash) = kem_target_alg(b, &cx, 3)?;
    let extractable = flag(b, &cx, 4)?;
    let used = usages(b, &cx, 5)?;
    let out = promise(Ty::CryptoKey);
    let rv = b.rt_call(
        "ts_subtle_decapsulate_key",
        vec![name, k, ct, to_name, to_hash, extractable, used],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}
