//! `node:net`'s own members: the server, the client, and the two whose
//! optional tail node overloads.
//!
//! Registering a listener is not here. `on`, `once` and `off` are the same
//! lookup on every surface that has events, so they live in
//! `src/build/lower/event.rs` and this file adds nothing to them.

use std::sync::Arc;
use super::*;
use super::Cx;

/// `net.createServer(listener?)`, which is the server plus the one
/// registration node lets you write as an argument.
///
/// A `Custom` lowering rather than a table line because the argument is
/// optional and, when it is there, is the same store `on("connection", ...)`
/// makes. Writing it as two members would be two ways to reach one field.
pub fn create_server<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let made = b.rt_call("ts_net_create_server", vec![], Ty::NetServer, Repr::F64);
    let server = b.into_temp(made, Ty::NetServer, Repr::F64);
    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::NetSocket], Ty::Void)));
        let (crv, ct, cr) = b.expr_as(e, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            "ts_server_on_connection",
            vec![server.clone(), cb],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(server), Ty::NetServer, Repr::F64))
}

/// `server.listen(port[, host][, callback])`, which answers the server rather
/// than a promise.
///
/// Node's does, so this does: registrations chain off it and a program waits
/// for the bind through the callback or through `on("listening")`, both of
/// which are the same slot. Answering a promise instead would have been the
/// more convenient shape and a different API from the one it is named after.
///
/// A `Custom` lowering because the callback is optional and, when it is there,
/// is the same store `on("listening", ...)` makes.
pub fn listen<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (host, port, cb) = b.port_host_callback(&cx)?;
    if let Some(listener) = cb {
        let call = b.rt_call(
            "ts_server_on_listening",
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
    let call = b.rt_call(
        "ts_server_listen",
        vec![recv.clone(), host, port],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::NetServer, Repr::F64))
}

/// `net.connect(port[, host][, connectListener])` and `createConnection`,
/// which node makes the same function under two names.
///
/// The socket comes back before it is connected, which is the whole difference
/// from `net/promises`: there the promise is the report and here the `connect`
/// event is. A listener passed here is registered for that event, which is
/// what node's third argument does.
pub fn connect<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (host, port, cb, extra) = b.socket_arguments(&cx)?;
    let made = b.rt_call("ts_net_connect", vec![host, port], Ty::NetSocket, Repr::F64);
    let sock = b.into_temp(made, Ty::NetSocket, Repr::F64);
    // `noDelay`, `keepAlive` and `timeout` written in the options are the
    // same calls the members make, made here before anything else.
    for (helper, mut args) in extra {
        let mut argv = vec![sock.clone()];
        argv.append(&mut args);
        let call = b.rt_call(helper, argv, Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    }
    if let Some(listener) = cb {
        let call = b.rt_call(
            "ts_socket_on_connect",
            vec![
                sock.clone(),
                listener,
                Operand::Const(Const::F64(0f64.to_bits())),
                Operand::Const(Const::ElemOps(Ty::Num)),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(sock), Ty::NetSocket, Repr::F64))
}

/// A socket call's arguments read: the host, the port, the callback where
/// one was written, and the settings an options object carried, each as the
/// helper and its arguments to make on the socket once it exists.
pub(in crate::build) type SocketArguments =
    (Operand, Operand, Option<Operand>, Vec<(&'static str, Vec<Operand>)>);

impl<'a> Builder<'a> {
    /// `(port[, host][, callback])`, which `net.connect`, `net.Server.listen`
    /// and `http.Server.listen` all take.
    ///
    /// Node overloads the second argument and there is one rule for reading
    /// which it is: a function written at the call is the callback and
    /// anything else is the host. It has to be the source shape rather than
    /// the type, because the member's declared parameters cannot describe an
    /// argument that is either and so nothing typed it. `tc_port_host_callback`
    /// in the checker applies the same rule and is the other half of this.
    ///
    /// The host defaults to loopback, which is `net`'s choice and not node's:
    /// a server that answers the whole network by accident is a worse mistake
    /// than one that has to be told to.
    pub(in crate::build) fn port_host_callback(
        &mut self,
        cx: &Cx<'a>,
    ) -> R<(Operand, Operand, Option<Operand>)> {
        let (host, port, cb, _) = self.socket_arguments(cx)?;
        Ok((host, port, cb))
    }

    /// The same, plus node's other spelling: `{ port, host, ... }` written
    /// out as the first argument, whose remaining fields come back as calls
    /// to make on the socket once it exists.
    pub(in crate::build) fn socket_arguments(&mut self, cx: &Cx<'a>) -> R<SocketArguments> {
        let args = &cx.call.arguments;
        let Some(pe) = args.first().and_then(|a| a.as_expression()) else {
            return err(self.file, cx.span, format!("`{}` needs a port", cx.name()));
        };
        let mut host_e = None;
        let mut extra: Vec<(&'static str, Vec<Operand>)> = Vec::new();
        let port = if let Expression::ObjectExpression(o) = pe.without_parentheses() {
            let mut port = None;
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return err(self.file, cx.span, format!("`{}`'s options are named, not spread", cx.name()));
                };
                let Some(name) = p.key.static_name() else {
                    return err(self.file, cx.span, "an option's name has to be written out");
                };
                match name.as_ref() {
                    "port" => {
                        let (rv, t, r) = self.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                        port = Some(self.materialise(rv, t, r));
                    }
                    "host" => host_e = Some(&p.value),
                    "noDelay" => {
                        let (rv, t, r) = self.expr_as(&p.value, &Ty::Bool, Repr::Int)?;
                        let v = self.materialise(rv, t, r);
                        extra.push(("ts_socket_set_no_delay", vec![v]));
                    }
                    "keepAlive" => {
                        let (rv, t, r) = self.expr_as(&p.value, &Ty::Bool, Repr::Int)?;
                        let v = self.materialise(rv, t, r);
                        extra.push(("ts_socket_set_keep_alive", vec![v, Operand::Const(Const::F64(0f64.to_bits()))]));
                    }
                    "keepAliveInitialDelay" => {
                        let (rv, t, r) = self.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                        let v = self.materialise(rv, t, r);
                        extra.push(("ts_socket_set_keep_alive", vec![Operand::Const(Const::Bool(true)), v]));
                    }
                    "timeout" => {
                        let (rv, t, r) = self.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                        let v = self.materialise(rv, t, r);
                        extra.push(("ts_socket_set_timeout", vec![v]));
                    }
                    other => {
                        return err(self.file, cx.span, format!("`{}` does not read a `{other}` option", cx.name()));
                    }
                }
            }
            let Some(port) = port else {
                return err(self.file, cx.span, format!("`{}` needs a `port` in its options", cx.name()));
            };
            port
        } else {
            let (rv, t, r) = self.expr_as(pe, &Ty::Num, Repr::F64)?;
            self.materialise(rv, t, r)
        };

        let mut cb_e = None;
        for a in args.iter().skip(1) {
            let Some(e) = a.as_expression() else { continue };
            if matches!(
                e,
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
            ) {
                cb_e = Some(e);
            } else {
                host_e = Some(e);
            }
        }
        let host = match host_e {
            Some(e) => {
                let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
                self.materialise(rv, t, r)
            }
            None => Operand::Const(Const::Str(self.intern("127.0.0.1"))),
        };
        let cb = match cb_e {
            Some(e) => {
                let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![], Ty::Void)));
                let (crv, ct, cr) = self.expr_as(e, &want, Repr::F64)?;
                Some(self.materialise(crv, ct, cr))
            }
            None => None,
        };
        Ok((host, port, cb, extra))
    }
}

/// `socket.setTimeout(ms[, callback])`, whose callback is a one-time
/// `timeout` listener, which is what node registers it as.
pub fn set_timeout<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`setTimeout` needs a time in milliseconds");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    let ms = b.materialise(rv, t, r);
    if let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let Some(ev) = crate::api::event::find("net.Socket.prototype", "timeout", false) else {
            return err(b.file, cx.span, "`net.Socket` has no `timeout` event");
        };
        let want = crate::api::event::listener_ty_built(b.a, ev, &cx.recv_ty);
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            ev.set,
            vec![
                recv.clone(),
                cb,
                Operand::Const(Const::F64(1f64.to_bits())),
                Operand::Const(Const::ElemOps(Ty::Num)),
            ],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_socket_set_timeout", vec![recv.clone(), ms], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
}

/// The chunk `write` and `end` take: a string, sent as UTF-8, or bytes.
fn socket_chunk<'a>(b: &mut Builder<'a>, recv: &Operand, e: &'a Expression<'a>) -> R<Operand> {
    let (rv, t, r) = b.expr(e)?;
    let helper = match t.inner() {
        Ty::TypedArray(_) => "ts_socket_write_now",
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_socket_write_str",
        other => {
            return err(b.file, e.span(), format!("a socket writes a string or bytes, and this is a `{other}`"));
        }
    };
    let v = b.materialise(rv, t, r);
    let rv = b.rt_call(helper, vec![recv.clone(), v], Ty::Bool, Repr::Int);
    Ok(b.into_temp(rv, Ty::Bool, Repr::Int))
}

/// `socket.write(data[, callback])`.
pub fn write<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`write` needs something to write");
    };
    let went = socket_chunk(b, &recv, e)?;
    if let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![], Ty::Void)));
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call("ts_socket_write_callback", vec![recv, went.clone(), cb], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
    }
    Ok((RValue::Use(went), Ty::Bool, Repr::Int))
}

/// `socket.end([data][, callback])`: the callback is a one-time `finish`
/// listener, which is what node registers it as.
pub fn end<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let args: Vec<&'a Expression<'a>> = cx.call.arguments.iter().filter_map(|a| a.as_expression()).collect();
    let is_fn = |e: &Expression<'a>| matches!(e, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_));
    let (data, cb) = match args.as_slice() {
        [] => (None, None),
        [one] if is_fn(one) => (None, Some(*one)),
        [one] => (Some(*one), None),
        [d, c] => (Some(*d), Some(*c)),
        _ => return err(b.file, cx.span, "`end` takes at most data and a callback"),
    };
    if let Some(e) = data {
        let _ = socket_chunk(b, &recv, e)?;
    }
    if let Some(cbe) = cb {
        let Some(ev) = crate::api::event::find("net.Socket.prototype", "finish", false) else {
            return err(b.file, cx.span, "`net.Socket` has no `finish` event");
        };
        let want = crate::api::event::listener_ty_built(b.a, ev, &cx.recv_ty);
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cbv = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            ev.set,
            vec![recv.clone(), cbv, Operand::Const(Const::F64(1f64.to_bits())), Operand::Const(Const::ElemOps(Ty::Num))],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_socket_end_now", vec![recv], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `server.close([callback])`, where the callback is a one-time `close`
/// listener, as `http.Server`'s is.
pub fn close<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    if let Some(cbe) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let Some(ev) = crate::api::event::find("net.Server.prototype", "close", false) else {
            return err(b.file, cx.span, "`net.Server` has no `close` event");
        };
        let want = crate::api::event::listener_ty_built(b.a, ev, &cx.recv_ty);
        let (crv, ct, cr) = b.expr_as(cbe, &want, Repr::F64)?;
        let cb = b.materialise(crv, ct, cr);
        let call = b.rt_call(
            ev.set,
            vec![recv.clone(), cb, Operand::Const(Const::F64(1f64.to_bits())), Operand::Const(Const::ElemOps(Ty::Num))],
            Ty::Void,
            Repr::Int,
        );
        b.emit(StmtKind::Eval(call));
    }
    let call = b.rt_call("ts_socket_destroy", vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), cx.recv_ty.clone(), cx.repr))
}
