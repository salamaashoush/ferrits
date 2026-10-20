//! `http2.connect`, which is a TLS connection with ALPN `h2` and a session
//! over it.
//!
//! Written here rather than as two calls a program makes, because the two are
//! one operation: a socket that negotiated `http/1.1` is not something to hand
//! back and let the program discover, and the ALPN list is not an option the
//! caller gets to choose. `runtime/http2.c` checks what was chosen and refuses
//! the rest by name.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// `http2.getDefaultSettings()`, which is eight constants in an object.
///
/// The shape is the one the checker interned, found by its id rather than made
/// again: a second one would be a second layout for a type the program already
/// has, and the field offsets are alphabetical while the values here are in
/// node's enumeration order, so each is placed by the name it was declared
/// under rather than by where it sits in the list.
pub fn default_settings<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Ty::Shape(shape) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`http2.getDefaultSettings` answers with an object");
    };
    let sh = b.a.shapes[shape as usize].clone();
    let mut fields: Vec<(usize, Operand)> = Vec::new();
    for s in crate::api::http2::SETTINGS {
        let Some((at, f)) = sh.field(s.name) else {
            return err(b.file, cx.span, format!("the settings object has no `{}`", s.name));
        };
        let o = match s.default {
            crate::api::http2::Value::Num(n) => match f.repr {
                Repr::Int => Operand::Const(Const::Int(n as i64)),
                Repr::F64 => Operand::Const(Const::F64(n.to_bits())),
            },
            crate::api::http2::Value::Bool(t) => Operand::Const(Const::Bool(t)),
        };
        fields.push((at, o));
    }
    fields.sort_by_key(|(i, _)| *i);
    let rv = RValue::Object {
        shape,
        fields: fields.into_iter().map(|(_, o)| o).collect(),
        present: crate::mir::Presence::all(),
        spread: Vec::new(), on_stack: false
    };
    Ok((rv, cx.ty.clone(), cx.repr))
}

pub fn connect<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(host) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`http2.connect` needs a host");
    };
    let (rv, t, r) = b.expr_as(host, &Ty::Str, Repr::F64)?;
    let host = b.materialise(rv, t, r);
    // The same string twice: it is the name the connection is made to and the
    // `:authority` every request on it carries.
    let authority = host.clone();
    let port = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::F64(443f64.to_bits())),
    };
    // The trust anchors, where the program named them. Everything else about
    // the connection is settled: the ALPN list is `h2` and nothing else, and a
    // server that will not speak it is a refusal rather than a fallback, since
    // falling back would answer a session over a protocol this cannot drive.
    let (ca, reject) = tls_options(b, &cx, 2)?;
    let alpn = b.intern("h2");
    let empty = b.intern("");
    let ctx = b.rt_call(
        "ts_tlsctx_new",
        vec![
            Operand::Const(Const::Undef),
            Operand::Const(Const::Undef),
            ca,
            Operand::Const(Const::Str(alpn)),
            reject,
            Operand::Const(Const::Bool(false)),
        ],
        Ty::SecureContext,
        Repr::F64,
    );
    let ctx = b.into_temp(ctx, Ty::SecureContext, Repr::F64);
    let socket = Ty::Promise(Arc::new(Ty::TlsSocket));
    let rv = b.rt_call(
        "ts_tls_connect",
        vec![host, port, ctx, Operand::Const(Const::Str(empty))],
        socket.clone(),
        Repr::F64,
    );
    let handshake = b.into_temp(rv, socket, Repr::F64);
    // The session is made once the handshake has finished, so what the program
    // awaits is one promise rather than two.
    let out = Ty::Promise(Arc::new(Ty::Http2Session));
    let rv = b.rt_call(
        "ts_http2_session_of",
        vec![handshake, authority],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

/// `ca` and `rejectUnauthorized`, which are the two of node's TLS options a
/// connection here reads. The rest belong to a server or to a client
/// certificate, neither of which this makes.
fn tls_options<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    at: usize,
) -> R<(Operand, Operand)> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return Ok((Operand::Const(Const::Undef), Operand::Const(Const::Bool(true))));
    };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(
            b.file,
            cx.span,
            "`http2.connect` takes its options written out at the call, as `{ ca }`",
        );
    };
    let mut ca = Operand::Const(Const::Undef);
    let mut reject = Operand::Const(Const::Bool(true));
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, "TLS options are named, not spread");
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, cx.span, "a TLS option's name has to be written out");
        };
        match name.as_ref() {
            "ca" => {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                ca = b.materialise(rv, t, r);
            }
            "rejectUnauthorized" => {
                let (rv, t, r) = b.expr_as(&p.value, &Ty::Bool, Repr::Int)?;
                reject = b.materialise(rv, t, r);
            }
            other => {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`http2.connect` here reads `ca` and `rejectUnauthorized`, \
                         and this object has a `{other}`"
                    ),
                )
            }
        }
    }
    Ok((ca, reject))
}

/// `http2.getPackedSettings(settings)`, which is six bytes an entry.
///
/// Which entries there are is settled here and not at runtime, whichever way
/// the object arrived: written out at the call, its properties are read where
/// they are written and nothing is built; passed as a value, its layout still
/// names the settings and only the values are loaded. `getDefaultSettings()`
/// straight into this is the second, and it is the call node's own
/// documentation makes first.
///
/// The order is by id and not the order the object wrote them, which is what
/// node's packer does and what a peer reading the payload expects.
///
/// `maxHeaderSize` and `maxHeaderListSize` are one entry, id 6, carrying
/// `maxHeaderSize` where an object wrote both. That is node's own rule and the
/// bytes are node's; what is not reproduced is the process warning node prints
/// where the two differ, which is the divergence `ROADMAP.md` names.
///
/// The range check is the runtime's, because a value need not be a literal,
/// and the limits travel with it rather than living in a second table in C:
/// `api::http2::SETTINGS` is the one list.
pub fn pack_settings<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let out = Ty::TypedArray(crate::ty::Prim::U8B);
    // Each entry as the setting it is and where its value comes from: an
    // expression the call wrote, or a field of the object it was handed.
    enum From<'a> {
        Wrote(&'a Expression<'a>),
        Field { base: LocalId, shape: u32, index: u32, ty: Ty, repr: Repr },
    }
    let mut written: Vec<(&'static crate::api::http2::Setting, From<'a>)> = Vec::new();
    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        if let Expression::ObjectExpression(o) = e.without_parentheses() {
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return err(b.file, cx.span, "`getPackedSettings`' settings are named, not spread");
                };
                let Some(name) = p.key.static_name() else {
                    return err(b.file, cx.span, "a setting's name has to be written out");
                };
                let Some(s) = crate::api::http2::setting(&name) else {
                    return err(b.file, cx.span, format!("`{name}` is not one of HTTP/2's settings"));
                };
                written.push((s, From::Wrote(&p.value)));
            }
        } else {
            let (rv, sty, sr) = b.expr(e)?;
            let src = b.materialise(rv, sty.clone(), sr);
            let Ty::Shape(si) = sty.inner().clone() else {
                return err(
                    b.file,
                    cx.span,
                    format!("`getPackedSettings` takes an object of settings, and this is a `{sty}`"),
                );
            };
            let Some(sh) = b.a.shapes.get(si as usize).cloned() else {
                return err(b.file, cx.span, "unknown object layout");
            };
            b.declared_only("`getPackedSettings`", si, cx.span)?;
            let Some(base) = src.local() else {
                return err(b.file, cx.span, "the settings object has to be in a local");
            };
            for (j, f) in sh.fields.iter().enumerate() {
                let Some(s) = crate::api::http2::setting(&f.name) else {
                    return err(
                        b.file,
                        cx.span,
                        format!("`{}` is not one of HTTP/2's settings", f.name),
                    );
                };
                written.push((
                    s,
                    From::Field {
                        base,
                        shape: si,
                        index: j as u32,
                        ty: f.ty.clone(),
                        repr: f.repr,
                    },
                ));
            }
        }
    }
    // Node packs one entry for the two names that share id 6, carrying
    // `maxHeaderSize` where an object wrote both.
    if written.iter().any(|(s, _)| s.name == "maxHeaderSize") {
        written.retain(|(s, _)| s.name != "maxHeaderListSize");
    }
    // By id, which is the order on the wire: `{ maxFrameSize, enablePush }`
    // goes out as id 2 then id 5 whichever way round it was written.
    written.sort_by_key(|(s, _)| s.id);

    let n = written.len() as f64;
    let buf = b.rt_call(
        "ts_http2_settings_new",
        vec![Operand::Const(Const::F64(n.to_bits()))],
        out.clone(),
        Repr::F64,
    );
    let buf = b.into_temp(buf, out.clone(), Repr::F64);
    for (at, (s, from)) in written.iter().enumerate() {
        let want = s.ty();
        let (rv, got, gr) = match from {
            From::Wrote(e) => {
                let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
                (rv, t, r)
            }
            From::Field { base, shape, index, ty, repr } => (
                RValue::Load(Place::Field {
                    base: *base,
                    index: *index,
                    owner: FieldOwner::Shape(*shape),
                }),
                ty.clone(),
                *repr,
            ),
        };
        // A boolean crosses as the one or the zero the wire carries, which is
        // also the range this entry is checked against.
        let (rv, t, r) = b.convert(rv, got, gr, &Ty::Num, Repr::F64);
        let v = b.materialise(rv, t, r);
        let name = Operand::Const(Const::Str(b.intern(s.name)));
        let call = b.rt_call(
            "ts_http2_settings_put",
            vec![
                buf.clone(),
                Operand::Const(Const::F64((at as f64).to_bits())),
                Operand::Const(Const::F64(f64::from(s.id).to_bits())),
                v,
                Operand::Const(Const::F64(s.min.to_bits())),
                Operand::Const(Const::F64(s.max.to_bits())),
                name,
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(buf), out, Repr::F64))
}
