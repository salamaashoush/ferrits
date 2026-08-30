//! `string`.

use super::super::*;
use super::Cx;

/// A string is already itself. These two are in the table for their
/// signatures and lower to the receiver, because a helper that took
/// a reference and handed the same one back would be a call for
/// nothing.
pub fn identity<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (_, ty, repr, _) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
            Ok(b.convert(RValue::Use(recv), Ty::Str, Repr::F64, &ty, repr))
}
