//! `Intl`: the two statics that take a locale rather than a formatter, and the
//! skeleton an option bag compiles to.
//!
//! **An option bag becomes one ICU skeleton, at compile time.** That is what
//! ECMA-402's options were designed for: `{ style: "currency", currency:
//! "EUR", currencySign: "accounting" }` is the constant string
//! `currency/EUR sign-accounting`, and the runtime hands it to
//! `unumf_openForSkeletonAndLocale` and formats. Node negotiates the locale,
//! resolves the options against what the data has and builds the state on
//! every construction; here the resolution is a string literal in the
//! program's own constant pool.
//!
//! An option nobody wrote is left out of the skeleton rather than defaulted
//! here. ICU's defaults *are* ECMA-402's defaults, being where node's come
//! from, so a currency's fraction digits, the compact notation's two
//! significant digits and a percent's zero are all ICU's to decide. A table of
//! them on this side would be a second place to be wrong.

use super::super::*;
use super::Cx;

/// The names each option may take, and what each becomes in a skeleton.
///
/// A written value that is not one of these is refused naming it, which is
/// what the standard does at run time and what the option types would do if a
/// constructor were a member the table could spell.
const STYLE: &[&str] = &["decimal", "percent", "currency", "unit"];
const NOTATION: &[&str] = &["standard", "scientific", "engineering", "compact"];
const COMPACT_DISPLAY: &[&str] = &["short", "long"];
const SIGN: &[&str] = &["auto", "never", "always", "exceptZero", "negative"];
const GROUPING: &[&str] = &["auto", "always", "never", "min2"];
const CURRENCY_DISPLAY: &[&str] = &["symbol", "narrowSymbol", "code", "name"];
const CURRENCY_SIGN: &[&str] = &["standard", "accounting"];
const UNIT_DISPLAY: &[&str] = &["short", "narrow", "long"];
const PRIORITY: &[&str] = &["auto", "morePrecision", "lessPrecision"];
const TRAILING: &[&str] = &["auto", "stripIfInteger"];
const PLURAL_TYPE: &[&str] = &["cardinal", "ordinal"];
const LIST_TYPE: &[&str] = &["conjunction", "disjunction", "unit"];
const LIST_STYLE: &[&str] = &["long", "short", "narrow"];
const COLLATOR_USAGE: &[&str] = &["sort", "search"];
/// ICU's four strengths under ECMA-402's names for them, except `case`, which
/// is a tertiary comparison with the accents off and no strength of its own.
/// `ts_intl_collator_new` turns the case level on for it.
const SENSITIVITY: &[&str] = &["base", "accent", "case", "variant"];
const CASE_FIRST: &[&str] = &["false", "upper", "lower"];
const RELATIVE_NUMERIC: &[&str] = &["auto", "always"];
const RELATIVE_STYLE: &[&str] = &["long", "short", "narrow"];
const DISPLAY_TYPE: &[&str] =
    &["language", "region", "script", "currency", "calendar", "dateTimeField"];
const DISPLAY_STYLE: &[&str] = &["long", "short", "narrow"];
const DISPLAY_FALLBACK: &[&str] = &["none", "code"];
const LANGUAGE_DISPLAY: &[&str] = &["dialect", "standard"];

/// ECMA-402's nine rounding modes, under ICU's names for the same nine.
const ROUNDING: &[(&str, &str)] = &[
    ("ceil", "ceiling"),
    ("floor", "floor"),
    ("expand", "up"),
    ("trunc", "down"),
    ("halfCeil", "half-ceiling"),
    ("halfFloor", "half-floor"),
    ("halfExpand", "half-up"),
    ("halfTrunc", "half-down"),
    ("halfEven", "half-even"),
];

/// The units ECMA-402 sanctions, which is a closed list: a program may write
/// one of these or two of them joined by `-per-`, and nothing else. Refused
/// here by name rather than by ICU at run time, because the compiler can see
/// which one was written.
const UNITS: &[&str] = &[
    "acre", "bit", "byte", "celsius", "centimeter", "day", "degree", "fahrenheit",
    "fluid-ounce", "foot", "gallon", "gigabit", "gigabyte", "gram", "hectare", "hour",
    "inch", "kilobit", "kilobyte", "kilogram", "kilometer", "liter", "megabit",
    "megabyte", "meter", "microsecond", "mile", "mile-scandinavian", "milliliter",
    "millimeter", "millisecond", "minute", "month", "nanosecond", "ounce", "percent",
    "petabyte", "pound", "second", "stone", "terabit", "terabyte", "week", "yard",
    "year",
];

/// `Intl.getCanonicalLocales(x)`, where `x` is a tag or a list of them.
pub fn canonical_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_canonical_one", "ts_intl_canonical_many")
}

/// `Intl.NumberFormat.supportedLocalesOf(x)`, which is the same shape and
/// keeps only the tags there is data under.
pub fn supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_supported_one", "ts_intl_supported_many")
}

/// The same for lists, which carry a different set: a locale may have numbers
/// of its own and borrow its lists.
pub fn list_supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_list_supported_one", "ts_intl_list_supported_many")
}

/// The same for plural rules, whose set is smaller again.
pub fn plural_supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_plural_supported_one", "ts_intl_plural_supported_many")
}

/// And one apiece for the three bound here, because ICU keeps their data in
/// different places: collation is a package of its own, the relative units are
/// a key in the locale's bundle and the display names are another.
pub fn collator_supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_collator_supported_one", "ts_intl_collator_supported_many")
}

pub fn relative_supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_reltime_supported_one", "ts_intl_reltime_supported_many")
}

pub fn display_supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_display_supported_one", "ts_intl_display_supported_many")
}

/// A tag or a list of them, as the list every one of these answers.
///
/// Two helpers rather than one, because the argument is one shape or the other
/// and the type says which, so nothing has to be wrapped at run time to find
/// out.
fn locale_list<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    one: &'static str,
    many: &'static str,
) -> R<(RValue, Ty, Repr)> {
    let out = Ty::Array(Box::new(Ty::Str));
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        let rv = b.rt_call(many, vec![Operand::Const(Const::Undef)], out.clone(), Repr::F64);
        return Ok((rv, out, Repr::F64));
    };
    let (rv, ty, repr) = b.expr(e)?;
    let value = b.materialise(rv, ty.clone(), repr);
    let helper = if ty.inner() == &Ty::Str { one } else { many };
    let rv = b.rt_call(helper, vec![value], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `(1234.5).toLocaleString(locales, options)`, which is the same formatter
/// with no object left over.
pub fn number_to_locale<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let rest = number_args(b, cx.call.arguments.first(), cx.call.arguments.get(1), cx.span)?;
    // The slot comes first, then the value, then the locale and the skeleton.
    let mut args = vec![rest[0].clone(), recv];
    args.extend(rest[1..].iter().cloned());
    let rv = b.rt_call("ts_intl_number_once", args, Ty::Str, Repr::F64);
    Ok((rv, Ty::Str, Repr::F64))
}

/// `new Intl.NumberFormat(locales, options)`, as a locale and a skeleton.
pub fn number_format_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    number_args(b, n.arguments.first(), n.arguments.get(1), n.span)
}

fn number_args<'a>(
    b: &mut Builder<'a>,
    locales: Option<&'a Argument<'a>>,
    options: Option<&'a Argument<'a>>,
    span: Span,
) -> R<Vec<Operand>> {
    let opts = options.and_then(|a| a.as_expression());
    let skeleton = number_skeleton(b, opts, span)?;
    // What the call wrote about the fraction, for the one case the skeleton
    // above could not settle: a currency amount with one bound and not the
    // other. Minus one is "nothing written", and everywhere else both are.
    // They go in the slot key too, or two calls differing only here would
    // share one formatter.
    let (low, high) = match named(b, opts, "style", STYLE, "decimal", span)?.as_str() {
        "currency" => (
            count(b, opts, "minimumFractionDigits", span)?.unwrap_or(-1),
            count(b, opts, "maximumFractionDigits", span)?.unwrap_or(-1),
        ),
        _ => (-1, -1),
    };
    let slot = formatter_slot(b, locales, &format!("{skeleton} {low} {high}"));
    let tag = locale_operand(b, locales)?;
    let at = b.intern(&skeleton);
    Ok(vec![
        slot,
        tag,
        Operand::Const(Const::Str(at)),
        Operand::Const(Const::F64((low as f64).to_bits())),
        Operand::Const(Const::F64((high as f64).to_bits())),
    ])
}

/// Where the formatter for this call site lives, when the compiler can see
/// enough to know it is the same one every time.
///
/// That is a written locale, or none at all, which is the host's and settled
/// for the run. The key is the pair, so two call sites written the same way
/// share one formatter and one built for `de-DE` is not handed to `fr`.
/// Anything else answers null and is opened per call, which is what node does
/// for every call.
fn formatter_slot<'a>(
    b: &mut Builder<'a>,
    locales: Option<&'a Argument<'a>>,
    skeleton: &str,
) -> Operand {
    let tag = match locales.and_then(|a| a.as_expression()) {
        None => String::new(),
        Some(Expression::StringLiteral(s)) => s.value.to_string(),
        Some(_) => return Operand::Const(Const::Undef),
    };
    let key = b.intern(&format!("\u{1}intl\u{1}{tag}\u{1}{skeleton}"));
    Operand::Const(Const::IntlSlot(key))
}

/// The locale, which may be an expression: a tag is something a program reads
/// out of a request header. Everything else has to be written at the call.
fn locale_operand<'a>(
    b: &mut Builder<'a>,
    locales: Option<&'a Argument<'a>>,
) -> R<Operand> {
    match locales.and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr(e)?;
            let (rv, _, _) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
            Ok(b.materialise(rv, Ty::Str, Repr::F64))
        }
        None => Ok(Operand::Const(Const::Undef)),
    }
}

/// An option bag as an ICU skeleton.
///
/// The order of the stems does not matter to ICU, so they go in the order the
/// standard lists the options, which is the order a reader of the source will
/// look for them.
fn number_skeleton<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<String> {
    let mut out: Vec<String> = Vec::new();
    let style = named(b, opts, "style", STYLE, "decimal", span)?;
    match style.as_str() {
        "percent" => {
            // ECMA-402's percent multiplies by a hundred and ICU's does not,
            // which is the one place the two disagree about what a stem means.
            out.push("percent".into());
            out.push("scale/100".into());
        }
        "currency" => out.push(format!("currency/{}", currency_code(b, opts, span)?)),
        "unit" => out.push(format!("unit/{}", unit_name(b, opts, span)?)),
        _ => {}
    }
    if style == "currency" {
        let width = match named(b, opts, "currencyDisplay", CURRENCY_DISPLAY, "symbol", span)?
            .as_str()
        {
            "narrowSymbol" => Some("unit-width-narrow"),
            "code" => Some("unit-width-iso-code"),
            "name" => Some("unit-width-full-name"),
            _ => None,
        };
        if let Some(w) = width {
            out.push(w.into());
        }
    }
    if style == "unit" {
        out.push(
            match named(b, opts, "unitDisplay", UNIT_DISPLAY, "short", span)?.as_str() {
                "narrow" => "unit-width-narrow",
                "long" => "unit-width-full-name",
                _ => "unit-width-short",
            }
            .into(),
        );
    }
    let notation = named(b, opts, "notation", NOTATION, "standard", span)?;
    match notation.as_str() {
        "scientific" => out.push("scientific".into()),
        "engineering" => out.push("engineering".into()),
        "compact" => {
            let display = named(b, opts, "compactDisplay", COMPACT_DISPLAY, "short", span)?;
            out.push(format!("compact-{display}"));
        }
        _ => {}
    }
    if let Some(p) = precision(b, opts, &style, &notation, span)? {
        out.push(p);
    }
    // Always written out, because the two libraries disagree about the
    // default: ICU rounds half to even and ECMA-402 rounds half away from
    // zero, so 1.2345 at three places is 1.234 in one and 1.235 in the other.
    let mode = named(b, opts, "roundingMode", ROUNDING.iter().map(|r| r.0), "halfExpand", span)?;
    let icu = ROUNDING.iter().find(|r| r.0 == mode).map(|r| r.1).unwrap_or("half-up");
    out.push(format!("rounding-mode-{icu}"));
    let written_integers = count(b, opts, "minimumIntegerDigits", span)?;
    bound(b, written_integers, 1, 21, "minimumIntegerDigits", span)?;
    let integers = written_integers.unwrap_or(1);
    if integers != 1 {
        out.push(format!("integer-width/*{}", "0".repeat(integers.max(1) as usize)));
    }
    if let Some(g) = grouping(b, opts, span)? {
        out.push(g.into());
    }
    if let Some(s) = sign(b, opts, span)? {
        out.push(s.into());
    }
    Ok(out.join(" "))
}

/// The precision stem.
///
/// Where the call wrote one it is that one. Where it did not, the two
/// libraries disagree about the default and this is the whole of the
/// disagreement: ICU leaves a plain number unrounded and ECMA-402 stops at
/// three fraction digits, so `1234.5678` is `1,234.5678` in one and
/// `1,234.568` in the other.
///
/// Two defaults are ICU's and are left alone. A compact number is two
/// significant digits under whichever style, and a currency amount in the
/// standard notation is the currency's own count, yen taking none and dinar
/// three. That second one only holds while the notation is standard: node
/// resolves `{ currency: "EUR", notation: "scientific" }` to nought and three
/// rather than to two and two.
fn precision<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    style: &str,
    notation: &str,
    span: Span,
) -> R<Option<String>> {
    let min_fraction = count(b, opts, "minimumFractionDigits", span)?;
    let max_fraction = count(b, opts, "maximumFractionDigits", span)?;
    let min_significant = count(b, opts, "minimumSignificantDigits", span)?;
    let max_significant = count(b, opts, "maximumSignificantDigits", span)?;
    let priority = named(b, opts, "roundingPriority", PRIORITY, "auto", span)?;
    let increment = count(b, opts, "roundingIncrement", span)?;
    let trailing = named(b, opts, "trailingZeroDisplay", TRAILING, "auto", span)?;

    // A bound the call left off is the style's default rather than no bound at
    // all, which is the specification's own four cases: writing only a minimum
    // raises the maximum to meet it, `max(mxfdDefault, mnfd)`, and writing
    // only a maximum lowers the minimum, `min(mnfdDefault, mxfd)`.
    //
    // A currency's default is the currency's own count, which this side cannot
    // know: yen takes none and dinar three, and that table is ICU's. So a
    // currency amount with one bound written and not the other is refused by
    // name rather than guessed at.
    let (low_default, high_default) = match style {
        "percent" => (0, 0),
        // A currency's default is the currency's own count, which yen writes
        // as nought and dinar as three and only ICU knows. Where the call
        // wrote one bound and not the other, the stem is left off here and the
        // runtime completes it: it has the code and it has ICU, and the slot
        // means it happens once for the program rather than once a call.
        "currency" if min_fraction.is_some() != max_fraction.is_some() => {
            return Ok(None);
        }
        "currency" => (0, 3),
        _ => (0, 3),
    };
    // The ranges the standard puts on each, checked here because each was
    // written here: node answers a `RangeError` at construction for every one
    // of these and the values are constants, so the program never has to run
    // to find out.
    bound(b, min_fraction, 0, 100, "minimumFractionDigits", span)?;
    bound(b, max_fraction, 0, 100, "maximumFractionDigits", span)?;
    bound(b, min_significant, 1, 21, "minimumSignificantDigits", span)?;
    bound(b, max_significant, 1, 21, "maximumSignificantDigits", span)?;
    if let (Some(low), Some(high)) = (min_fraction, max_fraction) {
        if low > high {
            return err(
                b.file,
                span,
                format!("`minimumFractionDigits` is {low} and `maximumFractionDigits` is {high}"),
            );
        }
    }
    if let (Some(low), Some(high)) = (min_significant, max_significant) {
        if low > high {
            return err(
                b.file,
                span,
                format!(
                    "`minimumSignificantDigits` is {low} and `maximumSignificantDigits` is {high}"
                ),
            );
        }
    }
    if let Some(step) = increment {
        bound(b, Some(step), 1, 5000, "roundingIncrement", span)?;
        // An increment says where the last digit may land, so it needs a fixed
        // number of them: the standard refuses one against a range, which is
        // what stops `roundingIncrement: 5` meaning two things at two widths.
        if step != 1 && (min_fraction != max_fraction || min_significant.is_some()) {
            return err(
                b.file,
                span,
                "`roundingIncrement` needs `minimumFractionDigits` and \
                 `maximumFractionDigits` written and equal",
            );
        }
    }
    let fraction = digits(min_fraction, max_fraction, low_default, high_default, '.', '0');
    let significant = digits(min_significant, max_significant, 1, 21, ' ', '@');
    let mut stem = match (priority.as_str(), &fraction, &significant) {
        // Both rules run and one result is kept, which is what ICU spells with
        // a fraction stem, a significant one, and `r` for the more precise of
        // the two or `s` for the less.
        ("morePrecision", _, _) => Some(format!(
            "{}/{}r",
            fraction.clone().unwrap_or_else(|| ".".into()),
            significant.clone().unwrap_or_else(|| "@".into())
        )),
        ("lessPrecision", _, _) => Some(format!(
            "{}/{}s",
            fraction.clone().unwrap_or_else(|| ".".into()),
            significant.clone().unwrap_or_else(|| "@".into())
        )),
        // Significant digits win where both are written and nobody said
        // otherwise, which is what `roundingPriority` of `auto` means.
        (_, _, Some(s)) => Some(s.clone()),
        (_, Some(f), _) => Some(f.clone()),
        _ if notation == "compact" => None,
        _ if style == "currency" && notation == "standard" => None,
        _ if style == "percent" => Some(".".into()),
        _ => Some(".###".into()),
    };
    if let Some(step) = increment {
        if step != 1 {
            let places = max_fraction.unwrap_or(0);
            stem = Some(format!("precision-increment/{}", scaled(step, places)));
        }
    }
    if trailing == "stripIfInteger" {
        stem = Some(format!("{}/w", stem.unwrap_or_else(|| "precision-integer".into())));
    }
    Ok(stem)
}

/// A digit range as ICU spells one: the minimum in `0` or `@`, then the extra
/// places the maximum allows in `#`.
fn digits(
    min: Option<i64>,
    max: Option<i64>,
    low_default: i64,
    high_default: i64,
    lead: char,
    unit: char,
) -> Option<String> {
    if min.is_none() && max.is_none() {
        return None;
    }
    let low = match (min, max) {
        (Some(n), _) => n,
        (None, Some(high)) => low_default.min(high),
        (None, None) => low_default,
    }
    .max(0);
    let high = match max {
        Some(n) => n,
        None => high_default.max(low),
    };
    let mut out = String::new();
    if lead != ' ' {
        out.push(lead);
    }
    out.push_str(&unit.to_string().repeat(low as usize));
    if high > low {
        out.push_str(&"#".repeat((high - low) as usize));
    }
    Some(out)
}

/// `roundingIncrement`, which ICU takes as the value rather than as a count:
/// five hundredths is `precision-increment/0.05`.
fn scaled(step: i64, places: i64) -> String {
    if places <= 0 {
        return step.to_string();
    }
    let text = step.to_string();
    let places = places as usize;
    if text.len() > places {
        let cut = text.len() - places;
        format!("{}.{}", &text[..cut], &text[cut..])
    } else {
        format!("0.{}{}", "0".repeat(places - text.len()), text)
    }
}

/// `useGrouping`, which the standard lets a program write five ways and two of
/// them are booleans: `true` is `always` and `false` is `never`.
fn grouping<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<Option<&'static str>> {
    let Some(value) = property(opts, "useGrouping") else { return Ok(None) };
    let text = match value {
        Expression::BooleanLiteral(v) => if v.value { "always" } else { "never" }.to_string(),
        Expression::StringLiteral(s) => s.value.to_string(),
        _ => {
            return err(
                b.file,
                span,
                "`useGrouping` has to be written out at the call, as a string or a boolean",
            );
        }
    };
    Ok(Some(match text.as_str() {
        "always" | "true" => "group-on-aligned",
        "never" | "false" => "group-off",
        "min2" => "group-min2",
        "auto" => "group-auto",
        other => {
            return err(
                b.file,
                span,
                format!(
                    "`{other}` is not a useGrouping this build has; it takes {}",
                    GROUPING.join(", ")
                ),
            );
        }
    }))
}

/// `signDisplay`, which the accounting form of a currency crosses with: the
/// two are one stem in ICU because they are one decision about what wraps a
/// negative.
fn sign<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<Option<&'static str>> {
    let display = named(b, opts, "signDisplay", SIGN, "auto", span)?;
    let accounting =
        named(b, opts, "currencySign", CURRENCY_SIGN, "standard", span)? == "accounting";
    Ok(match (display.as_str(), accounting) {
        ("auto", false) => None,
        ("auto", true) => Some("sign-accounting"),
        // `never` hides the sign whichever pattern would have written it.
        ("never", _) => Some("sign-never"),
        ("always", false) => Some("sign-always"),
        ("always", true) => Some("sign-accounting-always"),
        ("exceptZero", false) => Some("sign-except-zero"),
        ("exceptZero", true) => Some("sign-accounting-except-zero"),
        ("negative", false) => Some("sign-negative"),
        ("negative", true) => Some("sign-accounting-negative"),
        _ => None,
    })
}

/// `new Intl.PluralRules(locales, { type, ...digits })`, as a locale, which of
/// the two rule sets, and the skeleton the digit options make.
pub fn plural_args<'a>(b: &mut Builder<'a>, n: &'a NewExpression<'a>) -> R<Vec<Operand>> {
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let ordinal = named(b, opts, "type", PLURAL_TYPE, "cardinal", n.span)? == "ordinal";
    let skeleton = number_skeleton(b, opts, n.span)?;
    let slot = formatter_slot(b, n.arguments.first(), &format!("plural {ordinal} {skeleton}"));
    let tag = locale_operand(b, n.arguments.first())?;
    let at = b.intern(&skeleton);
    Ok(vec![
        slot,
        tag,
        Operand::Const(Const::F64(f64::from(u8::from(ordinal)).to_bits())),
        Operand::Const(Const::Str(at)),
    ])
}

/// `new Intl.ListFormat(locales, { type, style })`, as the three the runtime
/// takes.
pub fn list_format_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    let tag = locale_operand(b, n.arguments.first())?;
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let type_at = index(b, opts, "type", LIST_TYPE, 0, n.span)?;
    let style_at = index(b, opts, "style", LIST_STYLE, 0, n.span)?;
    Ok(vec![tag, folded(type_at), folded(style_at)])
}

fn folded(v: usize) -> Operand {
    Operand::Const(Const::F64((v as f64).to_bits()))
}

/// An option written as `true` or `false` at the call.
///
/// Its own reader rather than `index` over the two words, because a program
/// writes the boolean and not the string: `{ numeric: true }` is what the
/// standard's examples say and `{ numeric: "true" }` is the locale keyword's
/// spelling, which is a different option in a different place.
fn flag<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    span: Span,
) -> R<usize> {
    match property(opts, key) {
        None => Ok(0),
        Some(Expression::BooleanLiteral(v)) => Ok(usize::from(v.value)),
        Some(_) => err(
            b.file,
            span,
            format!("`{key}` has to be written out as `true` or `false` at the call here"),
        ),
    }
}

/// `new Intl.Collator(locales, options)`, as the seven the runtime takes.
///
/// `collation` is the one that is not folded to a number: it names one of
/// ICU's collation types and travels as the text, because the set is the
/// locale's rather than the standard's and a program may write one this
/// compiler has never heard of.
pub fn collator_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    let tag = locale_operand(b, n.arguments.first())?;
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let usage = index(b, opts, "usage", COLLATOR_USAGE, 0, n.span)?;
    // The standard's default is `"variant"` for sorting and the locale's own
    // for searching, and ICU's is `variant` either way, so writing it out is
    // what makes the two agree.
    let sensitivity = index(b, opts, "sensitivity", SENSITIVITY, 3, n.span)?;
    let ignore = flag(b, opts, "ignorePunctuation", n.span)?;
    let numeric = flag(b, opts, "numeric", n.span)?;
    let case_first = index(b, opts, "caseFirst", CASE_FIRST, 0, n.span)?;
    let collation = match written(b, opts, "collation", n.span)? {
        Some(name) => Operand::Const(Const::Str(b.intern(&name))),
        None => Operand::Const(Const::Undef),
    };
    Ok(vec![
        tag,
        folded(usage),
        folded(sensitivity),
        folded(ignore),
        folded(numeric),
        folded(case_first),
        collation,
    ])
}

/// `new Intl.RelativeTimeFormat(locales, { numeric, style })`.
pub fn relative_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    let tag = locale_operand(b, n.arguments.first())?;
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let numeric = index(b, opts, "numeric", RELATIVE_NUMERIC, 1, n.span)?;
    let style = index(b, opts, "style", RELATIVE_STYLE, 0, n.span)?;
    Ok(vec![tag, folded(numeric), folded(style)])
}

/// `new Intl.DisplayNames(locales, { type, style, fallback, languageDisplay })`.
///
/// `type` is the one option the standard makes required, and a missing one is
/// a `TypeError` at construction in node. It is written at the call here, so
/// it is a compile error naming it instead.
pub fn display_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    let tag = locale_operand(b, n.arguments.first())?;
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    if written(b, opts, "type", n.span)?.is_none() {
        return err(
            b.file,
            n.span,
            "`new Intl.DisplayNames` needs a `type` written beside it, one of              language, region, script, currency, calendar or dateTimeField",
        );
    }
    let kind = index(b, opts, "type", DISPLAY_TYPE, 0, n.span)?;
    let style = index(b, opts, "style", DISPLAY_STYLE, 0, n.span)?;
    let fallback = index(b, opts, "fallback", DISPLAY_FALLBACK, 1, n.span)?;
    let language = index(b, opts, "languageDisplay", LANGUAGE_DISPLAY, 0, n.span)?;
    Ok(vec![tag, folded(kind), folded(style), folded(fallback), folded(language)])
}

/// `of(code)`, whose answer is `string | undefined`.
///
/// The runtime hands back the empty string for the absent one, which is what
/// `fallback: "none"` asks for and is a case no locale's real answer collides
/// with: a display name is never empty. So the boundary stays one pointer and
/// this is where the two spellings meet.
pub fn display_of<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.recv.expect("a receiver, the member being on the prototype");
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.call.span, "`of` takes the code to name");
    };
    let (rv, ty, repr) = b.expr(arg)?;
    let code = b.materialise(rv, ty, repr);
    let out = Ty::Str.opt();
    let rv = b.rt_call("ts_intl_display_of", vec![recv, code], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// The currency an amount is in, which `style: "currency"` requires and
/// nothing else takes.
///
/// Three ASCII letters, checked here because it is written here: node answers
/// a `RangeError` at construction for anything else and a `TypeError` for a
/// currency style with no code beside it, and both are known before the
/// program runs.
fn currency_code<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<String> {
    let Some(code) = written(b, opts, "currency", span)? else {
        return err(b.file, span, "`style: \"currency\"` needs a `currency` written beside it");
    };
    if code.len() != 3 || !code.bytes().all(|c| c.is_ascii_alphabetic()) {
        return err(b.file, span, format!("`{code}` is not a currency code; a code is three letters"));
    }
    Ok(code.to_ascii_uppercase())
}

/// The unit an amount is in, which is one of ECMA-402's sanctioned list or two
/// of them joined by `-per-`.
fn unit_name<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<String> {
    let Some(unit) = written(b, opts, "unit", span)? else {
        return err(b.file, span, "`style: \"unit\"` needs a `unit` written beside it");
    };
    let parts: Vec<&str> = unit.split("-per-").collect();
    let ok = parts.len() <= 2 && parts.iter().all(|p| UNITS.contains(p));
    if !ok {
        return err(
            b.file,
            span,
            format!(
                "`{unit}` is not a unit ECMA-402 sanctions; it takes one of {} or two \
                 of them joined by `-per-`",
                UNITS.len()
            ),
        );
    }
    Ok(unit)
}

/// A written option, as the name it took, defaulting where it was left off.
fn named<'a, I>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    names: I,
    default: &str,
    span: Span,
) -> R<String>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let Some(text) = written(b, opts, key, span)? else {
        return Ok(default.to_string());
    };
    let mut known = Vec::new();
    for n in names {
        known.push(n.as_ref().to_string());
    }
    if known.contains(&text) {
        return Ok(text);
    }
    err(
        b.file,
        span,
        format!("`{text}` is not a {key} this build has; it takes {}", known.join(", ")),
    )
}

/// The same, as the index the runtime numbers it by.
fn index<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    names: &[&str],
    default: usize,
    span: Span,
) -> R<usize> {
    let Some(text) = written(b, opts, key, span)? else { return Ok(default) };
    match names.iter().position(|n| *n == text) {
        Some(at) => Ok(at),
        None => err(
            b.file,
            span,
            format!("`{text}` is not a {key} this build has; it takes {}", names.join(", ")),
        ),
    }
}

/// The value written for an option, where the bag is at the call site.
fn property<'a>(
    opts: Option<&'a Expression<'a>>,
    key: &str,
) -> Option<&'a Expression<'a>> {
    let Some(Expression::ObjectExpression(o)) = opts.map(|e| e.without_parentheses()) else {
        return None;
    };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
        if p.key.static_name().is_some_and(|n| n == key) {
            return Some(&p.value);
        }
    }
    None
}

fn written<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    span: Span,
) -> R<Option<String>> {
    match property(opts, key) {
        None => Ok(None),
        Some(Expression::StringLiteral(s)) => Ok(Some(s.value.to_string())),
        Some(_) => err(
            b.file,
            span,
            format!("`{key}` has to be written out as a string at the call here"),
        ),
    }
}

/// A count the standard puts a range on, refused by name where it is outside
/// one.
fn bound<'a>(
    b: &mut Builder<'a>,
    value: Option<i64>,
    low: i64,
    high: i64,
    key: &str,
    span: Span,
) -> R<()> {
    match value {
        Some(n) if n < low || n > high => err(
            b.file,
            span,
            format!("`{key}` is {n}, and the standard takes {low} to {high}"),
        ),
        _ => Ok(()),
    }
}

/// A digit count written at the call, folded to its value.
fn count<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    span: Span,
) -> R<Option<i64>> {
    match property(opts, key) {
        None => Ok(None),
        Some(Expression::NumericLiteral(v)) => Ok(Some(v.value as i64)),
        Some(_) => err(
            b.file,
            span,
            format!("`{key}` has to be written out as a number at the call here"),
        ),
    }
}
