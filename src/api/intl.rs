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
//! `Collator`, `RelativeTimeFormat` and `DisplayNames` are bound the same way
//! and for the same reason. `Collator` is the one that could not have existed
//! under a table read out of node at all: `compare` answers an ordering and
//! never a weight, so nothing can read the sort keys back out of the engine.
//! `DateTimeFormat` is the one with two ways in, and the standard makes them
//! exclusive: a `dateStyle` is CLDR's length pattern read whole and the field
//! options are a skeleton, which is the same compile-time constant the number
//! options become. `Segmenter` is the one still declared and not built.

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
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::datetime_supported_locales);
    }

    "Intl.DateTimeFormat.prototype" {
        // A `Date` or the milliseconds one holds, which is node's own
        // signature and is two shapes of one argument: the lowering reads the
        // receiver's time where a `Date` arrives and passes the double either
        // way, so nothing crosses the boundary but a number.
        fn format(_) -> Str = Lower::Custom(crate::build::lower::intl::datetime_format);
        fn formatToParts(_) -> _ = Lower::Todo;
        fn formatRange(_, _) -> Str = Lower::Todo;
        fn resolvedOptions() -> _ = Lower::Todo;
    }

    "Intl.Collator" {
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::collator_supported_locales);
    }

    "Intl.Collator.prototype" {
        // -1, 0 or 1, which is node's answer and not ICU's: ICU names the
        // three and the standard asks for the numbers.
        fn compare(Str, Str) -> Num =
            Lower::Rt("ts_intl_collator_compare", &[Recv, At(0), At(1)]);
        fn resolvedOptions() -> _ = Lower::Todo;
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
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::relative_supported_locales);
    }

    "Intl.RelativeTimeFormat.prototype" {
        // The unit is an argument rather than an option, so unlike everything
        // else here it is not folded: a program reads it from wherever it read
        // the number. An unknown one is a `RangeError` naming it, as node's.
        fn format(Num, Str) -> Str =
            Lower::Rt("ts_intl_reltime_format", &[Recv, At(0), At(1)]);
        fn formatToParts(Num, Str) -> _ = Lower::Todo;
        fn resolvedOptions() -> _ = Lower::Todo;
    }

    "Intl.DisplayNames" {
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::display_supported_locales);
    }

    "Intl.DisplayNames.prototype" {
        // `string | undefined`, because `fallback: "none"` answers nothing for
        // a code the locale has no name for. The runtime hands back the empty
        // string for that and the lowering reads it as the absent one, which
        // keeps the boundary one pointer.
        fn of(Str) -> (Opt<Str>) = Lower::Custom(crate::build::lower::intl::display_of);
        fn resolvedOptions() -> _ = Lower::Todo;
    }

    "Intl.Segmenter" {
        opt1 supportedLocalesOf(_, _) -> [Str] = Lower::Todo;
    }

    "Intl.Segmenter.prototype" {
        fn segment(Str) -> _ = Lower::Todo;
    }
}
