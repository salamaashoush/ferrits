//! The `Response` initialiser, whose fields are read at the call rather than
//! laid out as an object.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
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
pub fn write_head<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`writeHead` needs a status".to_string());
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let status = b.materialise(rv, t, r);
    let call = b.rt_call("ts_res_status", vec![recv.clone(), status], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::ServerResponse, Repr::F64))
}

/// `res.end([chunk])`, which is what settles the promise the handler answered
/// with and hands the response back to the machinery `serve` already had.
pub fn end<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let call = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            let chunk = b.materialise(rv, t, r);
            b.rt_call("ts_res_end_str", vec![recv, chunk], Ty::Void, Repr::Int)
        }
        None => b.rt_call("ts_res_end", vec![recv], Ty::Void, Repr::Int),
    };
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}
