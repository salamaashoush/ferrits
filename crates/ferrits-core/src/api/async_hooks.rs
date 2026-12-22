//! `node:async_hooks`, of which two things are built and the rest is refused
//! by name.
//!
//! What a framework actually uses is `AsyncLocalStorage`: a value that follows
//! a task across an `await`. That is a slot on the task here. Every task,
//! timer and microtask captures the context in force where it was *made* and
//! installs it where it runs, which is the rule node states, and
//! `runtime/async.c` is where the capture and the install are. There is no
//! hook list, no async id and no resource tree under it.
//!
//! The rest of the module is the hook surface, and it is declared and refused
//! rather than built. `createHook` is a callback per resource lifecycle event,
//! `executionAsyncId` is an integer identifying one, and both need a registry
//! of live resources that nothing else here would read. Answering an id that
//! is always zero would be worse than saying so.
//!
//! `AsyncLocalStorage` carries the type of its store, so `getStore()` answers
//! it rather than an `unknown` the program has to narrow. The store is held as
//! a counted pointer, so a storage over `number` is refused where the
//! constructor is written: a context frame releases its value through the
//! counting operations for its type and a bare double has none.

use std::sync::Arc;
use super::*;

fn async_resource_ctor_ty(_r: &mut dyn Ret) -> Result<Ty, String> {
    let mut sig = crate::ty::FnTy::with_rest(
        vec![Ty::Str, Ty::Unknown],
        Ty::AsyncResource,
        1,
        false,
    );
    sig.construct = true;
    Ok(Ty::Fn(Arc::new(sig)))
}

/// What `run`, `exit` and `runInAsyncScope` answer: whatever the callback
/// does. The callback is the last declared parameter in each of them, and the
/// rule reads its return type off the argument rather than the table saying
/// something untrue.
fn body_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    for arg in r.args() {
        if let Ty::Fn(f) = arg.inner() {
            return Ok(f.ret.clone());
        }
    }
    Err("this takes a function to run and was given none".into())
}

/// What `AsyncResource.bind(fn, ...)` and `resource.bind(fn, ...)` answer:
/// a wrapped function of the same signature as `fn`, bound to the resource's
/// async context.
fn bind_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(arg) = r.args().first() else {
        return Err("`AsyncResource.bind` needs a function to bind".into());
    };
    if let Ty::Fn(f) = arg.inner() {
        return Ok(Ty::Fn(Arc::clone(f)));
    }
    Err(format!(
        "`AsyncResource.bind` takes a function, and this is a `{}`",
        r.show(arg)
    ))
}

members! {
    "AsyncLocalStorage.prototype" {
        // The store, or `undefined` where nothing has entered this storage on
        // the way here. Node's own type says the same thing.
        fn getStore() -> (Opt<Val>) = Lower::Custom(crate::build::lower::async_hooks::get_store);

        // The binding is pushed, the body runs, and the binding is popped
        // whether the body returned or threw. The pop is emitted twice for
        // that reason, once on each edge, which is what makes this control
        // flow rather than a call.
        rest run(Val, (Fn() -> _)) -> _ from body_ty =
            Lower::Custom(crate::build::lower::async_hooks::run);
        rest exit((Fn() -> _)) -> _ from body_ty =
            Lower::Custom(crate::build::lower::async_hooks::run);

        // No pop at all: node describes this as entering a context for the
        // rest of the current synchronous execution and everything it
        // schedules, so what ends it is whatever entered the task.
        fn enterWith(Val) -> Void =
            Lower::Custom(crate::build::lower::async_hooks::enter_with);
        fn disable() -> Void = Lower::Rt("ts_als_disable", &[Recv]);
    }

    "AsyncResource" {
        opt1 bind(_, Str, _) -> _ from bind_ty =
            Lower::Custom(crate::build::lower::async_hooks::bind);
    }

    "AsyncResource.prototype" {
        rest runInAsyncScope((Fn() -> _)) -> _ from body_ty =
            Lower::Args(crate::build::lower::async_hooks::run_in_async_scope);

        opt1 bind(_, _) -> _ from bind_ty =
            Lower::Custom(crate::build::lower::async_hooks::bind);

        fn emitDestroy() -> Self = Lower::Rt("ts_async_resource_emit_destroy", &[Recv]);
        fn asyncId() -> Num = Lower::Rt("ts_async_resource_id", &[Recv]);
        fn triggerAsyncId() -> Num = Lower::Rt("ts_async_resource_trigger_id", &[Recv]);
    }

    "async_hooks" {
        // `createHook`, `executionAsyncId`, `triggerAsyncId`,
        // `executionAsyncResource`, and `asyncWrapProviders` are provided by
        // the TypeScript overlay `lib/node/async_hooks.ts`.
        prop AsyncResource() -> _ from async_resource_ctor_ty =
            Lower::CustomProp(crate::build::lower::object::async_resource_ctor);
    }
}
