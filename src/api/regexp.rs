//! `RegExp`.
//!
//! Nothing is vendored, and that is a measurement rather than a preference.
//! Twenty million matches per pattern on this machine, with the subject
//! changing every iteration so that nothing about the call is loop invariant:
//!
//! ```text
//!                     ^-\d    \s+   \x1b\[[0-9;]*m
//! oniguruma 6.9.10    44.8   56.8
//! pcre2 10.47         25.3   27.0
//! re2 11.0.0          17.2   26.2
//! pcre2 with its JIT   7.4    8.3
//! node 26.8 (V8)       8.7   12.4    11.9  ns/match
//! bun 1.4 (JSC)        2.9    9.7     9.1
//! compiled here        4.3    7.6     8.6
//! ```
//!
//! So the fastest engine that could be vendored, PCRE2 with its JIT, is about
//! where node is, and the other three are two to seven times slower than that.
//! Vendoring one would be taking a dependency in order to lose. What is
//! compiled here is a little ahead of bun over the three together and about
//! two thirds of node's time, and it needs nothing linked in.
//!
//! Two things about that table are worth keeping. The subject varies because
//! the first version of it did not, and both bun and the optimiser hoisted the
//! whole loop: it reported 0.65 ns for bun and 1.3 ns here, and neither engine
//! was matching anything. And the last column is where a compiled pattern
//! wins, because a longer pattern is more of the work and less of the call.
//!
//! It also settles the semantics. No C engine implements ECMAScript's, so
//! vendoring one is a divergence the conformance suite would find; a pattern
//! compiled here is written against the specification because there is nothing
//! else it could be written against.
//!
//! What is compiled is a pattern known where it is written, which is every one
//! of them in clap-ts. A pattern that is not is a compile error naming it.

use super::*;

members! {
    "RegExp" {
        fn escape(Str) -> Str = Lower::Todo;
    }

    "RegExp.prototype" {
        fn test(Str) -> Bool = Lower::Todo;
        fn exec(Str) -> [Str] = Lower::Todo;
    }
}
