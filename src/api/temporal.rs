//! `Temporal`, which is ES2027 and is nine types before it is a surface.
//!
//! 243 members across `Now`, `Instant`, `Duration`, `PlainDate`, `PlainTime`,
//! `PlainDateTime`, `PlainYearMonth`, `PlainMonthDay` and `ZonedDateTime`,
//! with a calendar and a time zone database under them. It is the right answer
//! for everything `date.rs` lists as missing and it is an area of its own
//! rather than a member list.
//!
//! **What is declared here is the statics, and that is deliberate.** Eight of
//! the nine classes are constructed by a static rather than by `new`, so a
//! static is the only member of one a program can reach before the type
//! exists: `Temporal.PlainDate.from("2026-01-01")` is a call this compiler can
//! be asked about and `date.day` is not, there being no `date`. Writing the
//! two hundred instance members out as `Todo` would add rows nothing can reach
//! and bury the ones that can.
//!
//! A type here costs five arms rather than one row, which `CLAUDE.md` sets out:
//! the `ty::BUILTINS` entry, the `src/ty.rs` variant, the `t!` arm, `Display`
//! and `mir::rc_managed`. Nine of those is what this waits on, and
//! `es/LEDGER.md` counts the instance surfaces as absent types rather than as
//! missing members for the same reason.

use super::*;

members! {
    // The clock. Every one of these reads the host and answers a value of the
    // type named after it, so all nine wait on the same thing.
    "Temporal.Now" {
        fn instant() -> _ = Lower::Todo;
        fn plainDateISO() -> _ = Lower::Todo;
        fn plainDateTimeISO() -> _ = Lower::Todo;
        fn plainTimeISO() -> _ = Lower::Todo;
        fn zonedDateTimeISO() -> _ = Lower::Todo;
        prop timeZoneId() -> Str = Lower::Todo;
    }

    "Temporal.Instant" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
        fn fromEpochMilliseconds(Num) -> _ = Lower::Todo;
        fn fromEpochNanoseconds(_) -> _ = Lower::Todo;
    }

    "Temporal.Duration" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
    }

    "Temporal.PlainDate" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
    }

    "Temporal.PlainTime" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
    }

    "Temporal.PlainDateTime" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
    }

    "Temporal.PlainYearMonth" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
    }

    // The one with no `compare`: a month and a day have no order without a
    // year to put them in, which is the specification's reason and not this
    // compiler's.
    "Temporal.PlainMonthDay" {
        fn from(_) -> _ = Lower::Todo;
    }

    "Temporal.ZonedDateTime" {
        fn compare(_, _) -> Num = Lower::Todo;
        fn from(_) -> _ = Lower::Todo;
    }
}
