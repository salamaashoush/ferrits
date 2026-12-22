//! The `process` members whose lowering is not a call.

use std::sync::Arc;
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
    // Converted to the `() => void` the table declares, as `queueMicrotask`'s
    // is: the loop calls a tick as `(env, count)`, and a callback taking
    // parameters, `(err?: Error) => void`, goes behind an adapter rather than
    // reading arguments nobody passed.
    let want = (cx.member.params)(&Ty::Void).first().cloned().unwrap_or(Ty::Unknown);
    let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
    let cb = b.materialise(rv, t, r);
    let call = b.rt_call("ts_next_tick", vec![cb], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `process.on(event, listener)` and its four siblings: a signal by its
/// name, which may be computed, or `exit`.
pub fn on<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let mode = match cx.name() {
        "once" => 1.0,
        "off" | "removeListener" => 2.0,
        _ => 0.0,
    };
    let (Some(ne), Some(le)) = (
        cx.call.arguments.first().and_then(|a| a.as_expression()),
        cx.call.arguments.get(1).and_then(|a| a.as_expression()),
    ) else {
        return err(b.file, cx.span, "a `process` event needs a name and a listener");
    };
    let exit = matches!(ne.without_parentheses(), Expression::StringLiteral(s) if s.value == "exit");
    let (rv, t, r) = b.expr_as(ne, &Ty::Str, Repr::F64)?;
    let name = b.materialise(rv, t, r);
    let takes = if exit { Ty::Num } else { Ty::Str };
    let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![takes], Ty::Void)));
    let (rv, t, r) = b.expr_as(le, &want, Repr::F64)?;
    let cb = b.materialise(rv, t, r);
    let mode = Operand::Const(Const::F64(f64::to_bits(mode)));
    let call = b.rt_call("ts_process_on", vec![name, cb, mode], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok(b.module_word(crate::loader::Dep::Builtin("process")))
}

/// `process.getBuiltinModule("node:fs")`, the module the checker typed it as.
///
/// That is a value with nothing in it. A specifier the program computed is
/// looked up among every spelling node accepts, and answers a module or
/// `undefined`.
pub fn builtin_module<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`getBuiltinModule` needs a specifier");
    };
    match cx.ty.inner() {
        Ty::Module(crate::loader::Dep::AnyBuiltin) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            let spec = b.materialise(rv, t, r);
            let list = super::module::list_of(b, &crate::api::builtin_module_spellings());
            let known = b.rt_call("ts_str_array_has", vec![list, spec], Ty::Bool, Repr::Int);
            let known = b.into_temp(known, Ty::Bool, Repr::Int);
            let out = b.temp(cx.ty.clone(), Repr::F64);
            let (found, missing, join) = (b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: known, then: found, else_: missing });
            b.start(found);
            let (word, _, _) = b.module_word(crate::loader::Dep::AnyBuiltin);
            b.emit(StmtKind::Assign(Place::Local(out), word));
            b.terminate(Term::Goto(join));
            b.start(missing);
            b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            b.terminate(Term::Goto(join));
            b.start(join);
            Ok((RValue::Use(Operand::Copy(Place::Local(out))), cx.ty, Repr::F64))
        }
        Ty::Module(dep) => {
            let dep = *dep;
            let (rv, t, r) = b.expr(e)?;
            let _ = b.materialise(rv, t, r);
            Ok(b.module_word(dep))
        }
        _ => {
            let (rv, t, r) = b.expr(e)?;
            let _ = b.materialise(rv, t, r);
            Ok((RValue::Use(Operand::Const(Const::Undef)), cx.ty, Repr::F64))
        }
    }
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
    let helper = if cx.member.name == "threadCpuUsage" { "ts_thread_cpu_usage" } else { "ts_cpu_usage" };
    let rv = b.rt_call(helper, vec![user, system, ops], cx.ty.clone(), cx.repr);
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
        let Some(&shape) = b.a.tuple_shape.get(items.as_slice()) else {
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
    Ok((RValue::tuple(shape, vec![s, r]), Ty::tuple(items), Repr::F64))
}

/// Which of the four `ts_proc_setid` is setting. `runtime/sys.c` numbers them
/// in the same order and the two are one list.
fn id_kind(name: &str) -> i64 {
    match name {
        "setuid" => 0,
        "seteuid" => 1,
        "setgid" => 2,
        _ => 3,
    }
}

/// A user or a group, as node takes one: a number, or a name to be looked up.
///
/// The pair is what the helper is handed, the name being null where a number
/// was written. Deciding here rather than in the runtime is what makes a value
/// that is neither an error naming the member rather than a cast.
fn credential<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    n: usize,
) -> R<(Operand, Operand)> {
    let Some(e) = cx.call.arguments.get(n).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs an identifier", cx.name()));
    };
    let t = b.node_ty(e.node_id()).inner().clone();
    match t {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
            let name = b.materialise(rv, t, r);
            Ok((Operand::Const(Const::F64(0f64.to_bits())), name))
        }
        t if t.is_num() => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            let id = b.materialise(rv, t, r);
            Ok((id, Operand::Const(Const::Undef)))
        }
        other => err(
            b.file,
            cx.span,
            format!("`{}` takes a number or a name, and this is a `{other}`", cx.name()),
        ),
    }
}

pub fn set_id<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (id, name) = credential(b, &cx, 0)?;
    let rv = b.rt_call(
        "ts_proc_setid",
        vec![Operand::Const(Const::Int(id_kind(cx.name()))), id, name],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(rv));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

pub fn init_groups<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (uid, user) = credential(b, &cx, 0)?;
    let (gid, group) = credential(b, &cx, 1)?;
    let rv = b.rt_call(
        "ts_proc_initgroups",
        vec![uid, user, gid, group],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(rv));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `performance.eventLoopUtilization([since[, before]])`.
///
/// The arguments are readings this one answered earlier, so what they are is
/// checked here rather than declared: a record in a parameter position has no
/// `Ret` to intern it, and `_` alone would let a number through to a helper
/// that reads a pointer.
pub fn elu<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(want) = crate::api::record::interned(&b.a.shapes, "Elu") else {
        return err(b.file, cx.span, "the `Elu` record was never interned");
    };
    let mut args = Vec::new();
    for i in 0..2 {
        match cx.call.arguments.get(i).and_then(|a| a.as_expression()) {
            Some(e) => {
                let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
                args.push(b.materialise(rv, t, r));
            }
            // The reading that was not given, as the null pointer the runtime
            // reads as "no earlier one".
            None => args.push(Operand::Const(Const::Undef)),
        }
    }
    let out = cx.ty.clone();
    let rv = b.rt_call("ts_perf_elu", args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `process.ref(maybeRefable)` and `process.unref(maybeRefable)` (Node 27).
///
/// Calls the handle's `ref`/`unref` helper for known native loop handles,
/// invokes a `ref`/`unref` method on a user object if present, and silently
/// ignores `null`, `undefined`, or non-refable values (matching Node).
pub fn ref_handle<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let is_unref = cx.name() == "unref";
    let method = if is_unref { "unref" } else { "ref" };
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    };
    let (rv, ty, r) = b.expr(arg)?;
    let val = b.materialise(rv, ty.clone(), r);
    if matches!(ty.inner(), Ty::Null | Ty::Undef | Ty::Void) {
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }

    let native: Option<(&'static str, Ty)> = match ty.inner() {
        Ty::Timeout => Some((if is_unref { "ts_timeout_unref" } else { "ts_timeout_ref" }, Ty::Void)),
        Ty::Immediate => Some((if is_unref { "ts_immediate_unref" } else { "ts_immediate_ref" }, Ty::Void)),
        Ty::Worker(..) => Some((if is_unref { "ts_worker_unref" } else { "ts_worker_ref" }, ty.inner().clone())),
        Ty::MessagePort(..) => Some((if is_unref { "ts_port_unref" } else { "ts_port_ref" }, Ty::Void)),
        Ty::FsWatcher => Some((if is_unref { "ts_fswatcher_unref" } else { "ts_fswatcher_ref" }, Ty::Void)),
        Ty::StatWatcher => Some((if is_unref { "ts_statwatcher_unref" } else { "ts_statwatcher_ref" }, Ty::Void)),
        Ty::UdpSocket | Ty::DgramSocket => Some((if is_unref { "ts_udp_unref" } else { "ts_udp_ref" }, ty.inner().clone())),
        _ => None,
    };

    if let Some((helper, ret_ty)) = native {
        let ret_repr = if ret_ty == Ty::Void { Repr::Int } else { Repr::F64 };
        if ty.is_opt() {
            let some = b.fresh();
            let done = b.fresh();
            let is_nil = b.is_nullish(val.clone(), &ty);
            b.terminate(Term::If { cond: is_nil, then: done, else_: some });
            b.start(some);
            let call = b.rt_call(helper, vec![val], ret_ty, ret_repr);
            b.emit(StmtKind::Eval(call));
            b.terminate(Term::Goto(done));
            b.start(done);
        } else {
            let call = b.rt_call(helper, vec![val], ret_ty, ret_repr);
            b.emit(StmtKind::Eval(call));
        }
        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
    }

    // For a user shape/interface with a callable `ref` / `unref` field, call it.
    if let Ty::Shape(sid) | Ty::Iface(sid) = ty.inner()
        && let Some(sh) = b.a.shapes.get(*sid as usize).cloned()
        && let Some((idx, field)) = sh.field(method)
        && let Ty::Fn(f) = field.ty.inner()
    {
        let f_ret = f.ret.clone();
        let f_ty = field.ty.clone();
        let f_repr = field.repr;
        let run_call = |b: &mut Builder<'a>, obj: Operand| -> R<()> {
            let fn_op = match ty.inner() {
                Ty::Shape(s) => {
                    let Some(base) = obj.local() else { return Ok(()); };
                    let place = Place::Field { base, index: idx as u32, owner: FieldOwner::Shape(*s) };
                    b.into_temp(RValue::Load(place), f_ty.clone(), f_repr)
                }
                Ty::Iface(_) => {
                    let (mrv, mt, mr) = b.member_value(obj, ty.inner(), method, &f_ty)?;
                    b.materialise(mrv, mt, mr)
                }
                _ => return Ok(()),
            };
            let call = b.closure_call(Callee::Closure(fn_op), Vec::new(), 0, f_ret.clone(), Repr::F64);
            b.emit(StmtKind::Eval(call));
            Ok(())
        };
        if ty.is_opt() {
            let some = b.fresh();
            let done = b.fresh();
            let is_nil = b.is_nullish(val.clone(), &ty);
            b.terminate(Term::If { cond: is_nil, then: done, else_: some });
            b.start(some);
            run_call(b, val)?;
            b.terminate(Term::Goto(done));
            b.start(done);
        } else {
            run_call(b, val)?;
        }
    }

    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// `performance.markResourceTiming(timingInfo, requestedUrl, ...)`.
///
/// Extracts `startTime` and `endTime` from `timingInfo` when present,
/// evaluates remaining arguments, and records a `"resource"` entry in the
/// per-thread performance buffer (firing `onresourcetimingbufferfull` when full).
pub fn mark_resource_timing<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    let mut start_time = zero.clone();
    let mut duration = zero;
    if let Some(e0) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let (rv, t, r) = b.expr(e0)?;
        let info = b.materialise(rv, t.clone(), r);
        if let Ty::Shape(sid) = t.inner()
            && let Some(base) = info.local()
            && let Some(sh) = b.a.shapes.get(*sid as usize).cloned()
        {
            let read_num = |b: &mut Builder<'a>, name: &str| -> Option<Operand> {
                let (idx, f) = sh.field(name)?;
                if !f.ty.inner().is_num() {
                    return None;
                }
                let place = Place::Field { base, index: idx as u32, owner: FieldOwner::Shape(*sid) };
                let v = b.into_temp(RValue::Load(place), f.ty.clone(), f.repr);
                let (cv, ct, cr) = b.convert(RValue::Use(v), f.ty.clone(), f.repr, &Ty::Num, Repr::F64);
                Some(b.materialise(cv, ct, cr))
            };
            if let Some(st) = read_num(b, "startTime") {
                start_time = st;
            }
            if let Some(et) = read_num(b, "endTime") {
                duration = b.into_temp(
                    RValue::Binary(BinOp::Sub, et, start_time.clone()),
                    Ty::Num,
                    Repr::F64,
                );
            }
        }
    }
    let name = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        Some(e1) => {
            let (rv, t, r) = b.expr_as(e1, &Ty::Str, Repr::F64)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::Str(b.intern(""))),
    };
    for arg in cx.call.arguments.iter().skip(2) {
        if let Some(e) = arg.as_expression() {
            let (rv, t, r) = b.expr(e)?;
            let _ = b.materialise(rv, t, r);
        }
    }
    let rv = b.rt_call("ts_perf_mark_resource", vec![name, start_time, duration], Ty::PerfEntry, Repr::F64);
    Ok((rv, Ty::PerfEntry, Repr::F64))
}

/// `performance.timerify(fn, options?)`.
///
/// Synthesises a wrapper closure of the same signature as `fn` that measures
/// wall time via `ts_perf_now()` around `fn(...args)` and records a `"function"`
/// performance entry on both normal return and exception unwind.
pub fn timerify<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e0) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`performance.timerify` needs a function to wrap");
    };
    let (rv, ty, r) = b.expr(e0)?;
    let Ty::Fn(sig) = ty.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`performance.timerify` takes a function, and this is a `{ty}`"),
        );
    };
    let callee = b.materialise(rv, ty, r);
    // Evaluate optional options argument for side effects.
    if let Some(e1) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let (orv, ot, or) = b.expr(e1)?;
        let _ = b.materialise(orv, ot, or);
    }
    let fn_name = match e0.without_parentheses() {
        Expression::Identifier(id) => id.name.to_string(),
        Expression::FunctionExpression(f) => f
            .id
            .as_ref()
            .map(|i| i.name.to_string())
            .unwrap_or_else(|| "timerified".to_string()),
        _ => "timerified".to_string(),
    };
    let name_const = Operand::Const(Const::Str(b.intern(&fn_name)));
    let slots = vec![
        crate::mir::EnvSlot { ll: "ptr", ty: Ty::Fn(Arc::clone(&sig)), cell: false },
        crate::mir::EnvSlot { ll: "ptr", ty: Ty::Str, cell: false },
    ];
    let env_shape = b.envs.len() as u32;
    b.envs.push(slots);
    let func = format!("ts.timerify.{}.{}.{}", b.file, b.scope, cx.call.node_id().index());
    let wrapped_name = format!("timerified {fn_name}");
    b.record_fn_meta(&func, &wrapped_name, sig.min_args as u32, crate::build::FnKind::Plain, None);
    if b.bound_thunks.insert(func.clone()) {
        let saved = b.swap_out();
        let saved_unwind = std::mem::take(&mut b.unwind);
        let saved_unwind_entry = std::mem::take(&mut b.unwind_entry);
        let (env, taken, count) = b.start_adapter_body(&func, &sig, Ty::Undef, Some(env_shape));
        let inner_callee = b.into_temp(
            RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
            Ty::Fn(Arc::clone(&sig)),
            Repr::F64,
        );
        let inner_name = b.into_temp(
            RValue::Load(Place::Field { base: env, index: 1, owner: FieldOwner::Env(env_shape) }),
            Ty::Str,
            Repr::F64,
        );
        let start_rv = b.rt_call("ts_perf_now", vec![], Ty::Num, Repr::F64);
        let start = b.into_temp(start_rv, Ty::Num, Repr::F64);
        let args: Vec<Operand> = taken.iter().map(|l| Operand::Copy(Place::Local(*l))).collect();

        let pad = b.fresh();
        let after = b.fresh();
        b.body.blocks[pad as usize].catches = false;
        b.unwind.push(pad);
        let ret = sig.ret.clone();
        let call = b.closure_call_n(
            Callee::Closure(inner_callee),
            args,
            Operand::Copy(Place::Local(count)),
            ret.clone(),
            Repr::F64,
        );
        let out = if matches!(ret, Ty::Void | Ty::Never) {
            b.emit(StmtKind::Eval(call));
            Operand::Const(Const::Undef)
        } else {
            b.into_temp(call, ret.clone(), Repr::F64)
        };
        b.unwind.pop();

        // Normal exit: record duration and entry.
        let end_rv = b.rt_call("ts_perf_now", vec![], Ty::Num, Repr::F64);
        let end = b.into_temp(end_rv, Ty::Num, Repr::F64);
        let dur = b.into_temp(RValue::Binary(BinOp::Sub, end, start.clone()), Ty::Num, Repr::F64);
        let rec = b.rt_call(
            "ts_perf_record_function",
            vec![inner_name.clone(), start.clone(), dur],
            Ty::PerfEntry,
            Repr::F64,
        );
        b.emit(StmtKind::Eval(rec));
        b.terminate(Term::Goto(after));

        // Unwind exit: record duration and entry, then resume unwinding.
        b.start(pad);
        let end_u_rv = b.rt_call("ts_perf_now", vec![], Ty::Num, Repr::F64);
        let end_u = b.into_temp(end_u_rv, Ty::Num, Repr::F64);
        let dur_u = b.into_temp(RValue::Binary(BinOp::Sub, end_u, start.clone()), Ty::Num, Repr::F64);
        let rec_u = b.rt_call(
            "ts_perf_record_function",
            vec![inner_name, start, dur_u],
            Ty::PerfEntry,
            Repr::F64,
        );
        b.emit(StmtKind::Eval(rec_u));
        b.terminate(Term::Resume);

        b.start(after);
        let built = b.finish_adapter_body(RValue::Use(out), ret, Repr::F64, &sig.ret);
        b.unwind = saved_unwind;
        b.unwind_entry = saved_unwind_entry;
        b.swap_in(saved);
        b.extra.push(built);
    }
    let closure = RValue::Closure {
        func,
        env: vec![callee, name_const],
        env_shape,
        kind: ClosureKind::Fresh,
        function_kind: crate::ty::FunctionKind::NonConstructor,
    };
    Ok((closure, Ty::Fn(sig), Repr::F64))
}
