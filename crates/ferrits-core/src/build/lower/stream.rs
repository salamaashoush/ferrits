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

/// `ReadableStream.from(iterable)`.
///
/// Creates a `ReadableStream<T>` backed lazily by a sync or async iterable
/// (array, set, string, typed array, iterator, generator, async generator, or
/// another `ReadableStream`).
pub fn from<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`ReadableStream.from` needs an iterable or async iterable");
    };
    let (rv, t, r) = b.expr(e)?;
    let elem = crate::api::elem_of(&cx.ty);
    let ops = Operand::Const(Const::ElemOps(elem.clone()));
    match t.inner().clone() {
        Ty::Array(_) => {
            let src = b.materialise(rv, t, r);
            let out = b.rt_call("ts_stream_from_array", vec![src, ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        Ty::Set(se) => {
            let set = b.materialise(rv, t, r);
            b.runtime_array(&se, "streaming a Set", cx.span)?;
            let helper = super::collection::set_snapshot(&se);
            let arr_ty = Ty::Array(se);
            b.used_rt.insert(helper);
            let snap = b.into_temp(b.rt_call_args(helper, vec![set]), arr_ty, Repr::F64);
            let out = b.rt_call("ts_stream_from_array", vec![snap, ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (rv, t, r) = b.convert(rv, t, r, &Ty::Str, Repr::F64);
            let s = b.materialise(rv, t, r);
            let arr_ty = Ty::Array(Arc::new(Ty::Str));
            let chars_rv = b.rt_call("ts_str_chars", vec![s], arr_ty.clone(), Repr::F64);
            let chars = b.into_temp(chars_rv, arr_ty, Repr::F64);
            let out = b.rt_call("ts_stream_from_array", vec![chars, ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        Ty::TypedArray(_) => {
            let ta = b.materialise(rv, t.clone(), r);
            let Some(base) = ta.local() else {
                return err(b.file, cx.span, "`ReadableStream.from` typed array source must be in a local");
            };
            let arr_ty = Ty::Array(Arc::new(elem.clone()));
            let (size, _) = elem.layout(Repr::F64, b.a.target);
            let len = b.into_temp(RValue::Len(ta), Ty::Num, Repr::Int);
            let arr = b.temp(arr_ty.clone(), Repr::F64);
            let alloc = b.rt_call(
                "ts_array_new",
                vec![Operand::Const(Const::Int(size as i64)), len.clone(), ops.clone()],
                arr_ty,
                Repr::F64,
            );
            b.emit(StmtKind::Assign(Place::Local(arr), alloc));
            let idx = b.body.new_temp(Ty::Num, Repr::Int);
            b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
            let head = b.fresh();
            let body_b = b.fresh();
            let exit = b.fresh();
            b.terminate(Term::Goto(head));
            b.start(head);
            let more = b.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            );
            b.terminate(Term::If { cond: more, then: body_b, else_: exit });
            b.start(body_b);
            let val = b.into_temp(
                RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(idx))) }),
                elem,
                Repr::F64,
            );
            b.emit(StmtKind::Assign(
                Place::Index { base: arr, index: Box::new(Operand::Copy(Place::Local(idx))) },
                RValue::Use(val),
            ));
            b.emit(StmtKind::Assign(
                Place::Local(idx),
                RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
            ));
            b.terminate(Term::Goto(head));
            b.start(exit);
            let out = b.rt_call("ts_stream_from_array", vec![Operand::Copy(Place::Local(arr)), ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        Ty::Iter(_) => {
            let src = b.materialise(rv, t, r);
            let out = b.rt_call("ts_stream_from_iter", vec![src, ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        Ty::Gen(..) => {
            let src = b.materialise(rv, t, r);
            let out = b.rt_call("ts_stream_from_gen", vec![src, ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        Ty::AsyncGen(_) => {
            let src = b.materialise(rv, t, r);
            let out = b.rt_call("ts_stream_from_agen", vec![src, ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        Ty::ReadableStream(_) => {
            let src = b.materialise(rv, t, r);
            let out = b.rt_call("ts_stream_from_stream", vec![src, ops], cx.ty.clone(), Repr::F64);
            Ok((out, cx.ty, Repr::F64))
        }
        other => err(
            b.file,
            cx.span,
            format!("`ReadableStream.from` does not support `{}` yet", b.a.show(&other)),
        ),
    }
}
