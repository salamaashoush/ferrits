//! `AbortSignal`, on the listener half.
//!
//! The rest of it is still arms in `method_on`: `aborted`, `reason` and
//! `throwIfAborted` read and raise, and `abort` is on the controller. What is
//! here is what a table has to hold rather than an arm, because it is an
//! *event*: `src/api/event.rs` decides a listener's parameters from the name
//! written at the call, and that lookup is keyed on a surface. The surface is
//! this file, and `ty::BUILTINS` names it.
//!
//! One event, and node has no other on a signal. The standard's spelling only:
//! an `AbortSignal` is an `EventTarget` there and not an `EventEmitter`, so
//! `signal.on("abort", f)` is a `TypeError` in node and is a compile error
//! here for the same reason, rather than a second spelling this invented.

use super::*;

members! {
    // The statics, which answer a signal nothing owns a controller for.
    "AbortSignal" {
        // The reason is required, for the reason `controller.abort` requires
        // one: node's default reads "This operation was aborted" and bun's
        // reads "The operation was aborted.", so there is no default this
        // could pick that agrees with both.
        fn abort(Error) -> Signal = Lower::Custom(crate::build::lower::signal::abort);
        // A signal that ends as soon as any of these does, carrying that
        // one's reason. Where several had already ended it is the first of
        // them, which is what both engines answer and was measured rather
        // than read.
        fn any([Signal]) -> Signal = Lower::Rt("ts_signal_any", &[At(0)]);
        // Declared and not going to be built. Its reason is a `TimeoutError`
        // reading "The operation was aborted due to timeout" under node and
        // "The operation timed out." under bun, and unlike `abort` there is no
        // argument a program could pass to settle it. That is the same
        // disagreement `abort()` already refuses over, one message further
        // out of reach.
        fn timeout(Num) -> _ = Lower::Refused(
            "its reason is a `TimeoutError` whose message node and bun disagree \
             about, and nothing a caller writes can settle it; arm a timer of \
             your own and call `abort(reason)` from it",
        );
    }

    "AbortSignal.prototype" {
        // The name decides the listener's parameter, which for the one event
        // a signal has is an `Event` whose `type` is `abort`.
        fn addEventListener(Str, _) -> Void =
            Lower::Custom(crate::build::lower::event::on);
        fn removeEventListener(Str, _) -> Void =
            Lower::Custom(crate::build::lower::event::on);

        // The event handler attribute. Assigning replaces the last assignment
        // in place rather than registering a second listener, which is the
        // `TS_LISTEN_SET` mode the constant passes, and a listener added with
        // `addEventListener` either side of it keeps its position.
        set onabort((Fn(Event) -> Void)) -> Void =
            Lower::Rt("ts_signal_add_abort", &[Recv, At(0), Const(F(3.0)), Ops]);
        // Reading one back, which node answers the function or null for. A
        // listener list holds closures the runtime cannot hand back as values:
        // what it has is the code pointer and the environment, and the type
        // they were compiled at is the listener's rather than anything a
        // program could name.
        prop onabort() -> Void = Lower::Todo;
    }
}
