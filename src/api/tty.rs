//! `node:tty`.
//!
//! One member and two classes. `isatty` is the member and is what a library
//! actually calls: whether colour is worth writing is decided by asking a
//! descriptor, and `debug` and every logger like it ask it of
//! `process.stderr.fd`.
//!
//! The two classes are `ReadStream` and `WriteStream`, and the second is
//! already here under that name: `process.stdout` is one, in `src/api/stdio.rs`,
//! with `columns`, `rows`, `isTTY`, `getColorDepth` and `hasColors` on it. What
//! is not built is constructing one over a descriptor the program opened
//! itself, which is a constructor rather than a member and so is refused where
//! `new` is written rather than declared here.

use super::*;

members! {
    "tty" {
        // Node answers false for a descriptor that is not open at all rather
        // than raising, which is what `isatty` itself does.
        fn isatty(Num) -> Bool = Lower::Rt("ts_isatty", &[At(0)]);
    }
}
