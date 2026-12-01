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
    // A `String` object answers the primitive it wraps, which is a string
    // `typeof` and `===` read as one. The rest of the time this is the value.
    if b.a.string_objects {
        let rv = b.rt_call("ts_string_primitive", vec![recv], Ty::Str, Repr::F64);
        return Ok(b.convert(rv, Ty::Str, Repr::F64, &ty, repr));
    }
    Ok(b.convert(RValue::Use(recv), Ty::Str, Repr::F64, &ty, repr))
}

/// `normalize`, with a canonical form written at the call taken apart.
///
/// NFC and NFD take `ts_str_canonical`, because their tables are compiled
/// into ICU and the slicer leaves the compatibility forms' table out of a
/// program that never reaches `ts_str_normalize`.
pub fn normalize<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let form = cx.call.arguments.first().and_then(|a| a.as_expression());
    let written = match form {
        None => Some("NFC"),
        Some(Expression::StringLiteral(s)) => Some(s.value.as_str()),
        Some(_) => None,
    };
    let rv = match (written, form) {
        (Some(f @ ("NFC" | "NFD")), _) => {
            let decompose = Operand::Const(Const::Int(i64::from(f == "NFD")));
            b.rt_call("ts_str_canonical", vec![recv, decompose], Ty::Str, Repr::F64)
        }
        (_, Some(form)) => {
            let (rv, t, r) = b.expr_as(form, &Ty::Str, Repr::F64)?;
            let form = b.materialise(rv, t, r);
            b.rt_call("ts_str_normalize", vec![recv, form], Ty::Str, Repr::F64)
        }
        (_, None) => unreachable!("an absent form is NFC"),
    };
    Ok(b.convert(rv, Ty::Str, Repr::F64, &cx.ty, cx.repr))
}
