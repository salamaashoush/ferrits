//! `Atomics`, whose first argument decides which helper the call becomes.
//!
//! Every member here is `Custom` for one reason: what an engine has to check
//! at the call, that the argument is an integer typed array, is a type this
//! compiler already knows, and the width and signedness it carries are what
//! the helper needs to be told. So the check is a refusal naming the type and
//! the kind is a constant the call site writes.

use super::super::*;
use super::Cx;

/// Which element a view holds, as `runtime/atomics.c` numbers them.
///
/// The six integer widths `Atomics` takes and nothing else. `Uint8ClampedArray`
/// is absent because the specification excludes it, and every float width and
/// the `BigInt64Array` pair because their element is not a `number` this
/// helper could carry.
fn kind_of(ty: &Ty) -> Option<i64> {
    let Ty::TypedArray(p) = ty else { return None };
    Some(match p {
        crate::ty::Prim::I8 => 0,
        // `Buffer` is a `Uint8Array` by every runtime measure, and node's
        // `Atomics` takes one for that reason.
        crate::ty::Prim::U8 | crate::ty::Prim::U8B => 1,
        crate::ty::Prim::I16 => 2,
        crate::ty::Prim::U16 => 3,
        crate::ty::Prim::I32 => 4,
        crate::ty::Prim::U32 => 5,
        _ => return None,
    })
}

/// The array, evaluated, and the kind constant that goes beside it.
fn view<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<(Operand, Operand)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`Atomics.{}` needs a typed array", cx.name()));
    };
    let (rv, ty, repr) = b.expr(e)?;
    // A module binding the check stage narrowed past `undefined`, which the
    // value is still held as here: it is looked at where node would refuse it.
    let (rv, ty) = if ty.is_opt() && kind_of(ty.inner()).is_some() {
        let held = b.materialise(rv, ty.clone(), repr);
        b.assert_present(held.clone(), &ty);
        (RValue::Use(held), ty.inner().clone())
    } else {
        (rv, ty)
    };
    let Some(kind) = kind_of(&ty) else {
        return err(
            b.file,
            e.span(),
            format!(
                "`Atomics.{}` takes an `Int8Array`, `Uint8Array`, `Int16Array`, \
                 `Uint16Array`, `Int32Array` or `Uint32Array`; this is a {ty}",
                cx.name()
            ),
        );
    };
    let arr = b.materialise(rv, ty, repr);
    Ok((arr, Operand::Const(Const::Int(kind))))
}

/// One argument of the call as a `number`.
fn num<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, i: usize, what: &str) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(i).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`Atomics.{}` needs {what}", cx.name()));
    };
    let (rv, ty, repr) = b.expr_as(e, &Ty::Num, Repr::F64)?;
    Ok(b.materialise(rv, ty, repr))
}

/// The optional trailing argument, and whether it was written. A default
/// cannot stand in for it: `notify` with no count wakes every waiter and
/// `wait` with no timeout waits for ever, neither of which is a number.
fn opt<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, i: usize) -> R<(Operand, Operand)> {
    match cx.call.arguments.get(i).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            Ok((b.materialise(rv, ty, repr), Operand::Const(Const::Bool(true))))
        }
        None => Ok((
            Operand::Const(Const::F64(0f64.to_bits())),
            Operand::Const(Const::Bool(false)),
        )),
    }
}

/// `add`, `and`, `or`, `sub`, `xor` and `exchange`, which differ only in the
/// builtin the helper reaches and so share one call with the operation as a
/// constant.
pub fn rmw<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let op = match cx.name() {
        "add" => 0,
        "and" => 1,
        "or" => 2,
        "sub" => 3,
        "xor" => 4,
        _ => 5,
    };
    let (arr, kind) = view(b, &cx)?;
    let index = num(b, &cx, 1, "an index")?;
    let value = num(b, &cx, 2, "a value")?;
    let rv = b.rt_call(
        "ts_atomics_rmw",
        vec![arr, index, value, Operand::Const(Const::Int(op)), kind],
        Ty::Num,
        Repr::F64,
    );
    Ok((rv, Ty::Num, Repr::F64))
}

pub fn load<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (arr, kind) = view(b, &cx)?;
    let index = num(b, &cx, 1, "an index")?;
    let rv = b.rt_call("ts_atomics_load", vec![arr, index, kind], Ty::Num, Repr::F64);
    Ok((rv, Ty::Num, Repr::F64))
}

pub fn store<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (arr, kind) = view(b, &cx)?;
    let index = num(b, &cx, 1, "an index")?;
    let value = num(b, &cx, 2, "a value")?;
    let rv =
        b.rt_call("ts_atomics_store", vec![arr, index, value, kind], Ty::Num, Repr::F64);
    Ok((rv, Ty::Num, Repr::F64))
}

pub fn compare_exchange<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (arr, kind) = view(b, &cx)?;
    let index = num(b, &cx, 1, "an index")?;
    let expected = num(b, &cx, 2, "the value it expects")?;
    let replacement = num(b, &cx, 3, "the value to write")?;
    let rv = b.rt_call(
        "ts_atomics_compare_exchange",
        vec![arr, index, expected, replacement, kind],
        Ty::Num,
        Repr::F64,
    );
    Ok((rv, Ty::Num, Repr::F64))
}

/// `Atomics.wait`, which is the one member that is only defined on an
/// `Int32Array`.
///
/// The specification's other width is `BigInt64Array`, whose
/// element is a `bigint`; what a program may do with one of those is not
/// built, so this is refused by the type it was given.
pub fn wait<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (arr, kind) = view(b, &cx)?;
    if !matches!(&kind, Operand::Const(Const::Int(4))) {
        let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
            return err(b.file, cx.span, "`Atomics.wait` needs an `Int32Array`");
        };
        return err(b.file, e.span(), "`Atomics.wait` takes an `Int32Array`");
    }
    let index = num(b, &cx, 1, "an index")?;
    let value = num(b, &cx, 2, "the value it waits on")?;
    let (timeout, given) = opt(b, &cx, 3)?;
    let rv = b.rt_call(
        "ts_atomics_wait",
        vec![arr, index, value, timeout, given],
        Ty::Str,
        Repr::F64,
    );
    Ok((rv, Ty::Str, Repr::F64))
}

pub fn notify<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (arr, kind) = view(b, &cx)?;
    if !matches!(&kind, Operand::Const(Const::Int(4))) {
        let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
            return err(b.file, cx.span, "`Atomics.notify` needs an `Int32Array`");
        };
        return err(b.file, e.span(), "`Atomics.notify` takes an `Int32Array`");
    }
    let index = num(b, &cx, 1, "an index")?;
    let (count, given) = opt(b, &cx, 2)?;
    let rv = b.rt_call(
        "ts_atomics_notify",
        vec![arr, index, count, given],
        Ty::Num,
        Repr::F64,
    );
    Ok((rv, Ty::Num, Repr::F64))
}
