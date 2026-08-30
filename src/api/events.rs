//! `node:events`. Ordinary TypeScript rather than C, under the rule that a
//! standard library method that can be written in the subset is written in it.
//!
//! This used to say it waited on weak references, because a listener that
//! captures the emitter it is registered on is a cycle and nothing here
//! collects one. That is true and it is not what a general `EventEmitter`
//! waits on: the builtin emitters in `src/api/event.rs` have the same cycle,
//! `socket.on("data", d => socket.write(d))` being the shape of every echo
//! server node has, and they release their listeners when the object reaches
//! its terminal state. The closures go then and the emitter they were holding
//! goes with them, which `examples/leaks/net_events.ts` measures.
//!
//! What a general one still needs is a name looked up at run time. The builtin
//! surfaces have a closed set of events with known listener signatures, so the
//! name at a call decides which field is stored into; `emitter.on(anything)`
//! over a user type has neither, and what a listener would be handed is a
//! question the type system has to answer before the code can be written.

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
