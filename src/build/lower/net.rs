//! `node:net`'s own members: the server, the client, and the two whose
//! optional tail node overloads.
//!
//! Registering a listener is not here. `on`, `once` and `off` are the same
//! lookup on every surface that has events, so they live in
//! `src/build/lower/event.rs` and this file adds nothing to them.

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
        let want = Ty::Fn(Box::new(crate::ty::FnTy {
            params: vec![Ty::NetSocket],
            ret: Ty::Void,
        }));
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
    let (host, port, cb) = b.port_host_callback(&cx)?;
    let made = b.rt_call("ts_net_connect", vec![host, port], Ty::NetSocket, Repr::F64);
    let sock = b.into_temp(made, Ty::NetSocket, Repr::F64);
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
        let args = &cx.call.arguments;
        let Some(pe) = args.first().and_then(|a| a.as_expression()) else {
            return err(self.file, cx.span, format!("`{}` needs a port", cx.name()));
        };
        let (rv, t, r) = self.expr_as(pe, &Ty::Num, Repr::F64)?;
        let port = self.materialise(rv, t, r);

        let mut host_e = None;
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
                let want =
                    Ty::Fn(Box::new(crate::ty::FnTy { params: vec![], ret: Ty::Void }));
                let (crv, ct, cr) = self.expr_as(e, &want, Repr::F64)?;
                Some(self.materialise(crv, ct, cr))
            }
            None => None,
        };
        Ok((host, port, cb))
    }
}
