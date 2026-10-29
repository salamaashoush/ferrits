//! The members of the socket `node:http`'s server hands out as `req.socket`,
//! and the `(port[, host][, callback])` that server's `listen` takes.
//! `node:net` itself is `lib/node/net.ts`.
//!
//! Registering a listener is not here. `on`, `once` and `off` are the same
//! lookup on every surface that has events, so they live in
//! `src/build/lower/event.rs` and this file adds nothing to them.

use std::sync::Arc;
use super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// `(port[, host][, callback])`, or `{ port, host }` written out with the
    /// callback after it, which `http.Server.listen` takes.
    ///
    /// Node overloads the second argument and there is one rule for reading
    /// which it is: a function written at the call is the callback and
    /// anything else is the host. It has to be the source shape rather than
    /// the type, because the member's declared parameters cannot describe an
    /// argument that is either and so nothing typed it. `tc_net_listen`
    /// in the checker applies the same rule and is the other half of this.
    ///
    /// The host defaults to loopback: a server that answers the whole network
    /// by accident is a worse mistake than one that has to be told to.
    pub(in crate::build) fn port_host_callback(
        &mut self,
        cx: &Cx<'a>,
    ) -> R<(Operand, Operand, Option<Operand>)> {
        let args = &cx.call.arguments;
        let Some(pe) = args.first().and_then(|a| a.as_expression()) else {
            return err(self.file, cx.span, format!("`{}` needs a port", cx.name()));
        };
        let mut host_e = None;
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
        Ok((host, port, cb))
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
