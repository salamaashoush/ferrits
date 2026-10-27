//! The Streams Standard's `ReadableStream` members that are control flow.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// Two branches over one source.
///
/// The runtime answers an array of
/// two because a tuple is a layout the compiler lays out and it
/// knows nothing about; the pair the signature promises is built
/// here, out of that array.
pub fn tee<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (_, _, _, m_span) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
    let elem = Box::new(crate::api::elem_of(&cx.recv_ty));
            let branch = Ty::ReadableStream(Arc::from(elem));
            let arr_ty = Ty::Array(Arc::new(branch.clone()));
            let rv = b.rt_call("ts_stream_tee", vec![recv], arr_ty.clone(), Repr::F64);
            let arr = b.into_temp(rv, arr_ty, Repr::F64);
            let Some(base) = arr.local() else {
                return err(b.file, m_span, "teeing this expression is not supported yet in the MIR builder");
            };
            let items = vec![branch.clone(), branch.clone()];
            let Some(&shape) = b.a.tuple_shape.get(&items) else {
                return err(b.file, m_span, "this tuple type has no layout");
            };
            let mut fields = Vec::new();
            for i in 0..2 {
                let load = RValue::Load(Place::Index {
                    base,
                    index: Box::new(Operand::Const(Const::Int(i))),
                });
                fields.push(b.into_temp(load, branch.clone(), Repr::F64));
            }
            let pair = Ty::tuple(items);
            Ok((RValue::tuple(shape, fields), pair, Repr::F64))
}

/// What this answers depends on its argument rather than on its
/// receiver, so `infer.rs` decided the type and this only makes the
/// call.
pub fn pipe_through<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (c, ty, repr, m_span) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
            let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return err(b.file, m_span, "`pipeThrough` needs a transform");
            };
            let (rv, aty, arepr) = b.expr(e)?;
            let t = b.materialise(rv, aty.clone(), arepr);
            // Any pair of a readable and a writable is piped through, which
            // is what the Streams Standard asks of the argument: the pipe
            // goes into the one and the other is the answer.
            if !matches!(aty.inner(), Ty::TransformStream(..) | Ty::TextDecoderStream | Ty::TextEncoderStream) {
                let half = |b: &mut Builder<'a>, name: &str| -> R<Operand> {
                    let Some(held) = b.a.data_member(&aty, name) else {
                        return err(b.file, m_span, format!("`pipeThrough` needs a `{name}` on what it pipes through"));
                    };
                    let (rv, ty, repr) = b.member_value(t.clone(), &aty, name, &held)?;
                    Ok(b.materialise(rv, ty, repr))
                };
                let writable = half(b, "writable")?;
                let readable = half(b, "readable")?;
                let pipe = b.rt_call("ts_stream_pipe_into", vec![recv, writable], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(pipe));
                return Ok(b.convert(RValue::Use(readable), ty.clone(), Repr::F64, &ty, repr));
            }
            let rv = b.rt_call("ts_stream_pipe_through", vec![recv, t], ty.clone(), Repr::F64);
            Ok((rv, ty, repr))
}
