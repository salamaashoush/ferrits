//! `Intl`, ECMA-402's own global, reached by the name every engine gives it.
//!
//! `Intl.NumberFormat` is a builtin type here rather than a `lib/` class,
//! because the data under it cannot be TypeScript: `runtime/intl/data.h` is
//! 42 KB of constants over 862 locales, and a program should reach them through
//! an archive member the linker can drop rather than compile a copy of them.
//! `runtime/intl/gen.mjs` writes that header **out of node**, through
//! `formatToParts`, which is what makes the answer node's by construction
//! rather than by a second reading of CLDR. `NEXT-ICU.md` measures what a
//! second reading costs: ICU4X 2.3 and node's ICU 78.3 agree about decimals
//! and part company for dates in 38 locales of 119.
//!
//! **The options are read where they are written.** `new Intl.NumberFormat` is
//! an arm in `tc_new` and in `new_expr`, and both read the option bag at the
//! call: a style, a notation and eight digit counts reach the runtime as
//! constants. That is the whole point of the type. Node negotiates the locale,
//! resolves the options against what the data has and builds the state on
//! every construction, which is 3.3 microseconds against 0.21 to format with
//! the result.
//!
//! The seven other constructors are declared and not built. Each needs data
//! this build does not carry and `NEXT-ICU.md` says which: `DateTimeFormat`
//! and `RelativeTimeFormat` need CLDR's own length patterns, `Collator` and
//! `Segmenter` need Unicode's tables, and `DisplayNames` needs the name lists.

use super::*;

members! {
    "Intl" {
        // The canonical spelling of a tag, which is the case fixed and the
        // deprecated subtags replaced: `iw` is `he` and `en-DD` is `en-DE`.
        // A structurally invalid tag is a `RangeError`, which is the
        // standard's answer and not a compile error: a program may build one
        // out of a request header.
        fn getCanonicalLocales(_) -> [Str] =
            Lower::Custom(crate::build::lower::intl::canonical_locales);
        // What `Intl.supportedValuesOf` enumerates is calendars, collations,
        // currencies, numbering systems, time zones and units. Five of the six
        // are data no surface here reads yet.
        fn supportedValuesOf(Str) -> [Str] = Lower::Todo;
    }

    "Intl.NumberFormat" {
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::supported_locales);
    }

    "Intl.NumberFormat.prototype" {
        fn format(Num) -> Str = Lower::Rt("ts_intl_number_format", &[Recv, At(0)]);
        // The same, split into the pieces node names: `integer`, `group`,
        // `decimal`, `fraction`, `minusSign` and the rest. A record type per
        // part, which the table has no way to spell yet.
        fn formatToParts(Num) -> _ = Lower::Todo;
        fn formatRange(Num, Num) -> Str = Lower::Todo;
        fn formatRangeToParts(Num, Num) -> _ = Lower::Todo;
        fn resolvedOptions() -> _ = Lower::Todo;
    }

    // The seven that wait on data this build does not carry. Each is declared
    // as a surface as well as a prototype, so `Intl.Collator.supportedLocalesOf`
    // is a member the table has and answers for rather than a namespace the
    // walk cannot resolve.
    "Intl.DateTimeFormat" {
        opt1 supportedLocalesOf(_, _) -> [Str] = Lower::Todo;
    }

    "Intl.DateTimeFormat.prototype" {
        fn format(Num) -> Str = Lower::Todo;
    }

    "Intl.Collator" {
        opt1 supportedLocalesOf(_, _) -> [Str] = Lower::Todo;
    }

    "Intl.Collator.prototype" {
        fn compare(Str, Str) -> Num = Lower::Todo;
    }

    "Intl.PluralRules" {
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::plural_supported_locales);
    }

    "Intl.PluralRules.prototype" {
        fn select(Num) -> Str = Lower::Rt("ts_intl_plural_select", &[Recv, At(0)]);
        // A range's category is CLDR's plural *ranges* data, which is a table
        // of its own: `1-2` is `other` in English and `few` in Russian, and
        // neither follows from the two ends.
        fn selectRange(Num, Num) -> Str = Lower::Todo;
        fn resolvedOptions() -> _ = Lower::Todo;
    }

    "Intl.ListFormat" {
        // Its own answer rather than the number half's: 198 of the 869 tags
        // have numbers of their own and borrow their lists.
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::list_supported_locales);
    }

    "Intl.ListFormat.prototype" {
        fn format([Str]) -> Str = Lower::Rt("ts_intl_list_format", &[Recv, At(0)]);
        // The same, split into the items and the literals between them, which
        // needs a record type the table has no way to spell yet.
        fn formatToParts([Str]) -> _ = Lower::Todo;
        fn resolvedOptions() -> _ = Lower::Todo;
    }

    "Intl.RelativeTimeFormat" {
        opt1 supportedLocalesOf(_, _) -> [Str] = Lower::Todo;
    }

    "Intl.RelativeTimeFormat.prototype" {
        fn format(Num, Str) -> Str = Lower::Todo;
    }

    "Intl.DisplayNames" {
        opt1 supportedLocalesOf(_, _) -> [Str] = Lower::Todo;
    }

    "Intl.DisplayNames.prototype" {
        fn of(Str) -> Str = Lower::Todo;
    }

    "Intl.Segmenter" {
        opt1 supportedLocalesOf(_, _) -> [Str] = Lower::Todo;
    }

    "Intl.Segmenter.prototype" {
        fn segment(Str) -> _ = Lower::Todo;
    }
}
