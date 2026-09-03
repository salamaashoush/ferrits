//! `Date`.
//!
//! Every getter is one runtime helper taking which field it wants and whether
//! the question was asked in UTC, so sixteen members here are one function in
//! `runtime/date.c`. That is the same shape `trim`/`trimStart`/`trimEnd` have
//! and for the same reason: the difference between two members is a constant,
//! not a body.
//!
//! `parse` and the `setFullYear` family are declared and not built, each for a
//! reason written where it sits.

use super::*;

/// Why the three `toLocale*` members are not built.
///
/// The locale data is here now, and `Intl.NumberFormat` is built on it. What
/// these three need is `Intl.DateTimeFormat`, which is a different table:
/// `NEXT-ICU.md` measures that ICU4X's date patterns and node's part company
/// for 38 locales of 119, so it has to come from CLDR's own length patterns
/// rather than from anything derived.
const NEEDS_INTL: &str = "it takes a locale and a set of options, which is \
                          `Intl.DateTimeFormat` rather than `Date`, and that surface is not \
                          built yet; answering in one locale while claiming to honour the \
                          argument would be a divergence a program could not see";

/// Why the three Annex B members are not built.
const ANNEX_B_DATE: &str = "it is an Annex B member kept so the web does not break: `getYear` \
                            answers the year less 1900, `setYear` is its other half, and \
                            `toGMTString` is the name `toUTCString` had before it";

// Which field `ts_date_field` answers. The names are the runtime's enum and
// the two have to agree, which is what keeping them one line apart is for.
const FULL_YEAR: Lit = I(0);
const MONTH: Lit = I(1);
const DATE: Lit = I(2);
const HOURS: Lit = I(3);
const MINUTES: Lit = I(4);
const SECONDS: Lit = I(5);
const MILLISECONDS: Lit = I(6);
const DAY: Lit = I(7);

const LOCAL: Lit = B(false);
const UTC: Lit = B(true);

members! {
    "Date" {
        fn now() -> Num = Lower::Custom(crate::build::lower::date::now);

        // Every argument past the year defaults, and they overflow into each
        // other rather than clamping: month 12 is January of the next year.
        opt1 UTC(Num, Num, Num, Num, Num, Num, Num) -> Num =
            Lower::Rt("ts_date_utc", &[
                At(0), AtOr(1, F(0.0)), AtOr(2, F(1.0)), AtOr(3, F(0.0)),
                AtOr(4, F(0.0)), AtOr(5, F(0.0)), AtOr(6, F(0.0)),
            ]);

        // Declared and not built, and this one is not a gap to fill later.
        //
        // The specification fixes the Date Time String Format and leaves every
        // other spelling to "implementation-specific heuristics", which for
        // node means V8's own `DateParser`: `Date.parse("Dec 25, 1995")` is a
        // number there because that parser has a keyword table for it. Parsing
        // the ISO form alone would answer NaN where node answers a number,
        // which is a divergence, and the contract's answer to a divergence is
        // to stop rather than approximate. Building it means porting that
        // parser, which is a change of its own and not a line here.
        fn parse(Str) -> Num = Lower::Todo;
    }

    "Date.prototype" {
        fn getTime() -> Num = Lower::Rt("ts_date_time", &[Recv]);
        fn valueOf() -> Num = Lower::Rt("ts_date_time", &[Recv]);
        fn toISOString() -> Str = Lower::Rt("ts_date_iso", &[Recv]);
        // `toJSON` is `toISOString` for every date that is one; the difference
        // is what they do with an invalid date, and that is a `null` the
        // stringifier writes rather than something this answers.
        fn toJSON() -> Str = Lower::Rt("ts_date_iso", &[Recv]);

        fn getFullYear() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(FULL_YEAR), Const(LOCAL)]);
        fn getMonth() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(MONTH), Const(LOCAL)]);
        fn getDate() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(DATE), Const(LOCAL)]);
        fn getHours() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(HOURS), Const(LOCAL)]);
        fn getMinutes() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(MINUTES), Const(LOCAL)]);
        fn getSeconds() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(SECONDS), Const(LOCAL)]);
        fn getMilliseconds() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(MILLISECONDS), Const(LOCAL)]);
        fn getDay() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(DAY), Const(LOCAL)]);

        fn getUTCFullYear() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(FULL_YEAR), Const(UTC)]);
        fn getUTCMonth() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(MONTH), Const(UTC)]);
        fn getUTCDate() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(DATE), Const(UTC)]);
        fn getUTCHours() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(HOURS), Const(UTC)]);
        fn getUTCMinutes() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(MINUTES), Const(UTC)]);
        fn getUTCSeconds() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(SECONDS), Const(UTC)]);
        fn getUTCMilliseconds() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(MILLISECONDS), Const(UTC)]);
        fn getUTCDay() -> Num =
            Lower::Rt("ts_date_field", &[Recv, Const(DAY), Const(UTC)]);

        fn getTimezoneOffset() -> Num =
            Lower::Rt("ts_date_tz_offset", &[Recv]);
    
        // The setters, which are the half of this surface that writes. Each
        // takes the fields it names and leaves the rest, and the awkward one
        // is that they clamp nothing: `setMonth(13)` rolls into the next year,
        // which is what makes them arithmetic on the epoch rather than field
        // stores.
        opt1 setFullYear(Num, Num, Num) -> Num = Lower::Todo;
        opt0 setMonth(Num, Num) -> Num = Lower::Todo;
        fn setDate(Num) -> Num = Lower::Todo;
        opt1 setHours(Num, Num, Num, Num) -> Num = Lower::Todo;
        opt1 setMinutes(Num, Num, Num) -> Num = Lower::Todo;
        opt1 setSeconds(Num, Num) -> Num = Lower::Todo;
        fn setMilliseconds(Num) -> Num = Lower::Todo;
        fn setTime(Num) -> Num = Lower::Todo;
        opt1 setUTCFullYear(Num, Num, Num) -> Num = Lower::Todo;
        opt0 setUTCMonth(Num, Num) -> Num = Lower::Todo;
        fn setUTCDate(Num) -> Num = Lower::Todo;
        opt1 setUTCHours(Num, Num, Num, Num) -> Num = Lower::Todo;
        opt1 setUTCMinutes(Num, Num, Num) -> Num = Lower::Todo;
        opt1 setUTCSeconds(Num, Num) -> Num = Lower::Todo;
        fn setUTCMilliseconds(Num) -> Num = Lower::Todo;

        // The other spellings of a date. `toISOString` is built and these are
        // not: each is a different arrangement of the same fields, and
        // `toString`'s is the one whose exact words a program compares against.
        fn toString() -> Str = Lower::Todo;
        fn toDateString() -> Str = Lower::Todo;
        fn toTimeString() -> Str = Lower::Todo;
        fn toUTCString() -> Str = Lower::Todo;

        // Every one of these takes a locale and a set of options, which is
        // `Intl.DateTimeFormat` rather than `Date`. The locale data is here
        // and the number half formats from it; the date half is the one
        // `NEXT-ICU.md` says needs CLDR's own length patterns.
        opt0 toLocaleString(Str, Opts) -> Str = Lower::Refused(NEEDS_INTL);
        opt0 toLocaleDateString(Str, Opts) -> Str = Lower::Refused(NEEDS_INTL);
        opt0 toLocaleTimeString(Str, Opts) -> Str = Lower::Refused(NEEDS_INTL);

        // Annex B. `getYear` answers the year less 1900, which was a mistake
        // in 1995 and is in the specification so the web does not break;
        // `setYear` is its other half and `toGMTString` is an alias of
        // `toUTCString` under the name it had before that one existed.
        fn getYear() -> Num = Lower::Refused(ANNEX_B_DATE);
        fn setYear(Num) -> Num = Lower::Refused(ANNEX_B_DATE);
        fn toGMTString() -> Str = Lower::Refused(ANNEX_B_DATE);

        // `Temporal` is built, and this is the one member of it a *table*
        // would have to name: `lib/temporal/` is a library, so `Instant` is an
        // ordinary program class with no `ty::BUILTINS` row and no `t!` arm to
        // spell it with. What is missing is a way for a row here to answer a
        // library's type, not the type.
        fn toTemporalInstant() -> _ = Lower::Todo;
}
}
