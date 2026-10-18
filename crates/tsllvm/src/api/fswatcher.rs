//! What `fs.watch` answers, which node calls an `FSWatcher`.
//!
//! An emitter over a kernel watch. `close` stops the events at once and emits
//! `close` on the next tick; `ref` and `unref` answer the receiver, which is
//! node's, and say whether the watch keeps the loop up.

use super::*;

members! {
    "FSWatcher.prototype" {
        fn close() -> Void = Lower::Rt("ts_fswatcher_close", &[Recv]);
        fn ref() -> Self = Lower::Custom(crate::build::lower::fs::fs_watcher);
        fn unref() -> Self = Lower::Custom(crate::build::lower::fs::fs_watcher);

        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self =
            Lower::Custom(crate::build::lower::event::on);
    }
}
