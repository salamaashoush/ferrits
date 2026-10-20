//! What an `Intl` construction resolved its options to.
//!
//! `resolvedOptions` is the one member here whose *shape* depends on what was
//! written at the call rather than only its value: `{ style: "currency" }`
//! answers three keys a decimal format does not have, and a `dateStyle`
//! answers one where the field options answer six. So there is no record in
//! `src/api/record.rs` for it and no fixed layout at all; the field list is
//! built where the options were written and interned per call site, exactly as
//! an object literal's is.
//!
//! **Nearly every value is settled while compiling.** The options were written
//! at the call, so `style`, `notation`, the digit bounds and the rest are
//! constants the emitter stores. What ICU decides is the locale, the numbering
//! system, the calendar, the time zone, the hour cycle, a currency's own
//! fraction digits and the date fields the pattern kept, and each of those is
//! one helper call. A `resolvedOptions` that asked ICU for all twenty would be
//! twenty calls to answer what the source already says.
//!
//! The other half of the shape is which construction a `resolvedOptions()`
//! belongs to, which is `Analysis::intl_at` and `Analysis::intl_of`: a `new`
//! expression, or a `const` bound to one. That is the same pair `src/regex/`
//! uses and for the same reason, and anything else is refused by name.

use std::sync::Arc;
use oxc_ast::ast::{Expression, NewExpression, ObjectPropertyKind};

use crate::ty::Ty;

/// What a value the record carries is, which decides the field's type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Str,
    Num,
    Bool,
    /// A list of strings, which is `pluralCategories` and nothing else.
    StrList,
}

/// A constant a live read takes beside the receiver.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Str(String),
    Num(f64),
}

/// One value in the record.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Num(f64),
    Bool(bool),
    /// Read off the formatter at run time: the helper that answers it, the
    /// constants it takes beside the receiver, and what it answers.
    Live(&'static str, Vec<Arg>, Kind),
}

impl Value {
    pub fn kind(&self) -> Kind {
        match self {
            Value::Str(_) => Kind::Str,
            Value::Num(_) => Kind::Num,
            Value::Bool(_) => Kind::Bool,
            Value::Live(_, _, k) => *k,
        }
    }

    pub fn ty(&self) -> Ty {
        match self.kind() {
            Kind::Str => Ty::Str,
            Kind::Num => Ty::Num,
            Kind::Bool => Ty::Bool,
            Kind::StrList => Ty::Array(Arc::new(Ty::Str)),
        }
    }
}

/// The record one construction's `resolvedOptions` answers, in node's own
/// enumeration order.
///
/// That is what `JSON.stringify` and `console.log` print,
/// and the layout the emitter lays out is alphabetical whatever this says.
#[derive(Clone, Debug, Default)]
pub struct Resolved {
    pub entries: Vec<(String, Value)>,
    /// Why this construction has no shape to answer with, where it has none.
    pub refusal: Option<String>,
}

impl Resolved {
    fn put(&mut self, key: &str, value: Value) {
        self.entries.push((key.to_string(), value));
    }

    fn text(&mut self, key: &str, value: &str) {
        self.put(key, Value::Str(value.to_string()));
    }

    fn count(&mut self, key: &str, value: f64) {
        self.put(key, Value::Num(value));
    }

    fn live(&mut self, key: &str, helper: &'static str, args: Vec<Arg>, kind: Kind) {
        self.put(key, Value::Live(helper, args, kind));
    }
}

/// Which of the eight surfaces a construction is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    Number,
    DateTime,
    Collator,
    Plural,
    List,
    Relative,
    Display,
    Segmenter,
    Duration,
}

impl Surface {
    /// The name a program writes, which is how `tc_new` finds this.
    pub fn of(name: &str) -> Option<Surface> {
        Some(match name {
            "Intl.NumberFormat" => Surface::Number,
            "Intl.DateTimeFormat" => Surface::DateTime,
            "Intl.Collator" => Surface::Collator,
            "Intl.PluralRules" => Surface::Plural,
            "Intl.ListFormat" => Surface::List,
            "Intl.RelativeTimeFormat" => Surface::Relative,
            "Intl.DisplayNames" => Surface::Display,
            "Intl.Segmenter" => Surface::Segmenter,
            "Intl.DurationFormat" => Surface::Duration,
            _ => return None,
        })
    }
}

// --------------------------------------------------------------- the options

/// The value written for an option, where the bag is at the call site.
fn property<'a>(opts: Option<&'a Expression<'a>>, key: &str) -> Option<&'a Expression<'a>> {
    let Some(Expression::ObjectExpression(o)) = opts.map(|e| e.without_parentheses()) else {
        return None;
    };
    o.properties.iter().find_map(|p| {
        let ObjectPropertyKind::ObjectProperty(p) = p else { return None };
        p.key.static_name().filter(|n| n == key).map(|_| &p.value)
    })
}

fn text<'a>(opts: Option<&'a Expression<'a>>, key: &str) -> Option<String> {
    match property(opts, key)?.without_parentheses() {
        Expression::StringLiteral(s) => Some(s.value.as_str().to_string()),
        _ => None,
    }
}

fn count<'a>(opts: Option<&'a Expression<'a>>, key: &str) -> Option<f64> {
    match property(opts, key)?.without_parentheses() {
        Expression::NumericLiteral(n) => Some(n.value),
        _ => None,
    }
}

fn flag<'a>(opts: Option<&'a Expression<'a>>, key: &str) -> Option<bool> {
    match property(opts, key)?.without_parentheses() {
        Expression::BooleanLiteral(b) => Some(b.value),
        _ => None,
    }
}

fn named(opts: Option<&Expression<'_>>, key: &str, default: &str) -> String {
    text(opts, key).unwrap_or_else(|| default.to_string())
}

// ---------------------------------------------------------------- the digits

/// `SetNumberFormatDigitOptions`, which decides which of the two digit pairs
/// the record carries and what each says.
///
/// The rule is the standard's and reads oddly until the three cases are named.
/// Writing only significant digits answers the significant pair and no
/// fraction pair; writing only fraction digits answers the other way; and a
/// compact number that wrote neither answers *both*, at 0 to 0 and 1 to 2,
/// under a `roundingPriority` of `morePrecision` the call never asked for.
/// Writing a priority answers both whatever else was written.
struct Digits {
    fraction: bool,
    significant: bool,
    priority: String,
}

fn digit_plan(opts: Option<&Expression<'_>>, notation: &str, one_pair: bool) -> Digits {
    let has_sd = count(opts, "minimumSignificantDigits").is_some()
        || count(opts, "maximumSignificantDigits").is_some();
    let has_fd = count(opts, "minimumFractionDigits").is_some()
        || count(opts, "maximumFractionDigits").is_some();
    let written = named(opts, "roundingPriority", "auto");
    let (mut significant, mut fraction) = (true, true);
    if written == "auto" {
        significant = has_sd;
        if has_sd || (!has_fd && notation == "compact") {
            fraction = false;
        }
    }
    // Neither wanted is the compact case, and it answers both under a priority
    // of its own.
    if !significant && !fraction {
        return Digits { fraction: true, significant: true, priority: "morePrecision".into() };
    }
    // `Intl.PluralRules` never reports both pairs where `Intl.NumberFormat`
    // does. Measured: `{ roundingPriority: "morePrecision",
    // maximumFractionDigits: 2, maximumSignificantDigits: 3 }` answers both
    // from a number format and the significant pair alone from plural rules,
    // and every non-`auto` priority is the same. That is node's, and the two
    // members resolve the same options, so it is written down rather than
    // derived.
    if one_pair && significant {
        return Digits { fraction: false, significant: true, priority: written };
    }
    Digits { fraction, significant, priority: written }
}

/// The digit fields, in node's order, which is the integer minimum and then
/// the fraction pair and then the significant one. Answers the rounding
/// priority the plan settled on, which `tail` writes out after whatever else
/// the surface reports.
fn digits(
    out: &mut Resolved,
    opts: Option<&Expression<'_>>,
    style: &str,
    notation: &str,
    one_pair: bool,
) -> String {
    let plan = digit_plan(opts, notation, one_pair);
    out.count("minimumIntegerDigits", count(opts, "minimumIntegerDigits").unwrap_or(1.0));
    // The compact case, which is the one where neither pair was asked for and
    // both are answered at values nothing wrote.
    let bare_compact = plan.priority == "morePrecision"
        && named(opts, "roundingPriority", "auto") == "auto";
    if plan.fraction {
        let (low, high) = if bare_compact {
            (Some(0.0), Some(0.0))
        } else {
            (count(opts, "minimumFractionDigits"), count(opts, "maximumFractionDigits"))
        };
        fraction_pair(out, style, opts, low, high);
    }
    if plan.significant {
        let (low, high) = if bare_compact {
            (1.0, 2.0)
        } else {
            (
                count(opts, "minimumSignificantDigits").unwrap_or(1.0),
                count(opts, "maximumSignificantDigits").unwrap_or(21.0),
            )
        };
        out.count("minimumSignificantDigits", low);
        out.count("maximumSignificantDigits", high);
    }
    plan.priority
}

/// The fraction pair, whose defaults are the style's.
///
/// A currency's are the currency's own, which yen writes as nought and dinar
/// as three and only ICU knows, so that pair is a live read: the standard
/// raises an unwritten maximum to meet the minimum and lowers an unwritten
/// minimum to meet the maximum, and both bounds go to the helper.
fn fraction_pair(
    out: &mut Resolved,
    style: &str,
    opts: Option<&Expression<'_>>,
    low: Option<f64>,
    high: Option<f64>,
) {
    let (low_default, high_default): (f64, f64) = match style {
        "percent" => (0.0, 0.0),
        _ => (0.0, 3.0),
    };
    if style == "currency" {
        let code = text(opts, "currency").unwrap_or_default().to_ascii_uppercase();
        for (key, want_max) in [("minimumFractionDigits", 0.0), ("maximumFractionDigits", 1.0)] {
            out.live(
                key,
                "ts_intl_fraction_digits",
                vec![
                    Arg::Str(code.clone()),
                    Arg::Num(low.unwrap_or(-1.0)),
                    Arg::Num(high.unwrap_or(-1.0)),
                    Arg::Num(want_max),
                ],
                Kind::Num,
            );
        }
        return;
    }
    let min = low.unwrap_or_else(|| low_default.min(high.unwrap_or(low_default)));
    let max = high.unwrap_or_else(|| high_default.max(min));
    out.count("minimumFractionDigits", min);
    out.count("maximumFractionDigits", max);
}

// -------------------------------------------------------------- the surfaces

/// The record a construction's `resolvedOptions` answers.
pub fn resolve<'a>(surface: Surface, n: &'a NewExpression<'a>) -> Resolved {
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let mut out = Resolved::default();
    if surface == Surface::DateTime {
        // A day period beside an hour survives into the pattern only where the
        // resolved cycle is a twelve-hour one, which the locale decides unless
        // the call pinned it: `{ dayPeriod: "long", hour: "numeric" }` reports
        // a `dayPeriod` in `en-US` and none in `en-GB`, both of them writing
        // the same options.
        if text(opts, "dayPeriod").is_some() && text(opts, "hour").is_some() {
            out.refusal = Some(
                "`resolvedOptions` on a format that wrote a `dayPeriod` beside an `hour` \
                 reports whatever the pattern kept, which is the generator's: `en-US` \
                 reports the day period, `en-GB` drops it for having a twenty-four hour \
                 cycle, and `ee` adds a minute nobody asked for. Leaving the hour out \
                 settles it, the day period then being the whole format"
                    .to_string(),
            );
            return out;
        }
        out.refusal = written_calendar(n, opts).map(|c| {
            format!(
                "`resolvedOptions` on a format that wrote `calendar: \"{c}\"` reports the \
                 fields the *pattern* kept, and which those are is ICU's: the Japanese \
                 calendar adds an era to a numeric date and the Chinese one drops the \
                 year, both only where the locale has no short pattern of its own for it. \
                 A format that names no calendar reports the fields it was given, which is \
                 settled here"
            )
        });
    }
    match surface {
        Surface::Number => number(&mut out, opts),
        Surface::DateTime => datetime(&mut out, opts),
        Surface::Collator => collator(&mut out, opts),
        Surface::Plural => plural(&mut out, opts),
        Surface::List => list(&mut out, opts),
        Surface::Relative => relative(&mut out, opts),
        Surface::Display => display(&mut out, opts),
        Surface::Segmenter => segmenter(&mut out, opts),
        Surface::Duration => duration(&mut out, opts),
    }
    out
}

/// A calendar named at the construction, as an option or as the locale's own
/// `ca` keyword where the tag was written out.
fn written_calendar<'a>(
    n: &'a NewExpression<'a>,
    opts: Option<&'a Expression<'a>>,
) -> Option<String> {
    if let Some(c) = text(opts, "calendar") {
        return Some(c);
    }
    let Some(Expression::StringLiteral(tag)) = n.arguments.first().and_then(|a| a.as_expression())
    else {
        return None;
    };
    let text = tag.value.to_ascii_lowercase();
    let rest = text.split("-u-").nth(1)?;
    let mut parts = rest.split('-');
    while let Some(key) = parts.next() {
        if key == "ca" {
            return parts.next().map(str::to_string);
        }
    }
    None
}

fn number(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    // A written `numberingSystem` is not part of the locale: node reports
    // `th-TH` for a `th-TH-u-nu-thai` whose option said `arab`.
    out.live(
        "locale",
        "ts_intl_number_locale",
        vec![Arg::Str(text(opts, "numberingSystem").unwrap_or_default())],
        Kind::Str,
    );
    out.live(
        "numberingSystem",
        "ts_intl_number_numbering",
        vec![Arg::Str(text(opts, "numberingSystem").unwrap_or_default())],
        Kind::Str,
    );
    let style = named(opts, "style", "decimal");
    out.text("style", &style);
    if style == "currency" {
        out.text("currency", &text(opts, "currency").unwrap_or_default().to_ascii_uppercase());
        out.text("currencyDisplay", &named(opts, "currencyDisplay", "symbol"));
        out.text("currencySign", &named(opts, "currencySign", "standard"));
    }
    if style == "unit" {
        out.text("unit", &text(opts, "unit").unwrap_or_default());
        out.text("unitDisplay", &named(opts, "unitDisplay", "short"));
    }
    let notation = named(opts, "notation", "standard");
    let priority = digits(out, opts, &style, &notation, false);
    grouping(out, opts, &notation);
    out.text("notation", &notation);
    if notation == "compact" {
        out.text("compactDisplay", &named(opts, "compactDisplay", "short"));
    }
    out.text("signDisplay", &named(opts, "signDisplay", "auto"));
    tail(out, opts, &priority);
}

/// `useGrouping`, whose resolved value is a string except for the one spelling
/// that is a boolean: `false` answers `false` and `true` answers `"always"`.
/// The default is `"min2"` under compact notation and `"auto"` otherwise.
fn grouping(out: &mut Resolved, opts: Option<&Expression<'_>>, notation: &str) {
    let value = match flag(opts, "useGrouping") {
        Some(false) => Value::Bool(false),
        Some(true) => Value::Str("always".into()),
        // `"true"` and `"false"` written as strings are the standard's legacy
        // spelling and resolve to `auto`, which is not what either boolean
        // does.
        None => Value::Str(match text(opts, "useGrouping").as_deref() {
            Some("true") | Some("false") => "auto".into(),
            Some(w) => w.to_string(),
            None if notation == "compact" => "min2".into(),
            None => "auto".into(),
        }),
    };
    out.put("useGrouping", value);
}

/// The four every digit-taking surface ends with, and the priority the digit
/// plan settled rather than the one the call wrote.
fn tail(out: &mut Resolved, opts: Option<&Expression<'_>>, priority: &str) {
    out.count("roundingIncrement", count(opts, "roundingIncrement").unwrap_or(1.0));
    out.text("roundingMode", &named(opts, "roundingMode", "halfExpand"));
    out.text("roundingPriority", priority);
    out.text("trailingZeroDisplay", &named(opts, "trailingZeroDisplay", "auto"));
}

/// Every field option a date-time format may report, in node's order, and the
/// ICU field each is read back from.
///
/// The *values* are the pattern's rather than the call's: `{ minute: "2-digit" }`
/// resolves to `numeric` in `en-US` and `{ hour: "2-digit", minute: "numeric" }`
/// resolves to a 2-digit minute, because what the generator answered is what
/// the format writes. The *keys* are the call's, which is what lets the shape
/// be settled here.
pub const DATE_FIELDS: &[&str] = &[
    "weekday",
    "era",
    "year",
    "month",
    "day",
    "dayPeriod",
    "hour",
    "minute",
    "second",
    "fractionalSecondDigits",
    "timeZoneName",
];

fn datetime(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    out.live(
        "locale",
        "ts_intl_datetime_locale",
        vec![
            Arg::Str(text(opts, "numberingSystem").unwrap_or_default()),
            Arg::Str(text(opts, "calendar").unwrap_or_default()),
            // `*` where a `hour12` settled the cycle without naming one: the
            // key comes off the locale either way.
            Arg::Str(match (flag(opts, "hour12"), text(opts, "hourCycle")) {
                (Some(_), _) => "*".to_string(),
                (None, Some(c)) => c,
                (None, None) => String::new(),
            }),
        ],
        Kind::Str,
    );
    out.live(
        "calendar",
        "ts_intl_datetime_calendar",
        vec![Arg::Str(text(opts, "calendar").unwrap_or_default())],
        Kind::Str,
    );
    out.live(
        "numberingSystem",
        "ts_intl_datetime_numbering",
        vec![Arg::Str(text(opts, "numberingSystem").unwrap_or_default())],
        Kind::Str,
    );
    // The zone the format was opened with rather than the option, because the
    // option may be an expression: this is the one of them that may.
    out.live("timeZone", "ts_intl_datetime_zone", vec![], Kind::Str);
    let styled = text(opts, "dateStyle").is_some() || text(opts, "timeStyle").is_some();
    let implied = date_defaults(opts, styled);
    let has_hour = text(opts, "timeStyle").is_some()
        || text(opts, "hour").is_some()
        || implied.contains(&"hour");
    if has_hour {
        out.live("hourCycle", "ts_intl_datetime_cycle", vec![], Kind::Str);
        out.live("hour12", "ts_intl_datetime_hour12", vec![], Kind::Bool);
    }
    if !styled {
        for key in DATE_FIELDS {
            let written = text(opts, key).is_some()
                || (*key == "fractionalSecondDigits" && count(opts, key).is_some());
            if !written && !implied.contains(key) {
                continue;
            }
            // The one field whose resolved value is a count rather than a
            // width, and the one read out of the pattern by its own letter.
            let (helper, kind) = if *key == "fractionalSecondDigits" {
                ("ts_intl_datetime_digits", Kind::Num)
            } else {
                ("ts_intl_datetime_field", Kind::Str)
            };
            out.live(key, helper, vec![Arg::Str((*key).to_string())], kind);
        }
    }
    if let Some(s) = text(opts, "dateStyle") {
        out.text("dateStyle", &s);
    }
    if let Some(s) = text(opts, "timeStyle") {
        out.text("timeStyle", &s);
    }
}

/// `ToDateTimeOptions("any", "date")`, which is the question
/// `new Intl.DateTimeFormat` asks: a bag that named no field is a numeric
/// date.
fn date_defaults(opts: Option<&Expression<'_>>, styled: bool) -> &'static [&'static str] {
    if styled {
        return &[];
    }
    for key in DATE_FIELDS {
        if text(opts, key).is_some()
            || (*key == "fractionalSecondDigits" && count(opts, key).is_some())
        {
            return &[];
        }
    }
    &["year", "month", "day"]
}

fn collator(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    let usage = named(opts, "usage", "sort");
    // `usage: "search"` selects a collation of its own, and the standard says
    // the option is not read beside it.
    let collation =
        if usage == "search" { String::new() } else { text(opts, "collation").unwrap_or_default() };
    // The collation reaches the locale too: the standard resolves the option
    // through the same `co` key a locale keyword would have written, so
    // `new Intl.Collator("de-DE", { collation: "phonebk" })` reports
    // `de-u-co-phonebk`.
    out.live(
        "locale",
        "ts_intl_collator_locale",
        vec![
            Arg::Str(collation.clone()),
            Arg::Str(match flag(opts, "numeric") {
                Some(true) => "yes".into(),
                Some(false) => "no".into(),
                None => String::new(),
            }),
            Arg::Str(text(opts, "caseFirst").map_or(String::new(), |c| {
                if c == "false" { "no".into() } else { c }
            })),
        ],
        Kind::Str,
    );
    out.text("usage", &usage);
    out.text("sensitivity", &named(opts, "sensitivity", "variant"));
    // Read back off the collator rather than folded: `th` ignores punctuation
    // without being asked, and `numeric` and `caseFirst` reach it through the
    // locale's `kn` and `kf` keywords as well as through the options.
    out.live("ignorePunctuation", "ts_intl_collator_shifted", vec![], Kind::Bool);
    // `usage: "search"` has a collation of its own and reports none, whatever
    // the locale's default would have been: `zh` sorts by pinyin and answers
    // `default` here.
    if usage == "search" {
        out.text("collation", "default");
    } else {
        out.live(
            "collation",
            "ts_intl_collator_collation",
            vec![Arg::Str(collation)],
            Kind::Str,
        );
    }
    out.live("numeric", "ts_intl_collator_numeric", vec![], Kind::Bool);
    out.live("caseFirst", "ts_intl_collator_case_first", vec![], Kind::Str);
}

fn plural(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    out.live("locale", "ts_intl_plural_locale", vec![], Kind::Str);
    out.text("type", &named(opts, "type", "cardinal"));
    // `Intl.PluralRules` has no `notation` option and reports one anyway.
    out.text("notation", "standard");
    let priority = digits(out, opts, "decimal", "standard", true);
    out.live("pluralCategories", "ts_intl_plural_categories", vec![], Kind::StrList);
    tail(out, opts, &priority);
}

fn list(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    out.live("locale", "ts_intl_list_locale", vec![], Kind::Str);
    out.text("type", &named(opts, "type", "conjunction"));
    out.text("style", &named(opts, "style", "long"));
}

/// The ten units a duration names, in the order the standard reports them.
const DURATION_UNITS: &[&str] = &[
    "years", "months", "weeks", "days", "hours",
    "minutes", "seconds", "milliseconds", "microseconds", "nanoseconds",
];

/// Twenty-three keys, twenty of which are a unit's width and whether it shows.
///
/// Only `digital` gives a unit a default of its own, and it gives one to three
/// of them: an hour is `numeric` and shown whatever it holds, a minute and a
/// second are `2-digit` and the same. Everything else takes the style's own
/// name, and a unit the call gave a width of its own is always shown.
fn duration(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    out.live("locale", "ts_intl_duration_locale", vec![], Kind::Str);
    out.live("numberingSystem", "ts_intl_duration_numbering", vec![], Kind::Str);
    let style = named(opts, "style", "short");
    out.text("style", &style);
    // An hour written `numeric` or `2-digit` takes every unit under it with
    // it: what follows in the chain is written as a number too, because they
    // are one `5:06:07.008` rather than a list. That is the whole of what
    // `digital` is, and a call may ask for it a unit at a time.
    let mut numeric = false;
    for (at, unit) in DURATION_UNITS.iter().enumerate() {
        let (mut width, mut display) = match (style.as_str(), at) {
            ("digital", 4) => ("numeric", "always"),
            ("digital", 5 | 6) => ("2-digit", "always"),
            ("digital", 7..=9) => ("numeric", "auto"),
            ("digital", _) => ("short", "auto"),
            (s, _) => (s, "auto"),
        };
        // Whether an *earlier* unit put the chain into its numeric form, which
        // is the question this unit's default turns on: the one that started
        // it keeps the display a written width earns.
        let coerced = numeric;
        if coerced {
            let (w, d) = if at <= 6 { ("2-digit", "always") } else { ("numeric", "auto") };
            width = w;
            display = d;
        }
        let written = property(opts, unit).is_some();
        let got = named(opts, unit, width);
        if at >= 4 && (got == "numeric" || got == "2-digit") {
            numeric = true;
        }
        out.text(unit, &got);
        let key = format!("{unit}Display");
        // A unit the call gave a width of its own is shown whatever it holds,
        // which is what `{ years: "long" }` of an hour reports and prints. One
        // the chain coerced keeps the display the coercion gave it.
        let default = if written && !coerced { "always" } else { display };
        out.text(&key, &named(opts, &key, default));
    }
    if let Some(n) = count(opts, "fractionalDigits") {
        out.count("fractionalDigits", n);
    }
}

fn relative(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    out.live("locale", "ts_intl_reltime_locale", vec![], Kind::Str);
    out.text("style", &named(opts, "style", "long"));
    out.text("numeric", &named(opts, "numeric", "always"));
    out.live("numberingSystem", "ts_intl_reltime_numbering", vec![], Kind::Str);
}

fn display(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    out.live("locale", "ts_intl_display_locale", vec![], Kind::Str);
    out.text("style", &named(opts, "style", "long"));
    let kind = named(opts, "type", "language");
    out.text("type", &kind);
    out.text("fallback", &named(opts, "fallback", "code"));
    // Only a language has a display of its own to report.
    if kind == "language" {
        out.text("languageDisplay", &named(opts, "languageDisplay", "dialect"));
    }
}

fn segmenter(out: &mut Resolved, opts: Option<&Expression<'_>>) {
    out.live("locale", "ts_intl_segmenter_locale", vec![], Kind::Str);
    out.text("granularity", &named(opts, "granularity", "grapheme"));
}
