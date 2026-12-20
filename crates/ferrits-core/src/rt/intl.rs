//! `Intl`, which is ICU4C bound directly.
//!
//! Every option a program writes becomes an ICU *skeleton* at compile time,
//! which is one string rather than a dozen folded constants: `{ style:
//! "currency", currency: "EUR", currencySign: "accounting" }` is
//! `currency/EUR sign-accounting` before the program runs. So the surface here
//! is a locale, a skeleton and a value, and everything ECMA-402 can express
//! goes through the same three.
//!
//! `intl.c` is a translation unit of its own, so a program that never writes
//! `Intl` links none of it and asks the linker for none of ICU either.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // A slot, a locale and a skeleton. The slot is where a formatter built
    // from constants lives for the whole program, which is the thing a JIT
    // cannot do: node rebuilds one on every construction because any string
    // can reach it at run time. A locale the compiler cannot see passes a null
    // slot and is opened per call, as node's is.
    rt(
        "ts_intl_number_new",
        "ptr",
        &["ptr", "ptr", "ptr", "ptr", "double", "double"],
        Flag::NONE,
    ),
    // The same without an object: `toLocaleString` builds one formatter,
    // formats once and throws it away, so this holds it on the stack.
    rt(
        "ts_intl_number_once",
        "ptr",
        &["ptr", "double", "ptr", "ptr", "ptr", "double", "double"],
        Flag::NONE,
    ),
    rt(
        "ts_intl_decimal_once",
        "ptr",
        &["ptr", "ptr", "ptr", "ptr", "ptr", "double", "double"],
        Flag::NONE,
    ),
    rt("ts_intl_number_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_format", "ptr", &["ptr", "double"], Flag::NONE),
    // The same split into the pieces node names, whose record's counting pair
    // travels as an argument: a shape's id is interning order, so the runtime
    // is handed the table and never names the shape.
    rt("ts_intl_number_parts", "ptr", &["ptr", "double", "ptr"], Flag::NONE),
    // A range, which is ICU's own formatter over the same skeleton: what it
    // collapses and how it writes two numbers that turn out to be equal are
    // rules with a hundred locales behind them.
    rt("ts_intl_number_format_range", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt(
        "ts_intl_number_range_parts",
        "ptr",
        &["ptr", "double", "double", "ptr"],
        Flag::NONE,
    ),
    rt("ts_intl_number_locale", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_numbering", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // What `resolvedOptions` cannot fold: a currency's own fraction digits,
    // finished the way the standard finishes them.
    rt(
        "ts_intl_fraction_digits",
        "double",
        &["ptr", "ptr", "double", "double", "double"],
        Flag::NOUNWIND,
    ),
    // `new Intl.ListFormat(locales, { type, style })`, which is the two
    // constants ICU's own list formatter takes and nothing else.
    rt("ts_intl_list_new", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_intl_list_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_format", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_parts", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_intl_list_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    // `new Intl.PluralRules(locales, { type, ...digits })`. The digit options
    // are the skeleton, because they decide the answer rather than only its
    // shape: the category is the number's *as written*, so a minimum fraction
    // digit moves English's 1 from `one` to `other`. ICU selects on a
    // formatted number for exactly that reason.
    rt("ts_intl_plural_new", "ptr", &["ptr", "ptr", "double", "ptr"], Flag::NONE),
    rt("ts_intl_plural_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_plural_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_plural_select", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_intl_plural_select_range", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_intl_plural_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_plural_categories", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_intl_plural_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_plural_supported_many", "ptr", &["ptr"], Flag::NONE),
    // The canonical spelling of a tag, and whether there is data under it.
    // Both are about a locale rather than about a formatter, so neither takes
    // one: `Intl.getCanonicalLocales` is a static and answers for a tag no
    // constructor ever saw.
    // The one member that answers about the package rather than about a
    // formatter: six keys and six of ICU's own enumerations.
    rt("ts_intl_supported_values", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_canonical_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_canonical_many", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_supported_many", "ptr", &["ptr"], Flag::NONE),
    // Its own pair, because ICU's packages do not carry the same set of
    // locales: one may have numbers of its own and borrow its lists, and
    // `supportedLocalesOf` reports each surface's own answer.
    rt("ts_intl_list_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_list_supported_many", "ptr", &["ptr"], Flag::NONE),
    // `new Intl.Collator(locales, options)`. Six folded constants and one
    // string: `collation` is a keyword on the locale identifier rather than an
    // attribute, which is where the standard puts it too, so it travels as the
    // text the call wrote.
    rt(
        "ts_intl_collator_new",
        "ptr",
        &["ptr", "double", "double", "double", "double", "double", "ptr"],
        Flag::NONE,
    ),
    rt("ts_intl_collator_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_collator_drop", "void", &["ptr"], Flag::NOUNWIND),
    // `ucol_strcollUTF8` under it, so sorting an array of strings converts
    // nothing: a string here is already the form ICU compares.
    rt("ts_intl_collator_compare", "double", &["ptr", "ptr", "ptr"], Flag::NONE),
    // `localeCompare(b, locales, options)`: a slot, the two strings, then
    // what `ts_intl_collator_new` takes.
    rt(
        "ts_intl_collator_once",
        "double",
        &["ptr", "ptr", "ptr", "ptr", "double", "double", "double", "double", "double", "ptr"],
        Flag::NONE,
    ),
    rt("ts_intl_collator_locale", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // The three ICU keeps as attributes, read back off the collator: `th`
    // ignores punctuation without being asked, and the locale's `kn` and `kf`
    // keywords reach a collator as the options do.
    rt("ts_intl_collator_shifted", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_collator_numeric", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_collator_case_first", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_collator_collation", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_collator_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_collator_supported_many", "ptr", &["ptr"], Flag::NONE),
    // `new Intl.RelativeTimeFormat(locales, { numeric, style })`.
    // `Intl.DurationFormat`, whose twenty options are two constant strings:
    // one character per unit for the width and one for whether a zero shows.
    rt("ts_intl_duration_new", "ptr", &["ptr", "ptr", "ptr", "double", "double"], Flag::NONE),
    rt("ts_intl_duration_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_duration_drop", "void", &["ptr"], Flag::NOUNWIND),
    // Ten doubles, one per unit. A field the duration does not name is the
    // reserved NaN an optional number already is, so which were written needs
    // no word of its own.
    rt(
        "ts_intl_duration_format",
        "ptr",
        &["ptr", "double", "double", "double", "double", "double", "double", "double",
          "double", "double", "double"],
        Flag::NONE,
    ),
    // The same split into the pieces node names. A list separator is text no
    // item owns, and that is exactly where the `unit` key is left off.
    rt(
        "ts_intl_duration_parts",
        "ptr",
        &["ptr", "double", "double", "double", "double", "double", "double", "double",
          "double", "double", "double", "ptr"],
        Flag::NONE,
    ),
    // `Intl.Locale`, which opens nothing: every member is a question
    // `uloc_*` answers about one identifier, and the identifier is the state.
    rt("ts_intl_locale_new", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_intl_locale_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_string", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_base", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_part", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_intl_locale_keyword", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_numeric", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_grow", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_intl_locale_calendars", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_collations", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_hour_cycles", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_numbering_systems", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_time_zones", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_text_info", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_locale_week_info", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_duration_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_duration_numbering", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_reltime_new", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_intl_reltime_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_reltime_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_reltime_format", "ptr", &["ptr", "double", "ptr"], Flag::NONE),
    // The same in pieces. The unit is the call's own rather than anything read
    // out of the text, and the piece the number did not cover carries no unit
    // key at all, which is the layout's presence word rather than a null.
    rt("ts_intl_reltime_parts", "ptr", &["ptr", "double", "ptr", "ptr"], Flag::NONE),
    rt("ts_intl_reltime_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_reltime_numbering", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_reltime_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_reltime_supported_many", "ptr", &["ptr"], Flag::NONE),
    // `new Intl.DisplayNames(locales, { type, style, fallback,
    // languageDisplay })`, all four folded.
    rt(
        "ts_intl_display_new",
        "ptr",
        &["ptr", "double", "double", "double", "double"],
        Flag::NONE,
    ),
    rt("ts_intl_display_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_display_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_display_of", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_intl_display_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_display_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_display_supported_many", "ptr", &["ptr"], Flag::NONE),
    // `new Intl.DateTimeFormat(locales, options)`: a locale, a skeleton, a
    // zone and the two lengths. The skeleton is a constant string the way the
    // number one is, and the two lengths are -1 where the call wrote neither,
    // which is what puts it on the skeleton path.
    rt(
        "ts_intl_datetime_new",
        "ptr",
        &["ptr", "ptr", "ptr", "ptr", "ptr", "double", "double", "double"],
        Flag::NONE,
    ),
    // The same without an object: `date.toLocaleString(locales, options)` is
    // one formatter, one format and nothing left over, and behind the slot the
    // formatter is the program's rather than the call's.
    rt(
        "ts_intl_datetime_once",
        "ptr",
        &["ptr", "double", "ptr", "ptr", "ptr", "ptr", "double", "double", "double"],
        Flag::NONE,
    ),
    rt("ts_intl_datetime_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_format", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_intl_datetime_parts", "ptr", &["ptr", "double", "ptr"], Flag::NONE),
    rt("ts_intl_datetime_format_range", "ptr", &["ptr", "double", "double"], Flag::NONE),
    // The same in pieces. A date interval reports its fields and its two spans
    // over one text, so unlike the number half there is nothing to reconstruct.
    rt(
        "ts_intl_datetime_range_parts",
        "ptr",
        &["ptr", "double", "double", "ptr"],
        Flag::NONE,
    ),
    rt("ts_intl_datetime_locale", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // What a date-time format resolved to, most of it read back off the
    // pattern: the fields the generator kept are the ones node reports, at the
    // widths it chose rather than the ones the call asked for.
    rt("ts_intl_datetime_calendar", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_numbering", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_zone", "ptr", &["ptr"], Flag::NOUNWIND),
    // `Date.prototype.toString` and `toTimeString`. The prefix is what the
    // data slicer reads: `ts_intl_zone` is the zone names and nothing else a
    // date format would carry.
    rt("ts_intl_zone_date_string", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_zone_time_string", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_datetime_cycle", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_hour12", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_field", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_digits", "double", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_datetime_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_datetime_supported_many", "ptr", &["ptr"], Flag::NONE),
    // `new Intl.Segmenter(locales, { granularity })`, and the two halves of
    // what it answers. `segment` converts the input to UTF-16 once and keeps
    // it, which is what makes `containing` a lookup rather than a second
    // conversion and what makes the indices node's: ICU counts UTF-16 and so
    // does a string's own `length` here.
    rt("ts_intl_segmenter_new", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_intl_segmenter_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_segmenter_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_segmenter_segment", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_intl_segmenter_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_segmenter_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_segmenter_supported_many", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_segments_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_segments_drop", "void", &["ptr"], Flag::NOUNWIND),
    // The element operations travel as an argument, because which record a
    // segment is depends on the granularity and the shape's id is interning
    // order rather than anything the runtime knows.
    rt("ts_intl_segments_all", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_intl_segments_containing", "ptr", &["ptr", "double"], Flag::NONE),
];
