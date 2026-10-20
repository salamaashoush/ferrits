//! `stream`.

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

/// `rs.pipe(ws)`, which answers the destination rather than the source.
///
/// The pipe itself is `pipeTo` on the two web halves, so what this adds is
/// node's answer: `a.pipe(b).pipe(c)` is a chain, and the value it chains on
/// is the one that was written into.
pub fn node_pipe<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let bytes = || Box::new(Ty::TypedArray(crate::ty::Prim::U8B));
    let mut source = cx.receiver(b)?;
    // A duplex is piped out of by its read half and into by its write half,
    // each of which is the stream this pipe already takes.
    if matches!(cx.recv_ty.inner(), Ty::Zlib) {
        let half = b.rt_call("ts_duplex_readable", vec![source], Ty::Readable(Arc::from(bytes())), Repr::F64);
        source = b.materialise(half, Ty::Readable(Arc::from(bytes())), Repr::F64);
    }
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`pipe` needs somewhere to write");
    };
    let (rv, t, r) = b.expr(e)?;
    let whole = matches!(t.inner(), Ty::Zlib);
    let dest = b.materialise(rv, t, r);
    let into = if whole {
        let half = b.rt_call("ts_duplex_writable", vec![dest.clone()], Ty::Writable(Arc::from(bytes())), Repr::F64);
        b.materialise(half, Ty::Writable(Arc::from(bytes())), Repr::F64)
    } else {
        dest.clone()
    };
    let call = b.rt_call("ts_readable_pipe", vec![source, into], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(dest), cx.ty, Repr::F64))
}

/// `Readable.from(xs)`, whose chunk type the rule read off what is walked.
///
/// An array carries its own element operations and a generator its yielded
/// type's, so the runtime needs nothing from the call but the value itself:
/// one helper per kind serves a stream of buffers and one of strings alike. A
/// class is read through the iterator its own member answers, called here.
pub fn readable_from<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Readable.from` needs something to read");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let source = b.materialise(rv, ty.clone(), repr);
    let (source, walked) = match ty.inner() {
        Ty::Class(class) => match b.iteration_method(&source, class, true)? {
            Some((iterator, _, walked)) => (iterator, walked),
            None => (source, ty.clone()),
        },
        _ => (source, ty.clone()),
    };
    let (helper, producer, elem) = match walked.inner() {
        Ty::Array(_) => {
            let rv = b.rt_call("ts_readable_from", vec![source], cx.ty.clone(), Repr::F64);
            return Ok((rv, cx.ty, Repr::F64));
        }
        Ty::Gen(elem, ..) => ("ts_readable_from_gen", crate::infer::ValueProducer::Generator, elem),
        Ty::AsyncGen(elem) => ("ts_readable_from_agen", crate::infer::ValueProducer::Promise, elem),
        other => {
            return err(b.file, cx.span, format!("`Readable.from` cannot read a `{other}`"));
        }
    };
    if let Some(held) = held_otherwise(b, producer, elem) {
        return err(
            b.file,
            cx.span,
            format!(
                "`Readable.from` hands a chunk on as the pointer the generator yielded, and \
                 one typed `{}` here may be holding a `{}`, which is read through a \
                 conversion; annotate the generator with the type it is read as",
                b.a.show(elem),
                b.a.show(&held)
            ),
        );
    }
    let rv = b.rt_call(helper, vec![source], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

/// A type some generator read as yielding `elem` really yields, where reading
/// one as the other is more than reading the same pointer.
///
/// A generator of `A` passed where one of `B` is wanted keeps yielding `A`,
/// and a loop the compiler wrote converts each value as it arrives. The
/// runtime hands the yielded pointer straight to a listener, which is right
/// only where the conversion is the identity: bytes read as bytes, a subclass
/// as its base, a literal string as a string.
fn held_otherwise(b: &Builder<'_>, producer: crate::infer::ValueProducer, elem: &Ty) -> Option<Ty> {
    // An async generator's values go through the slot a promise's do, so
    // the views of both are recorded together; what one may be yielding is
    // what another async generator read as it was yielding.
    let views: Vec<(Ty, Ty)> = match producer {
        crate::infer::ValueProducer::Promise => b.a.generator_views.borrow().iter().cloned().collect(),
        crate::infer::ValueProducer::Generator => b.a.value_views.borrow().iter()
            .filter(|(kind, _, _)| *kind == producer)
            .map(|(_, from, to)| (from.clone(), to.clone()))
            .collect(),
    };
    let mut sources = std::collections::BTreeSet::from([elem.clone()]);
    loop {
        let before = sources.len();
        for (from, to) in views.iter() {
            if sources.contains(to) {
                sources.insert(from.clone());
            }
        }
        if sources.len() == before {
            break;
        }
    }
    sources.into_iter().find(|from| {
        let same_pointer = matches!(
            (from, elem),
            (Ty::TypedArray(_), Ty::TypedArray(_))
                | (Ty::Class(_), Ty::Class(_))
                | (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_), Ty::Str)
        );
        from != elem && *from != Ty::Never && !same_pointer
    })
}

/// `Readable.toWeb(rs)` and `Writable.toWeb(ws)`, each of which hands over the
/// web stream that was underneath rather than wrapping it in a second one.
pub fn readable_to_web<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let s = one_arg(b, &cx, "`Readable.toWeb` needs a stream")?;
    let rv = b.rt_call("ts_readable_to_web", vec![s], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

pub fn writable_to_web<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let s = one_arg(b, &cx, "`Writable.toWeb` needs a stream")?;
    let rv = b.rt_call("ts_node_writable_to_web", vec![s], cx.ty.clone(), Repr::F64);
    Ok((rv, cx.ty, Repr::F64))
}

fn one_arg<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, missing: &str) -> R<Operand> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, missing);
    };
    let (rv, t, r) = b.expr(e)?;
    Ok(b.materialise(rv, t, r))
}

/// `pipeline(source, destination, callback)`, which answers the destination
/// the way `pipe` does: what a program goes on listening to is the stream that
/// was written into.
pub fn pipeline<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let mut args = Vec::new();
    for (i, want) in [
        Ty::Readable(Arc::new(Ty::TypedArray(crate::ty::Prim::U8B))),
        Ty::Writable(Arc::new(Ty::TypedArray(crate::ty::Prim::U8B))),
        Ty::Fn(Arc::new(crate::ty::FnTy::new(
            vec![Ty::Class("Error".into()).opt()],
            Ty::Void,
        ))),
    ]
    .into_iter()
    .enumerate()
    {
        let Some(e) = cx.call.arguments.get(i).and_then(|a| a.as_expression()) else {
            return err(b.file, cx.span, "`pipeline` takes a source, a destination and a callback");
        };
        let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
        args.push(b.materialise(rv, t, r));
    }
    let dest = args[1].clone();
    let call = b.rt_call("ts_stream_pipeline", args, Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(dest), cx.ty, Repr::F64))
}

/// `stream/promises`'s `finished`, which takes either half.
///
/// A `Readable` and a `Writable` are two types here and node's member takes
/// either, so which helper it is comes from the argument rather than from the
/// line: the same shape `Intl`'s locale lists have, and for the same reason.
/// Anything else is an error naming what the two are.
pub fn finished<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let out = Ty::Promise(Arc::new(Ty::Void));
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`finished` needs a stream");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let helper = match ty.inner() {
        Ty::Readable(_) => "ts_readable_finished",
        Ty::Writable(_) => "ts_writable_finished",
        other => {
            return err(
                b.file,
                cx.span,
                format!("`finished` takes a `Readable` or a `Writable`, found `{other}`"),
            )
        }
    };
    let value = b.materialise(rv, ty, repr);
    let rv = b.rt_call(helper, vec![value], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}
