//! `Temporal.ZonedDateTime`, which is the one class of that surface this
//! compiler does not build.
//!
//! The rest of `Temporal` is `lib/temporal/`, reached as the global node has
//! rather than through an import: `GLOBAL_LIBRARIES` in `src/api/mod.rs` is
//! the mechanism and `NEXT-TEMPORAL.md` is why. Nine classes of arithmetic
//! over an epoch is a data structure rather than a syscall, which is what
//! `lib/` is for, and a library class is an ordinary program class with no
//! `ty::BUILTINS` row and no `t!`, `Display` or `mir::rc_managed` arm.
//!
//! What is left here is the half that needs data the build does not carry. A
//! `ZonedDateTime` is an instant, a calendar and a **time zone**, and a time
//! zone is the IANA database: the offset for a moment, the transitions either
//! side of it, and the two readings a repeated hour has. `Temporal.Now`
//! answers the *name* of the system zone, which is a link on disk, and that is
//! as far as a name goes without the rules behind it.
//!
//! The statics are what a program can reach before the type exists, so they
//! are what is declared. Fifty-two instance members wait on the same data and
//! `es/LEDGER.md` counts them as an absent type rather than as missing
//! members, which is the same accounting every other unbuilt type gets.

use super::*;

members! {
    "Temporal.ZonedDateTime" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
    }
}
