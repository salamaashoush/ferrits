//! `text`.

use super::super::*;
use super::Cx;

/// `decode(bytes, { stream: true })`. The option is read off the
/// literal here, which is what makes a misspelling an error naming
/// it rather than a default nobody asked for.
pub fn decode<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (c, _, _, m_span) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
            let bytes = match c.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, bty, brepr) = b.expr(e)?;
                    let o = b.materialise(rv, bty.clone(), brepr);
                    b.bytes_of_source(o, &bty, m_span)?
                }
                None => Operand::Const(Const::Undef),
            };
            let opts = c.arguments.get(1).and_then(|a| a.as_expression());
            let stream = b.literal_flag(opts, "stream", m_span)?;
            let rv = b.rt_call(
                "ts_decoder_decode",
                vec![recv, bytes, Operand::Const(Const::Bool(stream))],
                Ty::Str,
                Repr::F64,
            );
            Ok((rv, Ty::Str, Repr::F64))
}

impl<'a> Builder<'a> {
    /// A buffer source as the bytes it covers: a `Uint8Array` is itself, a
    /// buffer is a view of the whole of it, and any other view is one over the
    /// same range of the same buffer, so nothing is copied.
    pub(in crate::build) fn bytes_of_source(&mut self, o: Operand, ty: &Ty, span: Span) -> R<Operand> {
        let bytes = Ty::TypedArray(crate::ty::Prim::U8);
        let held = ty.inner().clone();
        if matches!(held, Ty::Sum(_) | Ty::Union(_)) {
            let answer = bytes.opt();
            let (rv, t, r) = self.dispatch_members(o, &held, answer, Repr::F64, span, |b, value, member| {
                let v = b.bytes_of_source(value, &member, span)?;
                Ok((RValue::Use(v), Ty::TypedArray(crate::ty::Prim::U8), Repr::F64))
            })?;
            return Ok(self.materialise(rv, t, r));
        }
        let view = |b: &mut Self, buffer: Operand, from: Operand, len: Operand, given: i64| {
            let rv = b.rt_call(
                "ts_buffer_view",
                vec![buffer, Operand::Const(Const::Int(1)), from, len, Operand::Const(Const::Int(given))],
                bytes.clone(),
                Repr::F64,
            );
            b.materialise(rv, bytes.clone(), Repr::F64)
        };
        Ok(match held {
            Ty::TypedArray(crate::ty::Prim::U8) | Ty::Undef | Ty::Null => o,
            Ty::ArrayBuffer | Ty::SharedArrayBuffer => {
                let zero = Operand::Const(Const::F64(0f64.to_bits()));
                view(self, o, zero.clone(), zero, 0)
            }
            Ty::TypedArray(_) | Ty::DataView => {
                let buffer = self.rt_call("ts_bytes_buffer", vec![o.clone()], Ty::ArrayBuffer, Repr::F64);
                let buffer = self.materialise(buffer, Ty::ArrayBuffer, Repr::F64);
                let mut range = Vec::new();
                for helper in ["ts_bytes_byte_offset", "ts_bytes_byte_length"] {
                    let n = self.rt_call(helper, vec![o.clone()], Ty::Num, Repr::Int);
                    let n = self.materialise(n, Ty::Num, Repr::Int);
                    range.push(self.into_temp(RValue::Cast { op: CastOp::IntToF64, val: n }, Ty::Num, Repr::F64));
                }
                let len = range.pop().expect("two");
                let from = range.pop().expect("two");
                view(self, buffer, from, len, 1)
            }
            // `ArrayBufferView`, which every view is under: the range it
            // names, read through the view.
            Ty::Iface(shape)
                if ["buffer", "byteOffset", "byteLength"]
                    .iter()
                    .all(|name| self.a.shapes[shape as usize].fields.iter().any(|f| f.name == *name)) =>
            {
                let viewed = Ty::Iface(shape);
                let fields = self.a.shapes[shape as usize].fields.clone();
                let read = |b: &mut Self, name: &str| -> R<(Operand, Ty)> {
                    let ty = fields.iter().find(|f| f.name == name).map(|f| f.ty.clone()).unwrap_or(Ty::Num);
                    let (rv, t, r) = b.member_value(o.clone(), &viewed, name, &ty)?;
                    Ok((b.materialise(rv, t.clone(), r), t))
                };
                let (buffer, bt) = read(self, "buffer")?;
                let mut range = Vec::new();
                for name in ["byteOffset", "byteLength"] {
                    let (n, t) = read(self, name)?;
                    let (rv, t, r) = self.convert(RValue::Use(n), t, Repr::F64, &Ty::Num, Repr::F64);
                    range.push(self.materialise(rv, t, r));
                }
                let len = range.pop().expect("two");
                let from = range.pop().expect("two");
                if matches!(bt.inner(), Ty::Sum(_)) {
                    let (rv, t, r) = self.dispatch_members(buffer, bt.inner(), bytes.clone(), Repr::F64, span, |b, value, _| {
                        Ok((RValue::Use(view(b, value, from.clone(), len.clone(), 1)), bytes.clone(), Repr::F64))
                    })?;
                    self.materialise(rv, t, r)
                } else {
                    view(self, buffer, from, len, 1)
                }
            }
            other => return err(self.file, span, format!("`{other}` is not a buffer source")),
        })
    }
}
