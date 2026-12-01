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

use super::*;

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

    "AsyncResource.prototype" {
        rest runInAsyncScope((Fn() -> _)) -> _ from body_ty =
            Lower::Custom(crate::build::lower::async_hooks::run);

        // Declared and not built. `bind` answers a *function* carrying this
        // resource's context, and a function here is a code pointer and an
        // environment the compiler laid out: making one at run time would mean
        // a thunk per signature, which is a body this compiler would have to
        // synthesise rather than a helper the runtime could hold.
        // `runInAsyncScope` is the same context with the call written where
        // the signature is known, which is why that one is built.
        fn bind((Fn() -> _)) -> _ = Lower::Todo;

        // The resource lifecycle, which is the half of this module that is
        // refused: there are no ids because there is no registry of live
        // resources, and `emitDestroy` is what tells one that a resource has
        // gone.
        fn emitDestroy() -> Self = Lower::Todo;
        fn asyncId() -> Num = Lower::Todo;
        fn triggerAsyncId() -> Num = Lower::Todo;
    }

    "async_hooks" {
        // The hook surface. `createHook` is a callback per resource lifecycle
        // event and the two id members name a resource; all three need the
        // registry above, which nothing else here would read.
        fn createHook(Opts) -> _ = Lower::Todo;
        fn executionAsyncId() -> Num = Lower::Todo;
        fn triggerAsyncId() -> Num = Lower::Todo;
        fn executionAsyncResource() -> _ = Lower::Todo;
    }
}
