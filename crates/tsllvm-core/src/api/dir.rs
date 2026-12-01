//! What `opendir` answers: a directory read one entry at a time.
//!
//! `readdir` builds the whole list, which is what a program that wants the
//! names should ask for. This is the other shape: a handle that answers one
//! `Dirent` per step and closes its directory when the last reference to it
//! goes, exactly as a `FileHandle` closes its descriptor.
//!
//! `for await (const entry of dir)` is the loop node's own documentation opens
//! with, and it is the same pair of helpers an async generator and a stream
//! answer: a promise per step and a question about whether it was the last.
//! `src/build/mod.rs`'s `StepPair` is where the three meet.

use super::*;

members! {
    "Dir.prototype" {
        // The path as it was given, which is what node keeps: `opendir(".")`
        // answers `"."` and not the directory it resolves to.
        prop path() -> Str = Lower::Rt("ts_dir_path", &[Recv]);

        // `null` at the end rather than `undefined`, which is node's answer
        // and a program comparing against either can tell. Reading a handle
        // that was closed is node's own error rather than the syscall's.
        fn readSync() -> (Null<Dirent>) = Lower::Rt("ts_dir_read_sync", &[Recv]);
        fn closeSync() -> Void = Lower::Rt("ts_dir_close_sync", &[Recv]);
        fn read() -> (Promise<(Null<Dirent>)>) = Lower::Rt("ts_dir_read", &[Recv]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_dir_close", &[Recv]);
    }
}
