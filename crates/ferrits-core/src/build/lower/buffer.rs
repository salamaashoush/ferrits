//! Node's `Buffer`, whose one lowering is the question the runtime cannot
//! answer.

use std::sync::Arc;
use super::super::*;
use super::Cx;

pub fn is_view<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`ArrayBuffer.isView` needs a value");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let value = b.into_temp(rv, ty.clone(), repr);
    let answer = b.array_buffer_view_test(value, &ty);
    Ok((RValue::Use(answer), Ty::Bool, Repr::Int))
}

impl Builder<'_> {
    pub(in crate::build) fn array_buffer_view_test(&mut self, value: Operand, ty: &Ty) -> Operand {
        if matches!(ty.inner(), Ty::Iface(_)) {
            let (rv, ty, repr) = self.convert(RValue::Use(value), ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let value = self.into_temp(rv, ty.clone(), repr);
            return self.array_buffer_view_test(value, &ty);
        }
        let Some(slots) = self.a.tagged_slots(ty.inner()) else {
            if !matches!(ty.inner(), Ty::TypedArray(_) | Ty::DataView) {
                return Operand::Const(Const::Bool(false));
            }
            return if ty.is_opt() {
                let absent = self.is_nullish(value, ty);
                self.into_temp(RValue::Unary(UnOp::Not, absent), Ty::Bool, Repr::Int)
            } else { Operand::Const(Const::Bool(true)) };
        };
        let mut answer = Operand::Const(Const::Bool(false));
        for (member, slot, tag) in slots {
            let test = match member {
                Ty::Described => RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::ArrayBufferView, tag },
                Ty::Iface(_) => {
                    let result = self.temp(Ty::Bool, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(result), RValue::Use(Operand::Const(Const::Bool(false)))));
                    let seen = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
                    let matches = self.into_temp(
                        RValue::Binary(BinOp::Eq, seen, Operand::Const(Const::Int(i64::from(tag)))), Ty::Bool, Repr::Int);
                    let (have, done) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: matches, then: have, else_: done });
                    self.start(have);
                    let witness = self.into_temp(RValue::SumGet { value: value.clone(), ty: member.clone(), slot },
                        member.clone(), Repr::F64);
                    let actual = self.array_buffer_view_test(witness, &member);
                    self.emit(StmtKind::Assign(Place::Local(result), RValue::Use(actual)));
                    self.terminate(Term::Goto(done));
                    self.start(done);
                    RValue::Use(Operand::Copy(Place::Local(result)))
                }
                Ty::TypedArray(_) | Ty::DataView => {
                    let seen = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
                    RValue::Binary(BinOp::Eq, seen, Operand::Const(Const::Int(i64::from(tag))))
                }
                _ => continue,
            };
            let test = self.into_temp(test, Ty::Bool, Repr::Int);
            answer = self.into_temp(RValue::Binary(BinOp::BitOr, answer, test), Ty::Bool, Repr::Int);
        }
        answer
    }
}

/// `Buffer.isBuffer(x)`.
///
/// A `Buffer` and a `Uint8Array` are one object at run time: the same
/// `TsArray` with a one-byte element, and nothing in it says which surface a
/// program reached it through. So the answer is the argument's static type,
/// which is the whole of what the distinction is, and for a tagged value the
/// type its box records, which is the static type it went in as.
pub fn is_buffer<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Buffer.isBuffer` needs a value");
    };
    let held = b.node_ty(e.node_id());
    if matches!(held.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_)) {
        let (rv, t, r) = b.expr(e)?;
        let value = b.into_temp(rv, t.clone(), r);
        let buffer = Ty::TypedArray(crate::ty::Prim::U8B);
        return Ok(match b.narrow_test(&value, &t, &buffer) {
            Some(is) => (RValue::Use(is), Ty::Bool, Repr::Int),
            None => (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int),
        });
    }
    let is = b.a.ty.get(&e.node_id()).map(Ty::inner)
        == Some(&Ty::TypedArray(crate::ty::Prim::U8B));
    // The argument is still evaluated: `Buffer.isBuffer(f())` calls `f`. It
    // lands in a local rather than being materialised in place, because a
    // value nothing reads is what tells the release pass to let it go, and an
    // rvalue evaluated where it stands has nowhere for the reference to sit.
    let (rv, t, r) = b.expr(e)?;
    let _ = b.into_temp(rv, t, r);
    Ok((RValue::Use(Operand::Const(Const::Bool(is))), Ty::Bool, Repr::Int))
}

/// `Buffer.from(...)`, whose four sources are four argument lists.
///
/// A string at an encoding, a list of numbers each taken modulo 256, another
/// view whose elements are converted the same way, and an `ArrayBuffer`, which
/// is the one that shares rather than copies: node's `Buffer.from(ab).buffer`
/// is `ab` itself, and a write through either is visible through the other.
pub fn from<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let out = Ty::TypedArray(crate::ty::Prim::U8B);
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Buffer.from` needs something to read");
    };
    let src_ty = b.node_ty(e.node_id()).inner().clone();
    match src_ty {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            let text = b.materialise(rv, t, r);
            let enc = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(x) => {
                    let want = crate::api::buffer::enc_ty();
                    let (rv, t, r) = b.expr_as(x, &want, Repr::F64)?;
                    b.materialise(rv, t, r)
                }
                None => {
                    let i = b.intern("utf8");
                    Operand::Const(Const::Str(i))
                }
            };
            let rv = b.rt_call("ts_buf_from_str", vec![text, enc], out.clone(), Repr::F64);
            Ok((rv, out, Repr::F64))
        }
        // The bytes themselves, shared. Node answers a view over the buffer it
        // was handed rather than a copy of it, so `b.buffer === ab`.
        Ty::ArrayBuffer => {
            let (rv, t, r) = b.expr(e)?;
            let buf = b.materialise(rv, t, r);
            let offset = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(x) => {
                    let (rv, t, r) = b.expr_as(x, &Ty::Num, Repr::F64)?;
                    b.materialise(rv, t, r)
                }
                None => Operand::Const(Const::F64(0f64.to_bits())),
            };
            let given = cx.call.arguments.len() > 2;
            let length = match cx.call.arguments.get(2).and_then(|a| a.as_expression()) {
                Some(x) => {
                    let (rv, t, r) = b.expr_as(x, &Ty::Num, Repr::F64)?;
                    b.materialise(rv, t, r)
                }
                None => Operand::Const(Const::F64(0f64.to_bits())),
            };
            let rv = b.rt_call(
                "ts_buffer_view",
                vec![
                    buf,
                    Operand::Const(Const::Int(1)),
                    offset,
                    length,
                    Operand::Const(Const::Bool(given)),
                ],
                out.clone(),
                Repr::F64,
            );
            Ok((rv, out, Repr::F64))
        }
        // A list of numbers, each stored the way a `Uint8Array` stores one:
        // `Buffer.from([300, -1])` is `<Buffer 2c ff>`.
        Ty::Array(_) => {
            let want = Ty::Array(Arc::new(Ty::Num));
            let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
            let src = b.materialise(rv, t, r);
            let src_int = b.a.elem_repr(&Ty::Num) == Repr::Int;
            let rv = b.rt_call(
                "ts_bytes_from_array",
                vec![
                    src,
                    Operand::Const(Const::Int(1)),
                    Operand::Const(Const::Int(crate::ty::Prim::U8B.tag())),
                    Operand::Const(Const::Bool(src_int)),
                ],
                out.clone(),
                Repr::F64,
            );
            Ok((rv, out, Repr::F64))
        }
        // Another view, copied. A one-byte width is the same bytes either way
        // and is a `memmove`; anything wider converts each element the way a
        // store at this width converts, which is what node does.
        Ty::TypedArray(p) => {
            let (rv, t, r) = b.expr(e)?;
            let src = b.materialise(rv, t, r);
            let len = b.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);
            let len = b.coerce(len, Ty::Num, Repr::Int, Repr::F64);
            let rv = b.rt_call("ts_buf_alloc_unsafe", vec![len], out.clone(), Repr::F64);
            let dst = b.into_temp(rv, out.clone(), Repr::F64);
            let zero = Operand::Const(Const::F64(0f64.to_bits()));
            let call = if p.size() == 1 {
                b.rt_call("ts_bytes_set", vec![dst.clone(), src, zero], Ty::Void, Repr::Int)
            } else {
                b.rt_call(
                    "ts_bytes_set_wide",
                    vec![
                        dst.clone(),
                        src,
                        zero,
                        Operand::Const(Const::Int(crate::ty::Prim::U8B.tag())),
                        Operand::Const(Const::Int(p.tag())),
                    ],
                    Ty::Void,
                    Repr::Int,
                )
            };
            b.emit(StmtKind::Eval(call));
            Ok((RValue::Use(dst), out, Repr::F64))
        }
        other => err(
            b.file,
            cx.span,
            format!(
                "`Buffer.from` takes a string, a list of numbers, another view or an \
                 `ArrayBuffer`, and this is a `{other}`"
            ),
        ),
    }
}

/// `buf.write(s, offset?, length?, encoding?)`, where the numbers come first
/// and a string ends them: `write(s, "utf16le")` writes at zero.
pub fn write<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(recv) = cx.recv.clone() else {
        return err(b.file, cx.span, "`write` needs the buffer it writes into");
    };
    let Some(text) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`write` needs the string to write");
    };
    let (rv, t, r) = b.expr_as(text, &Ty::Str, Repr::F64)?;
    let text = b.materialise(rv, t, r);
    let mut numbers = Vec::new();
    let mut encoding = None;
    for arg in cx.call.arguments.iter().skip(1) {
        let Some(e) = arg.as_expression() else {
            return err(b.file, cx.span, "`write` takes no spread");
        };
        if b.node_ty(e.node_id()).inner().widen_lits() == Ty::Str {
            let want = crate::api::buffer::enc_ty();
            let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
            encoding = Some(b.materialise(rv, t, r));
        } else {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            numbers.push(b.materialise(rv, t, r));
        }
    }
    let offset = numbers.first().cloned().unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
    let length = numbers.get(1).cloned().unwrap_or(Operand::Const(Const::F64(f64::INFINITY.to_bits())));
    let encoding = encoding.unwrap_or_else(|| Operand::Const(Const::Str(b.intern("utf8"))));
    let rv = b.rt_call("ts_buf_write", vec![recv, text, offset, length, encoding], Ty::Num, Repr::Int);
    Ok(b.convert(rv, Ty::Num, Repr::Int, &cx.ty, cx.repr))
}

pub fn index_of<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let rv = search(b, &cx, false)?;
    Ok(b.convert(rv, Ty::Num, Repr::F64, &cx.ty, cx.repr))
}

pub fn last_index_of<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let rv = search(b, &cx, true)?;
    Ok(b.convert(rv, Ty::Num, Repr::F64, &cx.ty, cx.repr))
}

pub fn includes<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let rv = search(b, &cx, false)?;
    let at = b.into_temp(rv, Ty::Num, Repr::F64);
    let found = RValue::Binary(BinOp::Ge, at, Operand::Const(Const::F64(0f64.to_bits())));
    Ok(b.convert(found, Ty::Bool, Repr::Int, &cx.ty, cx.repr))
}

/// The value sought, the offset and the encoding, handed to the helper for
/// the kind of value it is. An absent offset is `NaN`, which is what tells
/// the runtime to search the whole buffer from the end the direction starts at.
fn search<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, last: bool) -> R<RValue> {
    let Some(recv) = cx.recv.clone() else {
        return err(b.file, cx.span, "`indexOf` needs the buffer it searches");
    };
    let mut args = cx.call.arguments.iter().map(|a| a.as_expression());
    let Some(Some(value)) = args.next() else {
        return err(b.file, cx.span, "`indexOf` needs the value to look for");
    };
    let mut offset = Operand::Const(Const::F64(f64::NAN.to_bits()));
    let mut encoding = Operand::Const(Const::Str(b.intern("utf8")));
    for e in args {
        let Some(e) = e else { return err(b.file, cx.span, "`indexOf` takes no spread") };
        if b.node_ty(e.node_id()).inner().widen_lits() == Ty::Str {
            let want = crate::api::buffer::enc_ty();
            let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
            encoding = b.materialise(rv, t, r);
        } else {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            offset = b.materialise(rv, t, r);
        }
    }
    let last = Operand::Const(Const::Int(i64::from(last)));
    let sought = b.node_ty(value.node_id()).inner().widen_lits();
    Ok(match sought {
        Ty::Str => {
            let (rv, t, r) = b.expr_as(value, &Ty::Str, Repr::F64)?;
            let s = b.materialise(rv, t, r);
            b.rt_call("ts_buf_index_of_str", vec![recv, s, offset, encoding, last], Ty::Num, Repr::F64)
        }
        Ty::TypedArray(p) => {
            let (rv, t, r) = b.expr_as(value, &Ty::TypedArray(p), Repr::F64)?;
            let bytes = b.materialise(rv, t, r);
            b.rt_call("ts_buf_index_of_bytes", vec![recv, bytes, offset, last], Ty::Num, Repr::F64)
        }
        _ => {
            let (rv, t, r) = b.expr_as(value, &Ty::Num, Repr::F64)?;
            let byte = b.materialise(rv, t, r);
            b.rt_call("ts_buf_index_of_byte", vec![recv, byte, offset, last], Ty::Num, Repr::F64)
        }
    })
}
