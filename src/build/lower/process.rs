//! The `process` members whose lowering is not a call.

use super::super::*;
use super::Cx;

/// `process.nextTick(cb)`.
///
/// The same shape as `queueMicrotask` and a different queue: node drains the
/// tick queue to exhaustion before it looks at a promise reaction, so this
/// cannot be the microtask helper under another name.
pub fn next_tick<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`process.nextTick` needs a callback");
    };
    let (rv, t, r) = b.expr(e)?;
    let cb = b.materialise(rv, t, r);
    let call = b.rt_call("ts_next_tick", vec![cb], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `process.cpuUsage()` and `process.cpuUsage(previous)`.
///
/// The previous reading is an object this same member answered, so its two
/// fields are read here and handed over as numbers: the runtime subtracts
/// rather than being given a shape it would have to know the layout of.
pub fn cpu_usage<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    let (user, system) = match cx.call.arguments.first().and_then(|a| a.as_expression()) {
        None => (zero.clone(), zero),
        Some(e) => {
            let (rv, t, r) = b.expr(e)?;
            let o = b.materialise(rv, t.clone(), r);
            let Ty::Shape(i) = t.inner() else {
                return err(
                    b.file,
                    cx.span,
                    format!("`process.cpuUsage` takes a previous reading, and this is a `{t}`"),
                );
            };
            let owner = FieldOwner::Shape(*i);
            let shape = b.a.shapes[*i as usize].clone();
            let Some(base) = o.local() else {
                return err(b.file, cx.span, "`process.cpuUsage` needs its argument in a local");
            };
            let mut read = |name: &str| -> R<Operand> {
                let Some(index) = shape.fields.iter().position(|f| f.name == name) else {
                    return err(
                        b.file,
                        cx.span,
                        format!("a previous `cpuUsage` reading has no `{name}`"),
                    );
                };
                let place = Place::Field { base, index: index as u32, owner: owner.clone() };
                Ok(b.into_temp(RValue::Load(place), Ty::Num, Repr::F64))
            };
            let u = read("user")?;
            let s = read("system")?;
            (u, s)
        }
    };
    let ops = Operand::Const(Const::ElemOps(cx.ty.inner().clone()));
    let rv = b.rt_call("ts_cpu_usage", vec![user, system, ops], cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty, cx.repr))
}

/// `process.hrtime()` and `process.hrtime(previous)`.
///
/// One clock read, split here rather than in the runtime: the pair is a tuple
/// the compiler lays out, and the division that separates the seconds from the
/// nanoseconds is two integer instructions. Reading the clock twice, once per
/// half, would let a second tick between them.
pub fn hrtime<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    const NS: i64 = 1_000_000_000;
    let now = b.rt_call("ts_hrtime_ns", vec![], Ty::Num, Repr::Int);
    let mut ns = b.into_temp(now, Ty::Num, Repr::Int);

    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let (rv, t, r) = b.expr(e)?;
        let o = b.materialise(rv, t.clone(), r);
        let Ty::Tuple(items) = t.inner() else {
            return err(
                b.file,
                cx.span,
                format!("`process.hrtime` takes a previous reading, and this is a `{t}`"),
            );
        };
        let Some(&shape) = b.a.tuple_shape.get(items) else {
            return err(b.file, cx.span, "unknown tuple layout");
        };
        let Some(base) = o.local() else {
            return err(b.file, cx.span, "`process.hrtime` needs its argument in a local");
        };
        let owner = FieldOwner::Tuple(shape);
        let mut part = |index: u32| -> Operand {
            let place = Place::Field { base, index, owner: owner.clone() };
            let d = b.into_temp(RValue::Load(place), Ty::Num, Repr::F64);
            b.into_temp(
                RValue::Cast { op: CastOp::F64ToInt, val: d },
                Ty::Num,
                Repr::Int,
            )
        };
        let sec = part(0);
        let rem = part(1);
        let scaled = b.into_temp(
            RValue::Binary(BinOp::Mul, sec, Operand::Const(Const::Int(NS))),
            Ty::Num,
            Repr::Int,
        );
        let before = b.into_temp(RValue::Binary(BinOp::Add, scaled, rem), Ty::Num, Repr::Int);
        ns = b.into_temp(RValue::Binary(BinOp::Sub, ns, before), Ty::Num, Repr::Int);
    }

    let secs = b.into_temp(
        RValue::Binary(BinOp::Div, ns.clone(), Operand::Const(Const::Int(NS))),
        Ty::Num,
        Repr::Int,
    );
    let rem = b.into_temp(
        RValue::Binary(BinOp::Rem, ns, Operand::Const(Const::Int(NS))),
        Ty::Num,
        Repr::Int,
    );
    let items = vec![Ty::Num, Ty::Num];
    let Some(&shape) = b.a.tuple_shape.get(&items) else {
        return err(b.file, cx.span, "unknown tuple layout");
    };
    // A tuple's slots are doubles whatever representation the halves were
    // computed in, which is what `tuple_shape` pins.
    let s = b.into_temp(RValue::Cast { op: CastOp::IntToF64, val: secs }, Ty::Num, Repr::F64);
    let r = b.into_temp(RValue::Cast { op: CastOp::IntToF64, val: rem }, Ty::Num, Repr::F64);
    Ok((RValue::Tuple { shape, items: vec![s, r] }, Ty::Tuple(items), Repr::F64))
}
