//! `AsyncLocalStorage` and `AsyncResource`, whose three interesting members
//! are control flow rather than calls.
//!
//! `run`, `exit` and `runInAsyncScope` all have the same shape: install a
//! context, call the body, and put the context back on both the ordinary edge
//! and the unwind one. Node restores the store when the body throws and so
//! does this, which is what makes the pad below necessary rather than tidy: a
//! restore emitted once, after the call, is skipped by an exception and leaves
//! the store visible to whoever catches it.

use std::sync::Arc;
use super::super::*;
use super::{Args, Cx, Passed};

/// Which of the three this is, and so which two helpers it drives.
///
/// The pair is the same shape either way: one that installs and answers what
/// was there, and one that puts that back. What differs is where the context
/// comes from, a storage and a value or a resource that captured one.
fn helpers(name: &str) -> (&'static str, &'static str) {
    match name {
        "runInAsyncScope" => ("ts_async_resource_enter", "ts_async_resource_leave"),
        _ => ("ts_als_enter", "ts_als_leave"),
    }
}

/// The store a member takes, and the counting operations for it.
///
/// The value's reference travels into the context frame, which is why the
/// operations go with it: a frame outlives the call that made it and releases
/// what it holds through them.
///
/// `None` for the operations where the store is a `number`, which goes into
/// the frame's value slot as its own bits: the same eight bytes, nothing to
/// count, and a pair of helpers of its own so the read can tell a stored `0`
/// from no frame at all.
fn store_of<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    at: usize,
) -> R<(Operand, Option<Operand>)> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a store", cx.name()));
    };
    let (rv, ty, repr) = b.expr(e)?;
    if ty.inner() == &Ty::Num {
        let v = b.materialise(rv, ty, repr);
        return Ok((b.coerce(v, Ty::Num, repr, Repr::F64), None));
    }
    let ops = Operand::Const(Const::ElemOps(ty.inner().clone()));
    Ok((b.materialise(rv, ty, repr), Some(ops)))
}

/// The callback, and the arguments node passes on to it.
fn body_of<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    at: usize,
) -> R<(Operand, Vec<Operand>, Ty)> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs a function to run", cx.name()));
    };
    let (rv, ty, repr) = b.expr(e)?;
    let Ty::Fn(f) = ty.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes a function to run, and this is a `{ty}`", cx.name()),
        );
    };
    let callee = b.materialise(rv, ty, repr);
    // Node passes everything after the callback on to it, which is how a body
    // reaches a value without closing over it.
    let mut extra = Vec::new();
    for (i, arg) in cx.call.arguments.iter().enumerate().skip(at + 1) {
        let Some(e) = arg.as_expression() else {
            return err(b.file, cx.span, "spread arguments are not supported yet in the MIR builder");
        };
        let want = f.params.get(i - at - 1).cloned().unwrap_or(Ty::Void);
        let (rv, t, r) = b.expr_as(e, &want, Repr::F64)?;
        extra.push(b.materialise(rv, t, r));
    }
    Ok((callee, extra, f.ret.clone()))
}

/// The shared middle: install, call, restore twice.
fn scoped<'a>(
    b: &mut Builder<'a>,
    enter: RValue,
    leave: &'static str,
    callee: Operand,
    args: Vec<Operand>,
    ret: Ty,
) -> R<(RValue, Ty, Repr)> {
    let was = b.into_temp(enter, Ty::Undef, Repr::F64);

    // Whether this pad stops the exception is inherited from the one it sits
    // inside, exactly as a bare `finally`'s is: the unwinder decides per frame
    // in its first pass, and a pad that says only `cleanup` is passed over, so
    // an enclosing `catch` in the same function would never be reached.
    let pad = b.fresh();
    let after = b.fresh();
    let enclosing = b.unwind.last().is_some_and(|x| b.body.blocks[*x as usize].catches);
    b.body.blocks[pad as usize].catches = enclosing;

    b.unwind.push(pad);
    // A closure's ABI carries every number as a double, so the result comes
    // back in that representation whatever the caller then does with it.
    let repr = Repr::F64;
    let n = args.len();
    let call = b.closure_call(Callee::Closure(callee), args, n, ret.clone(), repr);
    // A body that answers nothing has no value to hold: a local of type `void`
    // is not a thing the emitter can load from.
    let out = if matches!(ret, Ty::Void | Ty::Never) {
        b.emit(StmtKind::Eval(call));
        Operand::Const(Const::Undef)
    } else {
        b.into_temp(call, ret.clone(), repr)
    };
    b.unwind.pop();

    let rv = b.rt_call(leave, vec![was.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(rv));
    b.terminate(Term::Goto(after));

    // Reached with the exception in flight. The restore happens and the
    // exception carries on, to the next pad out where there is one and out of
    // the frame where there is not.
    b.start(pad);
    let rv = b.rt_call(leave, vec![was], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(rv));
    match b.unwind.last().copied() {
        Some(outer) => b.terminate(Term::Goto(outer)),
        None => b.terminate(Term::Resume),
    }

    b.start(after);
    Ok((RValue::Use(out), ret, repr))
}

/// `als.run(store, fn, ...args)` and `als.exit(fn, ...args)`.
pub fn run<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (enter, leave) = helpers(cx.name());
    let recv = cx.receiver(b)?;
    match cx.name() {
        "run" => {
            let (store, ops) = store_of(b, &cx, 0)?;
            let (callee, args, ret) = body_of(b, &cx, 1)?;
            let rv = match ops {
                Some(ops) => b.rt_call(enter, vec![recv, store, ops], Ty::Undef, Repr::F64),
                None => b.rt_call("ts_als_enter_num", vec![recv, store], Ty::Undef, Repr::F64),
            };
            scoped(b, rv, leave, callee, args, ret)
        }
        // `exit` is `run` with no binding: the context goes back to the empty
        // one, so a `getStore` inside answers `undefined` for every storage.
        _ => {
            let (callee, args, ret) = body_of(b, &cx, 0)?;
            let rv = b.rt_call(
                "ts_als_exit",
                vec![Operand::Const(Const::Undef)],
                Ty::Undef,
                Repr::F64,
            );
            let _ = recv;
            scoped(b, rv, leave, callee, args, ret)
        }
    }
}

/// `resource.runInAsyncScope(fn)` via `Lower::Args` so direct calls and
/// structural interface witnesses (e.g. `AsyncContext`) share one lowering.
pub fn run_in_async_scope<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    if cx.passed.len() > 1 {
        return err(
            b.file,
            cx.span,
            "`runInAsyncScope`'s `this` argument is not built: a function here has no receiver to bind one to",
        );
    }
    let Some(arg0) = cx.passed.first() else {
        return err(b.file, cx.span, "`runInAsyncScope` needs a function to run");
    };
    let (rv, ty, repr) = match arg0 {
        Passed::Written(e) => b.expr(e)?,
        Passed::Held(op, ty, repr) => (RValue::Use(op.clone()), ty.clone(), *repr),
    };
    let Ty::Fn(f) = ty.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`runInAsyncScope` takes a function to run, and this is a `{ty}`"),
        );
    };
    let callee = b.materialise(rv, ty, repr);
    let rv = b.rt_call("ts_async_resource_enter", vec![recv], Ty::Undef, Repr::F64);
    scoped(b, rv, "ts_async_resource_leave", callee, Vec::new(), f.ret.clone())
}

/// `als.getStore()`, whose answer is the store's own type rather than a
/// pointer the caller has to be told about. The counting operations travel so
/// that the reference handed back is one the frame took.
pub fn get_store<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Ty::AsyncLocalStorage(v) = cx.recv_ty.inner() else {
        return err(
            b.file,
            cx.span,
            format!("`getStore` needs an `AsyncLocalStorage` and this is a `{}`", cx.recv_ty),
        );
    };
    let ty = (**v).clone().opt();
    // A `number` store is its own bits in the frame's value slot, so what says
    // whether one was found is the walk rather than a null pointer: a stored
    // `0` is the same word as no frame at all. The absent encoding travels in
    // so the answer needs no branch here.
    if v.inner() == &Ty::Num {
        let absent = Operand::Const(Const::F64(crate::ty::opt_num_absent(
            crate::ty::Nullish::UNDEF,
        )));
        let rv = b.rt_call("ts_als_get_num", vec![recv, absent], ty.clone(), Repr::F64);
        return Ok((rv, ty, Repr::F64));
    }
    let rv = b.rt_call("ts_als_get", vec![recv], ty.clone(), Repr::F64);
    Ok((rv, ty, Repr::F64))
}

/// `als.enterWith(store)`, which has no matching leave: what ends it is
/// whatever entered the task this is running in.
pub fn enter_with<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (store, ops) = store_of(b, &cx, 0)?;
    let rv = match ops {
        Some(ops) => {
            b.rt_call("ts_als_enter_with", vec![recv, store, ops], Ty::Void, Repr::Int)
        }
        None => b.rt_call("ts_als_enter_with_num", vec![recv, store], Ty::Void, Repr::Int),
    };
    Ok((rv, Ty::Void, Repr::Int))
}

/// `AsyncResource.bind(fn, type?, thisArg?)` and `resource.bind(fn, thisArg?)`.
///
/// Synthesises a wrapper closure of `fn`'s exact signature that captures the
/// target `AsyncResource` (newly created capturing the current ALS context for
/// the static form, or `this` for the instance form), enters its async scope
/// before invoking `fn`, and restores the previous scope on both return and
/// exception unwind.
pub fn bind<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let resource = if cx.member.surface == "AsyncResource" {
        let rv = b.rt_call("ts_async_resource_new", vec![], Ty::AsyncResource, Repr::F64);
        b.into_temp(rv, Ty::AsyncResource, Repr::F64)
    } else {
        cx.receiver(b)?
    };
    let Some(e0) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`AsyncResource.bind` needs a function to bind");
    };
    let (rv, ty, r) = b.expr(e0)?;
    let Ty::Fn(sig) = ty.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`AsyncResource.bind` takes a function, and this is a `{ty}`"),
        );
    };
    let callee = b.materialise(rv, ty, r);
    // Evaluate optional `type` / `thisArg` arguments for side effects.
    for arg in cx.call.arguments.iter().skip(1) {
        if let Some(e) = arg.as_expression() {
            let (arv, at, ar) = b.expr(e)?;
            let _ = b.materialise(arv, at, ar);
        }
    }
    let slots = vec![
        crate::mir::EnvSlot { ll: "ptr", ty: Ty::Fn(Arc::clone(&sig)), cell: false },
        crate::mir::EnvSlot { ll: "ptr", ty: Ty::AsyncResource, cell: false },
    ];
    let env_shape = b.envs.len() as u32;
    b.envs.push(slots);
    let func = format!("ts.async_bind.{}.{}.{}", b.file, b.scope, cx.call.node_id().index());
    b.record_fn_meta(&func, "bound", sig.min_args as u32, crate::build::FnKind::Bound, None);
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
        let inner_res = b.into_temp(
            RValue::Load(Place::Field { base: env, index: 1, owner: FieldOwner::Env(env_shape) }),
            Ty::AsyncResource,
            Repr::F64,
        );
        let enter = b.rt_call("ts_async_resource_enter", vec![inner_res], Ty::Undef, Repr::F64);
        let was = b.into_temp(enter, Ty::Undef, Repr::F64);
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

        let leave_ok = b.rt_call("ts_async_resource_leave", vec![was.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(leave_ok));
        b.terminate(Term::Goto(after));

        b.start(pad);
        let leave_err = b.rt_call("ts_async_resource_leave", vec![was], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(leave_err));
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
        env: vec![callee, resource],
        env_shape,
        kind: ClosureKind::Fresh,
        function_kind: crate::ty::FunctionKind::NonConstructor,
    };
    Ok((closure, Ty::Fn(sig), Repr::F64))
}
