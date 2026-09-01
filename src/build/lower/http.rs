//! The `Response` initialiser, whose fields are read at the call rather than
//! laid out as an object.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// A header set: either a `Headers` the program already has, or an object
    /// written out at the call, which becomes one `append` per name.
    ///
    /// `append` rather than `set`, because it is what makes a repeated name
    /// one row joined by a comma; an object literal cannot repeat a key, but a
    /// `Headers` handed in may already hold one.
    ///
    /// One of these for `new Headers(init)` and for `fetch`'s, because they
    /// are one question and a second would be a second answer to it.
    pub(in crate::build) fn header_set(
        &mut self,
        e: &'a Expression<'a>,
        span: Span,
        what: &str,
    ) -> R<Operand> {
        if let Expression::ObjectExpression(o) = e.without_parentheses() {
            let rv = self.rt_call("ts_headers_new", vec![], Ty::Headers, Repr::F64);
            let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return err(self.file, span, format!("`{what}`'s headers are named, not spread"));
                };
                let Some(name) = p.key.static_name() else {
                    return err(self.file, span, "a header's name has to be written out");
                };
                let key = Operand::Const(Const::Str(self.intern(&name)));
                let (rv, t, r) = self.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                let v = self.materialise(rv, t, r);
                let call = self.rt_call(
                    "ts_headers_append",
                    vec![hs.clone(), key, v],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
            }
            return Ok(hs);
        }
        let (rv, t, r) = self.expr(e)?;
        if t.inner() != &Ty::Headers {
            return err(
                self.file,
                span,
                format!(
                    "`{what}`'s headers are a `Headers` or an object written out at \
                     the call, and this is a `{t}`"
                ),
            );
        }
        // A copy, which is what filling a header list from an init is: a
        // program that mutated the one it handed over would otherwise change a
        // request it had already made.
        let from = self.materialise(rv, t, r);
        let rv = self.rt_call("ts_headers_copy", vec![from], Ty::Headers, Repr::F64);
        Ok(self.into_temp(rv, Ty::Headers, Repr::F64))
    }

    /// A boolean field of an options object written out at the call site.
    ///
    /// Every one of these in the standard is a small record of flags, and the
    /// call always writes it as a literal, so reading it here rather than
    /// building an object costs nothing at run time and hands the runtime the
    /// flags it actually wants. Anything else is refused: an options object
    /// computed elsewhere would have to be laid out and read at run time, and
    /// silently ignoring it is how a `fatal` decoder stops being fatal.
    /// `{ status, headers }` at the call site, applied to the response.
    ///
    /// The names were read by `infer.rs` and are read again here rather than
    /// carried, because the two halves of a member are meant to be able to
    /// disagree about nothing: what this walks is the same literal. The values
    /// are ordinary expressions, so a status computed at run time works and a
    /// misspelled option still cannot.
    pub(in crate::build) fn response_init(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Expression::ObjectExpression(o) = init else { return Ok(()) };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            match name.as_ref() {
                "status" => {
                    let (rv, ty, repr) = self.expr(&p.value)?;
                    let v = self.convert(rv, ty, repr, &Ty::Num, Repr::F64);
                    let v = self.materialise(v.0, Ty::Num, Repr::F64);
                    let call =
                        self.rt_call("ts_msg_set_status", vec![res.clone(), v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                "headers" => self.response_init_headers(res, &p.value)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// The header set of an init, as one `set` per name. That is the same
    /// call `response.headers.set` makes, so there is one place the ownership
    /// of a header's bytes is decided rather than two.
    fn response_init_headers(&mut self, res: &Operand, init: &'a Expression<'a>) -> R<()> {
        let Expression::ObjectExpression(o) = init else { return Ok(()) };
        if o.properties.is_empty() {
            return Ok(());
        }
        let rv = self.rt_call("ts_msg_headers", vec![res.clone()], Ty::Headers, Repr::F64);
        let hs = self.into_temp(rv, Ty::Headers, Repr::F64);
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            let key = Operand::Const(Const::Str(self.intern(&name)));
            let (rv, ty, repr) = self.expr(&p.value)?;
            let v = self.materialise(rv, ty, repr);
            let call = self.rt_call(
                "ts_headers_set",
                vec![hs.clone(), key, v],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(call));
        }
        Ok(())
    }
}

/// `http.createServer(requestListener?)`.
///
/// The server exists before it is bound, which is node's shape, and the
/// argument is the same registration `on("request", ...)` makes. Writing it as
/// two members would be two ways to reach one list.
pub fn create_server<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let made = b.rt_call("ts_http_create_server", vec![], Ty::HttpServer, Repr::F64);
    let server = b.into_temp(made, Ty::HttpServer, Repr::F64);
    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let want = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![Ty::IncomingMessage, Ty::ServerResponse],
            ret: Ty::Void,
        }));
        let (crv, ct, cr) = b.expr_as(e, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        // The runtime builds the response it hands over and cannot name the
        // shape of what it built, so the pair that releases a message travels
        // with the registration.
        let ops = Operand::Const(Const::ElemOps(Ty::ServerResponse));
        let call = b.rt_call(
            "ts_http_on_request",
            vec![server.clone(), cb, Operand::Const(Const::F64(0f64.to_bits())), ops],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(server), Ty::HttpServer, Repr::F64))
}

/// `server.listen(port[, host][, callback])`, which answers the server the way
/// node's does and reports the bind through `listening` or the callback.
pub fn listen<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (host, port, cb) = b.port_host_callback(&cx)?;
    if let Some(listener) = cb {
        let call = b.rt_call(
            "ts_http_on_listening",
            vec![
                recv.clone(),
                listener,
                Operand::Const(Const::F64(0f64.to_bits())),
                Operand::Const(Const::ElemOps(Ty::Num)),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_http_listen", vec![recv.clone(), host, port], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::HttpServer, Repr::F64))
}

/// `res.writeHead(status)`, which sets the status and sends nothing: the head
/// goes out when the body is finished, which is what makes one write per
/// response possible.
/// `res.writeHead(status[, statusMessage][, headers])`.
///
/// All three of node's shapes, and the headers are read where they are written
/// rather than laid out as a value: the names are literals, so what crosses is
/// one `set` each. That is the same builder `fetch`'s init and `new Headers`
/// use, which is what keeps the three from disagreeing about what a header
/// set is.
pub fn write_head<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`writeHead` needs a status".to_string());
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let status = b.materialise(rv, t, r);
    let call = b.rt_call("ts_res_status", vec![recv.clone(), status], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));

    // The second argument is a reason phrase or the headers, which is what
    // node tells apart by its type and this tells apart by its type too.
    let mut rest = cx.call.arguments.iter().skip(1).filter_map(|a| a.as_expression());
    let mut headers = None;
    if let Some(second) = rest.next() {
        let is_object = matches!(second.without_parentheses(), Expression::ObjectExpression(_));
        if is_object {
            headers = Some(second);
        } else {
            let (rv, t, r) = b.expr_as(second, &Ty::Str, Repr::F64)?;
            let text = b.materialise(rv, t, r);
            let call = b.rt_call(
                "ts_res_set_status_message",
                vec![recv.clone(), text],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(call));
            headers = rest.next();
        }
    }
    if let Some(e) = headers {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(
                b.file,
                cx.span,
                "`writeHead`'s headers are an object written out at the call, so \
                 that a name it does not have is an error naming it",
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, "`writeHead`'s headers are named, not spread");
            };
            let Some(name) = p.key.static_name() else {
                return err(b.file, cx.span, "a header's name has to be written out");
            };
            let key = Operand::Const(Const::Str(b.intern(&name)));
            let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
            let v = b.materialise(rv, t, r);
            let call = b.rt_call(
                "ts_res_set_header",
                vec![recv.clone(), key, v],
                Ty::Void,
                Repr::Int,
            );
            b.emit(StmtKind::Eval(call));
        }
    }
    // Last, because it reads the headers this call just set: node's head is on
    // the wire by now, so a body whose length nobody declared can only be
    // chunked, and a `content-length` written here counts.
    let call = b.rt_call("ts_res_head_written", vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::ServerResponse, Repr::F64))
}

/// `res.write(chunk)` and `res.end([chunk])`, which take a string or bytes.
///
/// One member each rather than two, because node's is one and the type is what
/// decides: a `Buffer` and a string are the same body written two ways and a
/// handler should not have to spell which.
fn chunk_call<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    e: &'a Expression<'a>,
    recv: Operand,
    as_str: &'static str,
    as_bytes: &'static str,
) -> R<()> {
    let (rv, t, r) = b.expr(e)?;
    let call = match t.inner() {
        Ty::TypedArray(_) => {
            let chunk = b.materialise(rv, t, r);
            b.rt_call(as_bytes, vec![recv, chunk], Ty::Void, Repr::Int)
        }
        _ => {
            let (rv, t, r) = b.convert(rv, t, r, &Ty::Str, Repr::F64);
            let chunk = b.materialise(rv, t, r);
            b.rt_call(as_str, vec![recv, chunk], Ty::Void, Repr::Int)
        }
    };
    let _ = cx;
    b.emit(StmtKind::Eval(call));
    Ok(())
}

pub fn write<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`write` needs something to write");
    };
    chunk_call(b, &cx, e, recv, "ts_res_write", "ts_res_write_bytes")?;
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `res.end([chunk])`, which is what settles the promise the handler answered
/// with and hands the response back to the machinery `serve` already had.
pub fn end<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => chunk_call(b, &cx, e, recv, "ts_res_end_str", "ts_res_end_bytes")?,
        None => {
            let call = b.rt_call("ts_res_end", vec![recv], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
        }
    }
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}
