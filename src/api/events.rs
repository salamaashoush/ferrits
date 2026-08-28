//! `node:events`. Ordinary TypeScript rather than C, under the rule that a
//! standard library method that can be written in the subset is written in it.
//!
//! It is also the reliable way to build a reference cycle in a counted
//! runtime, so it waits on weak references.

use super::*;

members! {
    "events" {
        fn once(Str, Str) -> Str = Lower::Todo;
    }

    "EventEmitter.prototype" {
        fn on(Str, Str) -> Self = Lower::Todo;
        fn off(Str, Str) -> Self = Lower::Todo;
        rest emit() -> Bool = Lower::Todo;
        fn once(Str, Str) -> Self = Lower::Todo;
    }
}
