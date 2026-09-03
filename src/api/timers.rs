//! `node:timers`, which is the timer globals under a module name.
//!
//! Every member here is the global of the same name and lowers through it, so
//! there is one `setTimeout` rather than two: `Lower::Custom` reaches
//! `global_fn`, which finds the global by the name the call was written with.
//! Node's module is the same object for the same reason.
//!
//! `setImmediate` runs on the loop's own check phase, which is a queue rather
//! than a timer with no delay: what the name is for is running after the poll
//! and before the next batch of timers, and a timer would be ordered against
//! every other timer in the program instead. `runtime/async.c` has the queue
//! and `examples/conformance/immediates.ts` holds the ordering.

use super::*;

members! {
    "timers" {
        opt1 setTimeout((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        opt1 setInterval((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        fn clearTimeout(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn clearInterval(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);

        fn setImmediate((Fn() -> Void)) -> Immediate =
            Lower::Rt("ts_set_immediate", &[At(0)]);
        fn clearImmediate(Immediate) -> Void =
            Lower::Rt("ts_clear_immediate", &[At(0)]);

        // Node's own `timers.promises`, which is the module a program imports
        // as `node:timers/promises`. A namespace object is not a member, and
        // the import is the way to it here.
        prop promises() -> _ = Lower::Todo;
    }
}
