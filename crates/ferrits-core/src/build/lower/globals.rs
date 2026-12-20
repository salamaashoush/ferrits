//! The global functions: `parseInt`, `isNaN`, `String`, `setTimeout` and the
//! rest of what is callable without naming an object.

use std::sync::Arc;
use super::super::*;
use super::Cx;


pub fn call<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    match b.global_fn(cx.name(), cx.call, cx.ty.clone(), cx.repr)? {
        Some(out) => Ok(out),
        None => err(b.file, cx.span, format!("`{}` is not supported", cx.name())),
    }
}

/// First-class value lowering for `globalThis.Boolean` (`(v?: unknown) => boolean`).
pub fn boolean_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    _span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((o, ty, _)) = values.first() else {
        return Ok((RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int));
    };
    let truth = b.truthy(o.clone(), ty);
    Ok((RValue::Use(truth), Ty::Bool, Repr::Int))
}

/// First-class value lowering for `globalThis.String` (`(v?: unknown) => string`).
pub fn string_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((o, ty, r)) = values.first() else {
        return Ok((RValue::Use(Operand::Const(Const::Str(b.intern("")))), Ty::Str, Repr::F64));
    };
    if let Some(argc) = b.argc {
        let out = b.temp(Ty::Str, Repr::F64);
        let empty = b.into_temp(
            RValue::Binary(
                BinOp::Eq,
                Operand::Copy(Place::Local(argc)),
                Operand::Const(Const::Int(0)),
            ),
            Ty::Bool,
            Repr::Int,
        );
        let (none_bb, some_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: empty, then: none_bb, else_: some_bb });
        b.start(none_bb);
        let empty_str = Operand::Const(Const::Str(b.intern("")));
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty_str)));
        b.terminate(Term::Goto(join_bb));
        b.start(some_bb);
        let s = b.to_string_op(o.clone(), ty, *r, span)?;
        let s = if b.a.string_objects && matches!(ty.inner().widen_lits(), Ty::Str) {
            let rv = b.rt_call("ts_string_primitive", vec![s], Ty::Str, Repr::F64);
            b.into_temp(rv, Ty::Str, Repr::F64)
        } else {
            s
        };
        b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
        b.terminate(Term::Goto(join_bb));
        b.start(join_bb);
        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64));
    }
    let s = b.to_string_op(o.clone(), ty, *r, span)?;
    if b.a.string_objects && matches!(ty.inner().widen_lits(), Ty::Str) {
        return Ok((
            b.rt_call("ts_string_primitive", vec![s], Ty::Str, Repr::F64),
            Ty::Str,
            Repr::F64,
        ));
    }
    Ok((RValue::Use(s), Ty::Str, Repr::F64))
}

/// First-class value lowering for `globalThis.Number` (`(v?: unknown) => number`).
pub fn number_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((o, ty, r)) = values.first() else {
        return Ok((
            RValue::Use(Operand::Const(Const::F64(0.0f64.to_bits()))),
            Ty::Num,
            Repr::F64,
        ));
    };
    if let Some(argc) = b.argc {
        let out = b.temp(Ty::Num, Repr::F64);
        let empty = b.into_temp(
            RValue::Binary(
                BinOp::Eq,
                Operand::Copy(Place::Local(argc)),
                Operand::Const(Const::Int(0)),
            ),
            Ty::Bool,
            Repr::Int,
        );
        let (none_bb, some_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: empty, then: none_bb, else_: some_bb });
        b.start(none_bb);
        b.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::F64(0.0f64.to_bits()))),
        ));
        b.terminate(Term::Goto(join_bb));
        b.start(some_bb);
        let (rv, nt, nr) = b.to_number_op(o.clone(), ty, *r, Repr::F64, span)?;
        let (rv, _, _) = b.convert(rv, nt, nr, &Ty::Num, Repr::F64);
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join_bb));
        b.start(join_bb);
        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Num, Repr::F64));
    }
    let (rv, nt, nr) = b.to_number_op(o.clone(), ty, *r, Repr::F64, span)?;
    Ok(b.convert(rv, nt, nr, &Ty::Num, Repr::F64))
}

/// `BigInt(x)`, which takes four types and turns each into a value of no
/// fixed width.
///
/// A string is not a number here: node reads it as digits and answers what
/// they say, so `BigInt("9007199254740993")` is exact where the double route
/// would round it. The grammar is not a literal's either, which is why
/// `ts_bigint_from_str` is a second parser and not `ts_bigint_parse`.
pub fn big_int<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`BigInt` takes a value to convert");
    };
    let (rv, t, r) = b.expr(arg)?;
    let got = t.inner().clone();
    match &got {
        // Already one, so the call is the argument.
        Ty::BigInt => Ok((rv, Ty::BigInt, r)),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let v = b.materialise(rv, t, r);
            let out = b.rt_call("ts_bigint_from_str", vec![v], Ty::BigInt, Repr::F64);
            Ok((out, Ty::BigInt, Repr::F64))
        }
        // `BigInt(true)` is `1n`, which is the boolean widened to a number and
        // then converted: node has no separate rule for it.
        Ty::Bool | Ty::BoolLit(_) | Ty::Num | Ty::NumSet(_) => {
            let v = b.materialise(rv, t, r);
            let repr = if got.is_bool() || r == Repr::Int { Repr::Int } else { Repr::F64 };
            let (v, _, _) = b.convert(RValue::Use(v), got, r, &Ty::Num, repr);
            let v = b.materialise(v, Ty::Num, repr);
            let helper = if repr == Repr::Int { "ts_bigint_from_i64" } else { "ts_bigint_from_f64" };
            let out = b.rt_call(helper, vec![v], Ty::BigInt, Repr::F64);
            Ok((out, Ty::BigInt, Repr::F64))
        }
        other => err(
            b.file,
            arg.span(),
            format!(
                "`BigInt` takes a number, a string, a boolean or a `bigint`, and this is a `{other}`"
            ),
        ),
    }
}

/// `unref`, `ref` and `refresh` on a `Timeout`, each of which answers the
/// timer so a program can chain, which is what node's do.
pub fn timer<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let helper = match cx.name() {
        "unref" => "ts_timeout_unref",
        "ref" => "ts_timeout_ref",
        _ => "ts_timeout_refresh",
    };
    let call = b.rt_call(helper, vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::Timeout, cx.repr))
}

/// `unref` and `ref` on an `Immediate`, which answer it so a program can
/// chain exactly as a timer's do. There is no `refresh`: node's `Immediate`
/// has none, an immediate having no delay to restart.
pub fn immediate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let helper =
        if cx.name() == "unref" { "ts_immediate_unref" } else { "ts_immediate_ref" };
    let call = b.rt_call(helper, vec![recv.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(recv), Ty::Immediate, cx.repr))
}

/// `structuredClone`, which is `postMessage`'s copy under another name.
///
/// The same emitted walk and the same refusal, deliberately: a value that may
/// cross a port is a value this can copy, and one that may not is one it
/// cannot. Two paths would be two answers to one question.
///
/// A `number` and a `boolean` are their own bytes, so the copy of one is the
/// value. A `string` is immutable, so the copy of one is the string; node's
/// makes a second and no program can tell the two apart.
///
/// The one thing it does not share with a send is the *sharing*. A copy that
/// crosses a port is held by two threads from that moment, so every immutable
/// value in it has to have an atomic count; this copy goes back to the caller
/// on the caller's own thread, and a value it later sends is shared by the
/// send. `ts_copy_value` is the same walk with that flag off, which is four
/// times the speed over a `string[]`.
pub fn structured_clone<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`structuredClone` needs a value to copy");
    };
    let (rv, ty, r) = b.expr(arg)?;
    if !crate::own::table::runtime_counts(&ty) {
        return Ok((rv, ty, r));
    }
    if let Err(why) = crate::infer::copyable(b.a, &ty) {
        return err(b.file, cx.span, format!("`structuredClone` cannot copy this: {why}"));
    }
    let v = b.materialise(rv, ty.clone(), r);
    // `{ transfer }`, or a null where the program wrote none. A buffer named
    // there is handed over before the walk starts and filed under itself, so
    // wherever the value reaches it the walk finds the moved buffer and copies
    // nothing.
    let opts = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let want = Ty::Array(Arc::new(Ty::ArrayBuffer));
    let transfers = b
        .option_as(opts, "transfer", &want, Repr::F64, cx.span)?
        .unwrap_or(Operand::Const(Const::Undef));
    let out = b.rt_call(
        "ts_copy_value",
        vec![v, Operand::Const(Const::CloneOf(ty.clone())), transfers, Operand::Const(Const::ElemOps(ty.inner().clone()))],
        ty.clone(),
        r,
    );
    Ok((out, ty, r))
}
