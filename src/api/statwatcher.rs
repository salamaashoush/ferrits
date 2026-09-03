//! What `fs.watchFile` answers, which node calls a `StatWatcher`.
//!
//! A poll and not a notification: node's own takes a stat every `interval` and
//! compares it with the last, which is why it documents a change as reported
//! late by up to that interval and `fs.watch` as the one to prefer. There is
//! no descriptor here for a poller to hold, so what drives it is a repeating
//! timer of the loop's own.
//!
//! `ref` and `unref` answer the receiver, which is node's, and `stop` answers
//! nothing. What a change is heard through is the `change` event, declared in
//! `src/api/event.rs` beside every other emitter's.

use super::*;

members! {
    "StatWatcher.prototype" {
        // Node keys a watcher by its path, so this stops the one watching it
        // however many `watchFile` calls found it. `unwatchFile` is the same
        // operation named from the module rather than from the handle.
        //
        // Node has it at run time and node's own types do not declare it, so
        // no file this project runs `tsc --strict` over calls it: the surface
        // may exceed node's, and an example that used this one would be
        // reporting tsc's disagreement rather than node's.
        // `examples/leaks/watch_file.ts` is where it is exercised.
        fn stop() -> Void = Lower::Rt("ts_statwatcher_stop", &[Recv]);
        // A timer that is not referenced still fires if the loop is up for
        // another reason; what it does not do is keep the loop up by itself,
        // which is what `persistent: false` asks for at the call.
        fn unref() -> Self = Lower::Custom(crate::build::lower::fs::watcher);
        fn ref() -> Self = Lower::Custom(crate::build::lower::fs::watcher);
    }
}
