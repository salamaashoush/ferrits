//! `Intl`, ECMA-402's own global, reached by the name every engine gives it.
//!
//! **The implementation is ICU4C, which is the implementation node is.** node
//! bundles ICU4C, bun bundles it behind JavaScriptCore and deno bundles a
//! filtered copy behind V8; none of the three reads its locale data from
//! anywhere else and none uses ICU4X. Binding the same library is the only
//! route where the output is node's by construction rather than by a
//! measurement that has to be retaken after every release, and it is what
//! makes `Collator` and `Segmenter` possible at all: node exposes no way to
//! read collation weights out of itself.
//!
//! `Intl.NumberFormat` is a builtin type here rather than a `lib/` class
//! because what sits under it is a C library, and because the options can then
//! be resolved while compiling.
//!
//! **The options are read where they are written, and they become a
//! skeleton.** ICU's skeleton is a one-line spelling of a number format and is
//! what ECMA-402's option bag was designed to map onto: `{ style: "currency",
//! currency: "EUR", currencySign: "accounting" }` is the constant string
//! `currency/EUR sign-accounting` before the program runs. Every style, every
//! notation and every digit rule is that one string, which is why currency,
//! unit and compact cost no table here at all.
//!
//! **It is built once for the program, not once per construction.** A locale
//! the compiler can see plus a constant skeleton is the same formatter every
//! time, so it lives in a slot the emitter declares, exactly as a `bigint`
//! literal's value does. That is the thing a JIT cannot do: any string can
//! reach `new Intl.NumberFormat(x)` in node, so node negotiates the locale,
//! resolves the options and builds the state on every construction. Measured
//! at 200,000 iterations: constructing and formatting is 61 ms here against
//! 1,874 in node and 1,362 in bun, and `toLocaleString` is 68 against 1,181
//! and 1,317. A tag read out of a request header gets no slot and is opened
//! per call, as node's is.
//!
//! The five other constructors are declared and not built. `DateTimeFormat`,
//! `RelativeTimeFormat`, `DisplayNames`, `Collator` and `Segmenter` are all
//! ICU surfaces this has not bound yet rather than data it does not have.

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
        // Every style, every notation and every digit rule: what the call
        // wrote is one ICU skeleton and this is the format through it.
        fn format(Num) -> Str = Lower::Rt("ts_intl_number_format", &[Recv, At(0)]);
        // The same, split into the pieces node names: `integer`, `group`,
        // `decimal`, `fraction`, `minusSign` and the rest. A record type per
        // part, which the table has no way to spell yet.
        fn formatToParts(Num) -> _ = Lower::Todo;
        fn formatRange(Num, Num) -> Str = Lower::Todo;
        fn formatRangeToParts(Num, Num) -> _ = Lower::Todo;
        fn resolvedOptions() -> _ = Lower::Todo;
    }

    // The five that are not bound yet. Each is declared as a surface as well
    // as a prototype, so `Intl.Collator.supportedLocalesOf` is a member the
    // table has and answers for rather than a namespace the walk cannot
    // resolve. ICU has all five; what is missing is the binding.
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
