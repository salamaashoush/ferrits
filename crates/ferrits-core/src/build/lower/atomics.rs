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

/// `Atomics.waitAsync` (ES2024).
///
/// Returns `{ async: false, value: "not-equal" | "timed-out" }` synchronously
/// when the value differs or timeout is 0, and submits a pool wait returning
/// `{ async: true, value: Promise<"ok" | "timed-out"> }` otherwise.
pub fn wait_async<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (arr, kind) = view(b, &cx)?;
    if !matches!(&kind, Operand::Const(Const::Int(4))) {
        let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
            return err(b.file, cx.span, "`Atomics.waitAsync` needs an `Int32Array`");
        };
        return err(b.file, e.span(), "`Atomics.waitAsync` takes an `Int32Array`");
    }
    let index = num(b, &cx, 1, "an index")?;
    let value = num(b, &cx, 2, "the value it waits on")?;
    let (timeout, given) = opt(b, &cx, 3)?;
    let Ty::Shape(shape) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Atomics.waitAsync` answers with an object");
    };
    let sh = b.a.shapes[shape as usize].clone();
    let (_, vf) = sh.field("value").expect("Atomics.waitAsync value field");
    let val_ty = vf.ty.clone();

    let try_rv = b.rt_call(
        "ts_atomics_wait_async_try",
        vec![arr.clone(), index.clone(), value.clone(), timeout.clone(), given.clone()],
        Ty::Str.opt(),
        Repr::F64,
    );
    let sync_opt = b.into_temp(try_rv, Ty::Str.opt(), Repr::F64);
    let is_async = b.into_temp(
        RValue::Binary(BinOp::Eq, sync_opt.clone(), Operand::Const(Const::Undef)),
        Ty::Bool,
        Repr::Int,
    );

    let out_async = b.body.new_local(Ty::Bool, Repr::Int, None);
    let out_val = b.body.new_local(val_ty.clone(), Repr::F64, None);

    let async_bb = b.fresh();
    let sync_bb = b.fresh();
    let join_bb = b.fresh();
    b.terminate(Term::If { cond: is_async, then: async_bb, else_: sync_bb });

    b.start(sync_bb);
    b.emit(StmtKind::Assign(Place::Local(out_async), RValue::Use(Operand::Const(Const::Bool(false)))));
    let (sv, _, _) = b.convert(RValue::Use(sync_opt), Ty::Str, Repr::F64, &val_ty, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out_val), sv));
    b.terminate(Term::Goto(join_bb));

    b.start(async_bb);
    let pty = Ty::Promise(std::sync::Arc::new(Ty::Str));
    let prv = b.rt_call(
        "ts_atomics_wait_async_pool",
        vec![arr, index, value, timeout, given],
        pty.clone(),
        Repr::F64,
    );
    let prom = b.into_temp(prv, pty.clone(), Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out_async), RValue::Use(Operand::Const(Const::Bool(true)))));
    let (pv, _, _) = b.convert(RValue::Use(prom), pty, Repr::F64, &val_ty, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out_val), pv));
    b.terminate(Term::Goto(join_bb));

    b.start(join_bb);
    let mut fields: Vec<(usize, Operand)> = vec![
        (sh.field("async").expect("async").0, Operand::Copy(Place::Local(out_async))),
        (sh.field("value").expect("value").0, Operand::Copy(Place::Local(out_val))),
    ];
    fields.sort_by_key(|(i, _)| *i);
    let rv = RValue::Object {
        shape,
        fields: fields.into_iter().map(|(_, o)| o).collect(),
        present: crate::mir::Presence::all(),
        spread: Vec::new(),
        on_stack: false,
    };
    Ok((rv, cx.ty, cx.repr))
}
