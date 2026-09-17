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

        // The specification fixes the Date Time String Format and leaves every
        // other spelling to "implementation-specific heuristics", which for
        // node means V8's own `DateParser`: `Date.parse("Dec 25, 1995")` is a
        // number there because that parser has a keyword table for it. The
        // helper is that parser, since reading the ISO form alone would answer
        // NaN where node answers a number.
        fn parse(Str) -> Num = Lower::Rt("ts_date_parse", &[At(0)]);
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
        // takes the fields it names and leaves the rest, and they clamp
        // nothing: `setMonth(13)` rolls into the next year, which is what
        // makes them arithmetic on the epoch rather than field stores. One
        // helper is all of them, told which field the first argument is and
        // how many were written.
        opt1 setFullYear(Num, Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(FULL_YEAR), Const(LOCAL), At(0), AtOr(1, F(0.0)), AtOr(2, F(0.0)), Const(F(0.0)), Given]);
        opt1 setMonth(Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(MONTH), Const(LOCAL), At(0), AtOr(1, F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);
        fn setDate(Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(DATE), Const(LOCAL), At(0), Const(F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);
        opt1 setHours(Num, Num, Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(HOURS), Const(LOCAL), At(0), AtOr(1, F(0.0)), AtOr(2, F(0.0)), AtOr(3, F(0.0)), Given]);
        opt1 setMinutes(Num, Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(MINUTES), Const(LOCAL), At(0), AtOr(1, F(0.0)), AtOr(2, F(0.0)), Const(F(0.0)), Given]);
        opt1 setSeconds(Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(SECONDS), Const(LOCAL), At(0), AtOr(1, F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);
        fn setMilliseconds(Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(MILLISECONDS), Const(LOCAL), At(0), Const(F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);
        fn setTime(Num) -> Num = Lower::Rt("ts_date_set_time", &[Recv, At(0)]);
        opt1 setUTCFullYear(Num, Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(FULL_YEAR), Const(UTC), At(0), AtOr(1, F(0.0)), AtOr(2, F(0.0)), Const(F(0.0)), Given]);
        opt1 setUTCMonth(Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(MONTH), Const(UTC), At(0), AtOr(1, F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);
        fn setUTCDate(Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(DATE), Const(UTC), At(0), Const(F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);
        opt1 setUTCHours(Num, Num, Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(HOURS), Const(UTC), At(0), AtOr(1, F(0.0)), AtOr(2, F(0.0)), AtOr(3, F(0.0)), Given]);
        opt1 setUTCMinutes(Num, Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(MINUTES), Const(UTC), At(0), AtOr(1, F(0.0)), AtOr(2, F(0.0)), Const(F(0.0)), Given]);
        opt1 setUTCSeconds(Num, Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(SECONDS), Const(UTC), At(0), AtOr(1, F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);
        fn setUTCMilliseconds(Num) -> Num =
            Lower::Rt("ts_date_set", &[Recv, Const(MILLISECONDS), Const(UTC), At(0), Const(F(0.0)), Const(F(0.0)), Const(F(0.0)), Given]);

        // The other spellings of a date, each a different arrangement of the
        // same fields. The two that end in the zone's name are lowered by hand
        // because the name is ICU's English one and the data slice has to be
        // told the program reaches it.
        fn toString() -> Str = Lower::Custom(crate::build::lower::date::to_string);
        fn toTimeString() -> Str = Lower::Custom(crate::build::lower::date::to_time_string);
        fn toDateString() -> Str = Lower::Rt("ts_date_day_string", &[Recv]);
        fn toUTCString() -> Str = Lower::Rt("ts_date_utc_string", &[Recv]);

        // `Intl.DateTimeFormat` with no object left over, which is what the
        // standard says these are. Each asks `ToDateTimeOptions` a different
        // pair of questions and that is the whole of the difference between
        // them: `toLocaleString` defaults to a date *and* a time, and the two
        // halves default to one each and refuse the other's style by name.
        //
        // The formatter lives in a slot, so one of these in a loop opens a
        // `UDateFormat` once for the program rather than once a call.
        opt0 toLocaleString(_, Opts) -> Str =
            Lower::Custom(crate::build::lower::intl::date_to_locale_string);
        opt0 toLocaleDateString(_, Opts) -> Str =
            Lower::Custom(crate::build::lower::intl::date_to_locale_date);
        opt0 toLocaleTimeString(_, Opts) -> Str =
            Lower::Custom(crate::build::lower::intl::date_to_locale_time);

        // Annex B. `getYear` answers the year less 1900, which was a mistake
        // in 1995 and is in the specification so the web does not break;
        // `setYear` is its other half and `toGMTString` is an alias of
        // `toUTCString` under the name it had before that one existed.
        fn getYear() -> Num = Lower::Refused(ANNEX_B_DATE);
        fn setYear(Num) -> Num = Lower::Refused(ANNEX_B_DATE);
        fn toGMTString() -> Str = Lower::Refused(ANNEX_B_DATE);
}
}
