//! `Immediate`, which is what `setImmediate` answers.
//!
//! The same three as a `Timeout` and no `refresh`: node's `Immediate` has
//! none, there being no delay to restart. Printing one is refused for the
//! reason a `Timeout`'s is: node prints its internals, including a function
//! and an async id, and bun prints `Immediate (#1)`.

use super::*;

members! {
    "Immediate.prototype" {
        fn unref() -> Self = Lower::Custom(crate::build::lower::globals::immediate);
        fn ref() -> Self = Lower::Custom(crate::build::lower::globals::immediate);
        fn hasRef() -> Bool = Lower::Rt("ts_immediate_has_ref", &[Recv]);
    }
}
