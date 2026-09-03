//! `node:timers`, which is the timer globals under a module name.
//!
//! Every member here is the global of the same name and lowers through it, so
//! there is one `setTimeout` rather than two: `Lower::Custom` reaches
//! `global_fn`, which finds the global by the name the call was written with.
//! Node's module is the same object for the same reason.
//!
//! `setImmediate` and `clearImmediate` are declared and not built. Node
//! settles an immediate on the loop's check phase, which runs after the poll
//! and before the next batch of timers; this loop has no such phase, and a
//! one-millisecond timer standing in for one would fire in a different order
//! against every other timer in the program. That is a divergence in exactly
//! the ordering `setImmediate` exists to give, so it says so instead.

use super::*;

members! {
    "timers" {
        opt1 setTimeout((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        opt1 setInterval((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        fn clearTimeout(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn clearInterval(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);

        fn setImmediate((Fn() -> Void)) -> Timeout = Lower::Todo;
        fn clearImmediate(Timeout) -> Void = Lower::Todo;

        // Node's own `timers.promises`, which is the module a program imports
        // as `node:timers/promises`. A namespace object is not a member, and
        // the import is the way to it here.
        prop promises() -> _ = Lower::Todo;
    }
}
