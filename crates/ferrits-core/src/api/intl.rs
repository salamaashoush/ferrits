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
//! options become. `Segmenter` is `ubrk_*` and the second surface a table read
//! out of node could not have reached: the boundaries are the rules, and node
//! exposes only their answers.

use std::sync::Arc;
use super::*;

/// What `segment(s)` answers, which carries the granularity the segmenter was
/// built with because that decides the record's shape.
fn segments_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.recv() {
        Ty::Segmenter(word) => Ok(Ty::Segments(*word)),
        other => Err(format!("`segment` is a member of `Intl.Segmenter`, not of {other}")),
    }
}

/// What every `formatToParts` here answers: node's own `{ type, value }`, one
/// per piece, in the order they were written.
fn parts_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(crate::api::record::ty(r, "IntlPart")?)))
}

/// What `resolvedOptions` answers, which is a layout rather than a record.
///
/// The one member here whose *shape* the call decides: `{ style: "currency" }`
/// answers three keys a decimal format does not have, and a `dateStyle`
/// answers one where the field options answer six. So it is interned per
/// construction, and `src/intl.rs` is the rule. A receiver the compiler cannot
/// trace back to its construction is refused by name rather than answered
/// approximately.
fn resolved_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    r.intl_resolved()
}

/// What `formatRangeToParts` answers, which is the `{ type, value }` every
/// other one answers with a third key saying which half of the range the piece
/// came from.
fn range_parts_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(crate::api::record::ty(r, "IntlRangePart")?)))
}

/// What `Intl.RelativeTimeFormat.prototype.formatToParts` answers, which is
/// the `{ type, value }` every other one answers with a `unit` on the pieces
/// the number covered and no such key on the rest.
fn relative_parts_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(crate::api::record::ty(r, "IntlRelativePart")?)))
}

/// One segment, or nothing where the index is outside the input.
fn containing_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let word = match r.recv() {
        Ty::Segments(word) => *word,
        other => {
            return Err(format!("`containing` is a member of `Segments`, not of {other}"));
        }
    };
    Ok(crate::api::record::ty(r, if word { "WordSegment" } else { "Segment" })?.opt())
}

fn locale_text_info_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    crate::api::record::ty(r, "LocaleTextInfo")
}

fn locale_week_info_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    crate::api::record::ty(r, "LocaleWeekInfo")
}

/// The element a walk over one yields, which is the same record without the
/// absence: iterating cannot run off the end.
pub fn segment_record(r: &mut dyn Ret, word: bool) -> Result<Ty, String> {
    crate::api::record::ty(r, if word { "WordSegment" } else { "Segment" })
}

members! {
    "Intl" {
        // The canonical spelling of a tag, which is the case fixed and the
        // deprecated subtags replaced: `iw` is `he` and `en-DD` is `en-DE`.
        // A structurally invalid tag is a `RangeError`, which is the
        // standard's answer and not a compile error: a program may build one
        // out of a request header.
        fn getCanonicalLocales(_) -> [Str] =
            Lower::Custom(crate::build::lower::intl::canonical_locales);
        // Calendars, collations, currencies, numbering systems, time zones
        // and units: six of ICU's own enumerations, each sorted and each
        // under the name BCP-47 gives it. The one member here that answers
        // about the package rather than about a formatter, which is why a
        // program that writes it carries the whole of it.
        fn supportedValuesOf(Str) -> [Str] =
            Lower::Rt("ts_intl_supported_values", &[At(0)]);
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
        // `decimal`, `fraction`, `minusSign` and the rest. Three of those are
        // the value's rather than the field's, which is why the helper takes
        // it: a sign is a minus or a plus by what was formatted, and the
        // integer field is where `NaN` and `∞` land.
        fn formatToParts(Num) -> _ from parts_ty =
            Lower::Rt("ts_intl_number_parts", &[Recv, At(0), Ops]);
        // A range, which is not two formats with a dash between them: what
        // collapses is the locale's, and two numbers that turn out to be equal
        // are written `~5` rather than `5–5`.
        fn formatRange(Num, Num) -> Str =
            Lower::Rt("ts_intl_number_format_range", &[Recv, At(0), At(1)]);
        // The same in pieces, which carry a third key naming the half of the
        // range each came from.
        fn formatRangeToParts(Num, Num) -> _ from range_parts_ty =
            Lower::Rt("ts_intl_number_range_parts", &[Recv, At(0), At(1), Ops]);
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
    }

    // Each of the remaining five is declared as a surface as well as a
    // prototype, so `Intl.Collator.supportedLocalesOf` is a member the table
    // has and answers for rather than a namespace the walk cannot resolve.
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
        // The same argument in the same two shapes, split into the fields the
        // pattern wrote and the literals between them.
        fn formatToParts(_) -> _ from parts_ty =
            Lower::Custom(crate::build::lower::intl::datetime_parts);
        // ICU's date interval format, whose skeleton is read back out of the
        // pattern this format already holds: `Sep 4 – 6, 2026` is what that
        // buys over formatting twice.
        fn formatRange(_, _) -> Str =
            Lower::Custom(crate::build::lower::intl::datetime_range);
        // The same in pieces. The interval reports its fields and its two
        // spans over one text, so a piece is the field covering it and the
        // source is the span covering it: no half is formatted alone, which is
        // what the number range has to do.
        fn formatRangeToParts(_, _) -> _ from range_parts_ty =
            Lower::Custom(crate::build::lower::intl::datetime_range_parts);
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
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
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
    }

    "Intl.PluralRules" {
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::plural_supported_locales);
    }

    "Intl.PluralRules.prototype" {
        fn select(Num) -> Str = Lower::Rt("ts_intl_plural_select", &[Recv, At(0)]);
        // A range's category is CLDR's plural *ranges* data, which is a table
        // of its own: `1-2` is `other` in English and `few` in Russian, and
        // neither follows from the two ends. ICU takes it as a formatted
        // range, which is how the digit options reach it.
        fn selectRange(Num, Num) -> Str =
            Lower::Rt("ts_intl_plural_select_range", &[Recv, At(0), At(1)]);
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
    }

    "Intl.ListFormat" {
        // Its own answer rather than the number half's: 198 of the 869 tags
        // have numbers of their own and borrow their lists.
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::list_supported_locales);
    }

    "Intl.ListFormat.prototype" {
        fn format([Str]) -> Str = Lower::Rt("ts_intl_list_format", &[Recv, At(0)]);
        // The same, split into the items and the literals between them.
        fn formatToParts([Str]) -> _ from parts_ty =
            Lower::Rt("ts_intl_list_parts", &[Recv, At(0), Ops]);
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
    }

    // `Intl.DurationFormat`, which ICU has no single call for: a duration is
    // a list of measure-unit numbers joined by the *unit* list format, with
    // the hours, minutes and seconds able to collapse into one `5:06:07.008`
    // instead. So it is `unumf` per unit and `ulistfmt` over the results,
    // which is what V8 does over the same two libraries.
    //
    // Twenty options become two constant strings, one character per unit for
    // the width and one for whether a zero shows. That is the same trick the
    // number half plays with a skeleton, and it is why a construction in a
    // loop opens nothing.
    "Intl.DurationFormat" {
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::list_supported_locales);
    }

    "Intl.DurationFormat.prototype" {
        // The duration is data rather than an option bag, so it is not asked
        // to be written at the call: what is asked is that its *type* name the
        // fields, which a literal, a `const` bound to one and a parameter all
        // do. Ten doubles cross, and the word saying which the call wrote,
        // because a duration that wrote nothing is a `TypeError` where one
        // that wrote a zero is the empty string.
        fn format(_) -> Str = Lower::Custom(crate::build::lower::intl::duration_format);
        // The same in pieces, which carry the unit each belongs to. The text
        // the list put between two of them belongs to neither and has no
        // `unit` key at all, which is the record's optional field again.
        fn formatToParts(_) -> _ from relative_parts_ty =
            Lower::Custom(crate::build::lower::intl::duration_parts);
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
    }

    // `Intl.Locale`, which is a tag rather than a formatter: every member is a
    // question `uloc_*` answers about one identifier, and the identifier is
    // the whole of the state. It is the one surface here that opens nothing.
    "Intl.Locale.prototype" {
        // The tag as BCP-47 spells it, which is the canonical order and the
        // canonical spelling: `de-DE-u-co-phonebk-kn-true-kf-upper` answers
        // `de-DE-u-co-phonebk-kf-upper-kn`.
        fn toString() -> Str = Lower::Rt("ts_intl_locale_string", &[Recv]);
        // The same with the extensions taken off.
        prop baseName() -> Str = Lower::Rt("ts_intl_locale_base", &[Recv]);
        // The three subtags a name is made of. A tag that has none answers
        // `undefined` rather than an empty string, which is what node's
        // `new Intl.Locale("en").region` is.
        prop language() -> Str = Lower::Rt("ts_intl_locale_part", &[Recv, Const(Lit::F64(0.0))]);
        prop script() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_part", &[Recv, Const(Lit::F64(1.0))]);
        prop region() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_part", &[Recv, Const(Lit::F64(2.0))]);
        prop variants() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_part", &[Recv, Const(Lit::F64(3.0))]);
        // The keywords, under BCP-47's name for the value rather than ICU's:
        // `calendar=gregorian` is `gregory` and `collation=phonebook` is
        // `phonebk`.
        prop calendar() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_keyword", &[Recv, Const(Lit::Str("calendar"))]);
        prop collation() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_keyword", &[Recv, Const(Lit::Str("collation"))]);
        prop hourCycle() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_keyword", &[Recv, Const(Lit::Str("hours"))]);
        prop caseFirst() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_keyword", &[Recv, Const(Lit::Str("colcasefirst"))]);
        prop numberingSystem() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_keyword", &[Recv, Const(Lit::Str("numbers"))]);
        // `fw`, which has no legacy name of its own and so is asked for under
        // the key BCP-47 gives it.
        prop firstDayOfWeek() -> (Opt<Str>) =
            Lower::Rt("ts_intl_locale_keyword", &[Recv, Const(Lit::Str("fw"))]);
        // The one keyword ECMA-402 reports as a boolean rather than as its
        // text.
        prop numeric() -> Bool = Lower::Rt("ts_intl_locale_numeric", &[Recv]);
        // Every subtag CLDR can infer filled in, and the reverse.
        fn maximize() -> Locale = Lower::Rt("ts_intl_locale_grow", &[Recv, Const(Lit::F64(0.0))]);
        fn minimize() -> Locale = Lower::Rt("ts_intl_locale_grow", &[Recv, Const(Lit::F64(1.0))]);
        // The seven `Intl.Locale` info methods backed by ICU4C / CLDR.
        fn getCalendars() -> [Str] = Lower::Rt("ts_intl_locale_calendars", &[Recv]);
        fn getCollations() -> [Str] = Lower::Rt("ts_intl_locale_collations", &[Recv]);
        fn getHourCycles() -> [Str] = Lower::Rt("ts_intl_locale_hour_cycles", &[Recv]);
        fn getNumberingSystems() -> [Str] = Lower::Rt("ts_intl_locale_numbering_systems", &[Recv]);
        fn getTimeZones() -> (Opt<[Str]>) = Lower::Rt("ts_intl_locale_time_zones", &[Recv]);
        fn getTextInfo() -> _ from locale_text_info_ty =
            Lower::Rt("ts_intl_locale_text_info", &[Recv, Ops]);
        fn getWeekInfo() -> _ from locale_week_info_ty =
            Lower::Rt("ts_intl_locale_week_info", &[Recv, Ops]);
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
        // The same in pieces. A numeric part carries a third key naming the
        // unit and a literal part does not, which is one record with an
        // optional field rather than two shapes: an optional field is what
        // gives a layout its presence word, and clearing that bit takes the
        // key off rather than setting it to `undefined`. `Object.keys` is the
        // question a null could not have answered.
        fn formatToParts(Num, Str) -> _ from relative_parts_ty =
            Lower::Rt("ts_intl_reltime_parts", &[Recv, At(0), At(1), Ops]);
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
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
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
    }

    "Intl.Segmenter" {
        opt1 supportedLocalesOf(_, _) -> [Str] =
            Lower::Custom(crate::build::lower::intl::segmenter_supported_locales);
    }

    "Intl.Segmenter.prototype" {
        // The granularity travels in the receiver's type, because it decides
        // the shape of what comes back: a word segment carries `isWordLike`
        // and the other two do not.
        fn segment(Str) -> _ from segments_ty =
            Lower::Rt("ts_intl_segmenter_segment", &[Recv, At(0)]);
        fn resolvedOptions() -> _ from resolved_ty =
            Lower::Custom(crate::build::lower::intl::resolved_options);
    }

    // What `segment` answers, which is node's own object rather than an array:
    // it is iterated, it answers `containing`, and a program that prints one
    // sees an object. `for...of` and a spread both walk it as the array
    // `ts_intl_segments_all` builds.
    "Segments.prototype" {
        // `containing` and the walk, which is the whole surface: node's
        // `Segments` carries no `input` of its own, the segments it hands over
        // carrying one each instead.
        fn containing(Num) -> _ from containing_ty =
            Lower::Custom(crate::build::lower::intl::segments_containing);
    }
}
