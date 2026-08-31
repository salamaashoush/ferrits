//! Node's `Buffer`, whose one lowering is the question the runtime cannot
//! answer.

use super::super::*;
use super::Cx;

/// `Buffer.isBuffer(x)`.
///
/// A `Buffer` and a `Uint8Array` are one object at run time: the same
/// `TsArray` with a one-byte element, and nothing in it says which surface a
/// program reached it through. So the answer is the argument's static type,
/// which is the whole of what the distinction is.
pub fn is_buffer<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Buffer.isBuffer` needs a value");
    };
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
