//! `globalThis`, which names the global object.
//!
//! Reaching a binding through it is a property read by a name, so it needs the
//! dynamic tier for anything but the members already reachable directly.

use super::*;

members! {
    "globalThis" {
        fn valueOf() -> Str = Lower::Todo;

        // The timers, reached through the object that names them rather than
        // directly. A module exporting its own `setTimeout` has no other way
        // to write one: the export shadows the global inside the module, which
        // is exactly what `lib/node/timers/promises.ts` does. Each lowers through
        // the global of the same name, so there is one of every one of them.
        opt1 setTimeout((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        opt1 setInterval((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        fn clearTimeout(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn clearInterval(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn queueMicrotask((Fn() -> Void)) -> Void =
            Lower::Custom(crate::build::lower::globals::call);
    }
}
