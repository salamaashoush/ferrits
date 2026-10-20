//! `node:tls`, whose options are read at the call.
//!
//! The certificate, the key, the roots and the protocol list are four strings
//! and a flag by the time they reach the runtime, and a key this does not
//! implement is an error naming it rather than one accepted and dropped. That
//! is the same rule `readline.createInterface` follows and for the same
//! reason: a shape is interned per program and the table has no way to spell
//! one.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// What every one of these reads out of its options object.
struct Options {
    cert: Operand,
    key: Operand,
    ca: Operand,
    alpn: Operand,
    reject: Operand,
    servername: Operand,
}

/// The options a TLS call takes, and nothing else.
///
/// `ALPNProtocols` is a string here rather than the array node takes: what the
/// wire carries is a length-prefixed list, and one comma-separated string is
/// that list without an array for the runtime to walk. Both spellings are
/// accepted, because writing the array is what a program ported from node has.
fn read_options<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Options> {
    let mut cert = None;
    let mut key = None;
    let mut ca = None;
    let mut alpn = None;
    let mut reject = None;
    let mut servername = None;
    if let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{}` takes its options written out at the call, as \
                     `{{ cert, key }}`",
                    cx.name()
                ),
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, "TLS options are named, not spread");
            };
            let Some(name) = p.key.static_name() else {
                return err(b.file, cx.span, "a TLS option's name has to be written out");
            };
            match name.as_ref() {
                "cert" => cert = Some(&p.value),
                "key" => key = Some(&p.value),
                "ca" => ca = Some(&p.value),
                "ALPNProtocols" => alpn = Some(&p.value),
                "rejectUnauthorized" => reject = Some(&p.value),
                "servername" => servername = Some(&p.value),
                other => {
                    return err(
                        b.file,
                        cx.span,
                        format!(
                            "`{}` here reads `cert`, `key`, `ca`, `ALPNProtocols`, \
                             `rejectUnauthorized` and `servername`, and this object \
                             has a `{other}`",
                            cx.name()
                        ),
                    )
                }
            }
        }
    }
    let str_or_none = |b: &mut Builder<'a>, e: Option<&'a Expression<'a>>| -> R<Operand> {
        match e {
            None => Ok(Operand::Const(Const::Undef)),
            Some(e) => {
                let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
                Ok(b.materialise(rv, t, r))
            }
        }
    };
    let alpn = match alpn {
        // The array node's own option is, joined here rather than in the
        // runtime: the wire format is one string and the join is a compile-time
        // operation wherever the list is written out.
        Some(e) if matches!(b.node_ty(e.node_id()).inner(), Ty::Array(_)) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Array(Arc::new(Ty::Str)), Repr::F64)?;
            let list = b.materialise(rv, t, r);
            let sep = b.intern(",");
            let rv = b.rt_call(
                "ts_array_join",
                vec![
                    list,
                    Operand::Const(Const::Str(sep)),
                    Operand::Const(Const::Int(
                        crate::rt::elem_kind(&Ty::Str, false) as i64,
                    )),
                ],
                Ty::Str,
                Repr::F64,
            );
            b.into_temp(rv, Ty::Str, Repr::F64)
        }
        other => str_or_none(b, other)?,
    };
    // Node's default is to verify, and turning it off is a decision a program
    // has to write down rather than one it can reach by leaving a key out.
    let reject = match reject {
        None => Operand::Const(Const::Bool(true)),
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Bool, Repr::Int)?;
            b.materialise(rv, t, r)
        }
    };
    Ok(Options {
        cert: str_or_none(b, cert)?,
        key: str_or_none(b, key)?,
        ca: str_or_none(b, ca)?,
        alpn,
        reject,
        servername: str_or_none(b, servername)?,
    })
}

/// The context a `connect` makes for itself, which is a client's: a program
/// that wants one it can hold names `createSecureContext`.
fn context<'a>(b: &mut Builder<'a>, o: Options) -> Operand {
    let rv = b.rt_call(
        "ts_tlsctx_new",
        vec![o.cert, o.key, o.ca, o.alpn, o.reject, Operand::Const(Const::Bool(false))],
        Ty::SecureContext,
        Repr::F64,
    );
    b.into_temp(rv, Ty::SecureContext, Repr::F64)
}

/// `https.createServer({ key, cert })`, which is node's own shape: the
/// certificate is written at the call rather than made into a context first.
///
/// It is the same options `createSecureContext` reads and the same helper
/// builds them, so a program that has a context already can still reach
/// `https.serve`; what this adds is the spelling node's documentation uses.
pub fn https_server<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let o = read_options(b, &cx, 0)?;
    if matches!(o.cert, Operand::Const(Const::Undef)) {
        return err(
            b.file,
            cx.span,
            "`https.createServer` needs a `cert` and a `key`: a server with no certificate has nothing to present",
        );
    }
    let ctx = b.rt_call(
        "ts_tlsctx_new",
        vec![o.cert, o.key, o.ca, o.alpn, o.reject, Operand::Const(Const::Bool(true))],
        Ty::SecureContext,
        Repr::F64,
    );
    let ctx = b.into_temp(ctx, Ty::SecureContext, Repr::F64);
    let rv = b.rt_call("ts_https_create_server", vec![ctx], Ty::HttpServer, Repr::F64);
    Ok((rv, Ty::HttpServer, Repr::F64))
}

pub fn secure_context<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let o = read_options(b, &cx, 0)?;
    // A context carrying a certificate is a server's and one without is a
    // client's, which is the only thing the two differ in here: a server
    // presents and a client verifies.
    let server = !matches!(o.cert, Operand::Const(Const::Undef));
    let rv = b.rt_call(
        "ts_tlsctx_new",
        vec![o.cert, o.key, o.ca, o.alpn, o.reject, Operand::Const(Const::Bool(server))],
        Ty::SecureContext,
        Repr::F64,
    );
    Ok((rv, Ty::SecureContext, Repr::F64))
}

fn port_host<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, default_host: &str) -> R<(Operand, Operand)> {
    let Some(pe) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a port", cx.name()));
    };
    let (rv, t, r) = b.expr_as(pe, &Ty::Num, Repr::F64)?;
    let port = b.materialise(rv, t, r);
    let host = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => {
            let i = b.intern(default_host);
            Operand::Const(Const::Str(i))
        }
    };
    Ok((port, host))
}

pub fn connect<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (port, host) = port_host(b, &cx, "127.0.0.1")?;
    let o = read_options(b, &cx, 2)?;
    if !matches!(o.cert, Operand::Const(Const::Undef)) {
        // A client certificate is a different negotiation and this does not
        // build one, so writing `cert` on a connect is an error rather than an
        // option that is quietly ignored.
        return err(
            b.file,
            cx.span,
            "`tls.connect` here does not present a client certificate: `cert` and \
             `key` are a server's options",
        );
    }
    let servername = o.servername.clone();
    let ctx = context(b, o);
    let out = Ty::Promise(Arc::new(Ty::TlsSocket));
    let rv = b.rt_call(
        "ts_tls_connect",
        vec![host, port, ctx, servername],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

pub fn listen<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (port, host) = port_host(b, &cx, "127.0.0.1")?;
    let out = Ty::Promise(Arc::new(Ty::TlsServer));
    let rv = b.rt_call("ts_listen_async", vec![host, port], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `socket.getPeerCertificate()`, which is nineteen fields built here.
///
/// One accessor per field rather than one call that builds the object: the
/// runtime never names a shape, the id being interning order and varying per
/// program, and a program that reads one field then links one accessor rather
/// than the certificate printer whole.
///
/// Every bit of the presence word is set. Four of the nineteen can be
/// undefined, which is what gives the layout a word at all, and node writes all
/// nineteen keys whether or not the value is undefined: `Object.keys` lists
/// `modulus` on an EC certificate and `JSON.stringify` leaves it out, which are
/// two different questions about the same slot.
pub fn peer_certificate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Ty::Shape(shape) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`getPeerCertificate` answers with an object");
    };
    let sh = b.a.shapes[shape as usize].clone();
    let mut fields: Vec<(usize, Operand)> = Vec::new();
    for (name, kind) in crate::api::tls::CERT_FIELDS {
        let Some((at, f)) = sh.field(name) else {
            return err(b.file, cx.span, format!("the certificate object has no `{name}`"));
        };
        let (helper, extra) = kind.helper(name);
        let mut args = vec![recv.clone()];
        if let Some(x) = extra {
            args.push(Operand::Const(Const::F64(x.to_bits())));
        }
        let (got, gr) = match kind {
            crate::api::tls::CertField::Bool => (Ty::Bool, Repr::Int),
            crate::api::tls::CertField::Num => (Ty::Num, Repr::F64),
            _ => (kind.ty(), Repr::F64),
        };
        let rv = b.rt_call(helper, args, got.clone(), gr);
        let (rv, t, r) = b.convert(rv, got, gr, &f.ty, f.repr);
        let v = b.materialise(rv, t, r);
        fields.push((at, v));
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

/// `tls.checkServerIdentity(host, cert)`, which is the check the handshake
/// already did, run again over a certificate a program has in hand.
///
/// What it reads is `subjectaltname` and the subject's `CN`, which are two
/// fields of the object `getPeerCertificate` answers, so the certificate is
/// passed as those two rather than as the whole object: the runtime would
/// otherwise have to walk a shape, and a shape's id is this program's own.
///
/// Node answers `undefined` where the name matches and an `Error` carrying the
/// reason where it does not, and so does this: `if (err) throw err` is what
/// node's own documentation writes against it.
pub fn check_server_identity<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(host) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`checkServerIdentity` needs a host");
    };
    let Some(cert) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`checkServerIdentity` needs the certificate");
    };
    let (rv, t, r) = b.expr_as(host, &Ty::Str, Repr::F64)?;
    let host = b.materialise(rv, t, r);

    let (rv, sty, sr) = b.expr(cert)?;
    let src = b.materialise(rv, sty.clone(), sr);
    let Ty::Shape(si) = sty.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!(
                "`checkServerIdentity` takes the object `getPeerCertificate()` \
                 answers, and this is a `{sty}`"
            ),
        );
    };
    let Some(sh) = b.a.shapes.get(si as usize).cloned() else {
        return err(b.file, cx.span, "unknown object layout");
    };
    let Some(base) = src.local() else {
        return err(b.file, cx.span, "the certificate has to be in a local");
    };
    let read = |name: &str, want: Ty, b: &mut Builder<'a>| -> Option<Operand> {
        let (at, f) = sh.field(name)?;
        let load = RValue::Load(Place::Field {
            base,
            index: at as u32,
            owner: FieldOwner::Shape(si),
        });
        let (rv, t, r) = b.convert(load, f.ty.clone(), f.repr, &want, Repr::F64);
        Some(b.materialise(rv, t, r))
    };
    let Some(alt) = read("subjectaltname", Ty::Str, b) else {
        return err(
            b.file,
            cx.span,
            "`checkServerIdentity`'s certificate needs a `subjectaltname`, which \
             is what `getPeerCertificate()` answers",
        );
    };
    let Some(subject) = read("subject", Ty::Dict(Arc::new(Ty::Unknown)), b) else {
        return err(
            b.file,
            cx.span,
            "`checkServerIdentity`'s certificate needs a `subject`, which is what \
             `getPeerCertificate()` answers",
        );
    };
    let out = Ty::Opt(Arc::new(Ty::Class("Error".into())), crate::ty::Nullish::UNDEF);
    let rv = b.rt_call("ts_tls_check_identity", vec![host, alt, subject], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}
