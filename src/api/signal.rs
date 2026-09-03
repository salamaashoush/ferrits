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
