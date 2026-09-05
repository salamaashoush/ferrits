//! `node:tty`.
//!
//! One member and two classes. `isatty` is the member and is what a library
//! actually calls: whether colour is worth writing is decided by asking a
//! descriptor, and `debug` and every logger like it ask it of
//! `process.stderr.fd`.
//!
//! The two classes are `ReadStream` and `WriteStream`, and both are the one
//! stream `src/api/stdio.rs` declares: `process.stdout` is already one, with
//! `columns`, `rows`, `isTTY`, `getColorDepth` and `hasColors` on it, and
//! `setRawMode` and `isRaw` are there now too.
//!
//! One type for node's two classes, because what makes node's two is its
//! writable and readable machinery and not anything a program can see: both are
//! a descriptor that is a terminal. A `ReadStream` of its own would be the same
//! object under a second name, with the same counting pair and a row in
//! `ty::BUILTINS` plus five exhaustive matches, and what it would buy is that
//! `process.stdout.setRawMode` does not compile. That is a surface this one has
//! and node has not, which the contract allows; it means the same thing on
//! either descriptor, both of them being the tty.
//!
//! Constructing one is still not a member. `new tty.WriteStream(fd)` is an arm
//! in `tc_new` and one in `new_expr`, written by hand in two halves that can
//! disagree, which is why the arity is checked in both.

use super::*;

members! {
    "tty" {
        // Node answers false for a descriptor that is not open at all rather
        // than raising, which is what `isatty` itself does.
        fn isatty(Num) -> Bool = Lower::Rt("ts_isatty", &[At(0)]);
    }
}
