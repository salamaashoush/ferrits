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
                    b.materialise(rv, bty, brepr)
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
