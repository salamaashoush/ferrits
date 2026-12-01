//! `Timeout`, which is what `setTimeout` and `setInterval` answer.
//!
//! It is not printable here and that is deliberate rather than missing: node
//! prints one as its internals, including `_idleStart`, which is a clock
//! reading, so no two runs of node agree with each other about it and bun
//! prints something else again. `console.log` says so by name rather than
//! answering a third thing.

use super::*;

members! {
    "Timeout.prototype" {
        // A timer that is not referenced still fires if the loop is up for
        // another reason; what it does not do is keep the loop up by
        // itself, which is the whole of what node's `unref` means.
        fn unref() -> Self = Lower::Custom(crate::build::lower::globals::timer);
        fn ref() -> Self = Lower::Custom(crate::build::lower::globals::timer);
        fn hasRef() -> Bool = Lower::Rt("ts_timeout_has_ref", &[Recv]);
        // Restarts the timer from now with the delay it was made with. One
        // that has already fired stays fired, which is node's answer too.
        fn refresh() -> Self = Lower::Custom(crate::build::lower::globals::timer);
    }
}
