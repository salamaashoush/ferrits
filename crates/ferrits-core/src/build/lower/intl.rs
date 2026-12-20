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

use std::sync::Arc;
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
const GROUPING: &[&str] = &["auto", "always", "min2"];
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
const GRANULARITY: &[&str] = &["grapheme", "word", "sentence"];
/// ECMA-402's four lengths under `UDateFormatStyle`'s numbers for them, which
/// run the other way: `full` is 0 and `short` is 3, and `UDAT_NONE` is -1 and
/// is what a style the call left out becomes.
const DATE_STYLE: &[&str] = &["full", "long", "medium", "short"];
/// Each field option and what it becomes in a date-time skeleton, which is
/// CLDR's own spelling and is what `udatpg_getBestPattern` reads. The order
/// they are written in does not matter to the generator, so they go in the
/// order the standard lists them, which is the order a reader will look.
const DATE_FIELDS: &[(&str, &[(&str, &str)])] = &[
    ("weekday", &[("narrow", "EEEEE"), ("short", "EEE"), ("long", "EEEE")]),
    ("era", &[("narrow", "GGGGG"), ("short", "GGG"), ("long", "GGGG")]),
    ("year", &[("2-digit", "yy"), ("numeric", "y")]),
    (
        "month",
        &[
            ("2-digit", "MM"),
            ("numeric", "M"),
            ("narrow", "MMMMM"),
            ("short", "MMM"),
            ("long", "MMMM"),
        ],
    ),
    ("day", &[("2-digit", "dd"), ("numeric", "d")]),
    // The hour is emitted between these two by `datetime_skeleton`, and the
    // order is load-bearing: `jBBBB` is the locale's own hour beside a
    // flexible day period, and `BBBBj` is an hour with `a` after it and the
    // day period thrown away. `{ dayPeriod: "long", hour: "numeric" }` in
    // `en-US` is `12 in the morning` under the first and `12 AM` under the
    // second, and node writes the first.
    ("dayPeriod", &[("narrow", "BBBBB"), ("short", "B"), ("long", "BBBB")]),
    ("minute", &[("2-digit", "mm"), ("numeric", "m")]),
    ("second", &[("2-digit", "ss"), ("numeric", "s")]),
    (
        "timeZoneName",
        &[
            ("short", "z"),
            ("long", "zzzz"),
            ("shortOffset", "O"),
            ("longOffset", "OOOO"),
            ("shortGeneric", "v"),
            ("longGeneric", "vvvv"),
        ],
    ),
];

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
/// different places.
///
/// Collation is a package of its own, the relative units are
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

pub fn datetime_supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_datetime_supported_one", "ts_intl_datetime_supported_many")
}

pub fn segmenter_supported_locales<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    locale_list(b, cx, "ts_intl_segmenter_supported_one", "ts_intl_segmenter_supported_many")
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
    let out = Ty::Array(Arc::new(Ty::Str));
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

/// `(1234567n).toLocaleString(locales, options)`, using ICU's arbitrary-precision
/// decimal formatter (`unumf_formatDecimal`) over the base-10 string of the BigInt.
pub fn bigint_to_locale<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let dec_rv = b.rt_call(
        "ts_bigint_to_radix",
        vec![recv, Operand::Const(Const::F64(10.0f64.to_bits()))],
        Ty::Str,
        Repr::F64,
    );
    let dec = b.materialise(dec_rv, Ty::Str, Repr::F64);
    let rest = number_args(b, cx.call.arguments.first(), cx.call.arguments.get(1), cx.span)?;
    let mut args = vec![rest[0].clone(), dec];
    args.extend(rest[1..].iter().cloned());
    let rv = b.rt_call("ts_intl_decimal_once", args, Ty::Str, Repr::F64);
    Ok((rv, Ty::Str, Repr::F64))
}

/// `new Intl.NumberFormat(locales, options)`, as a locale and a skeleton.
pub fn number_format_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    number_args(b, n.arguments.first(), n.arguments.get(1), n.span)
}

pub(crate) fn number_args<'a>(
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
    let keywords = match unicode_type(b, opts, "numberingSystem", span)? {
        Some(nu) => format!("numbers={nu}"),
        None => String::new(),
    };
    let slot = formatter_slot(b, locales, &format!("{skeleton} {keywords} {low} {high}"));
    let tag = locale_operand(b, locales)?;
    let at = b.intern(&skeleton);
    let keys = b.intern(&keywords);
    Ok(vec![
        slot,
        tag,
        Operand::Const(Const::Str(at)),
        Operand::Const(Const::Str(keys)),
        Operand::Const(Const::F64((low as f64).to_bits())),
        Operand::Const(Const::F64((high as f64).to_bits())),
    ])
}

/// The one calendar this compiler declines, and why.
///
/// CLDR gives the ISO 8601 calendar its own patterns and almost no symbols of
/// its own, and node fills the gaps itself rather than through ICU: measured
/// against `en-US`, its wide month names are the Gregorian ones where ICU has
/// none, its day of the month for a date before the era is the Gregorian one
/// where ICU's differs, and its narrow era is `B` where its long and short
/// eras are empty. bun formats it as ICU does, which is what this would.
/// Reproducing that is reproducing a patch rather than a library, so the
/// answer is to stop and say so.
fn no_iso8601<'a>(b: &mut Builder<'a>, calendar: &str, span: Span) -> R<()> {
    if calendar != "iso8601" {
        return Ok(());
    }
    err(
        b.file,
        span,
        "`iso8601` is a calendar this build declines: CLDR gives it patterns and \
         almost none of the names they ask for, and node fills those in itself \
         rather than through ICU, so a format here would differ from node's in \
         the month names, in the day of a date before the era and in the narrow \
         era. Every other calendar is ICU's and is node's",
    )
}

/// An option whose value is a Unicode extension type: `numberingSystem` and
/// `calendar`, which are the two the standard lets a call write beside the
/// locale keyword that says the same thing.
///
/// The grammar is checked here because it is written here: node answers a
/// `RangeError` at construction for anything that is not one or more segments
/// of three to eight alphanumerics. A well-formed value the data does not have
/// is not an error in either engine, and `tsi_apply_keywords` drops it.
fn unicode_type<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    span: Span,
) -> R<Option<String>> {
    let Some(text) = written(b, opts, key, span)? else { return Ok(None) };
    let ok = !text.is_empty()
        && text.split('-').all(|p| (3..=8).contains(&p.len())
            && p.bytes().all(|c| c.is_ascii_alphanumeric()));
    if !ok {
        return err(
            b.file,
            span,
            format!(
                "`{text}` is not a `{key}`; it is one or more parts of three to eight \
                 letters or digits, joined by `-`"
            ),
        );
    }
    Ok(Some(text))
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
        Some(e) if matches!(b.node_ty_opt(e.node_id()), Some(Ty::Undef | Ty::Void)) => String::new(),
        Some(_) => return Operand::Const(Const::Undef),
    };
    let key = b.intern(&format!("\u{1}intl\u{1}{tag}\u{1}{skeleton}"));
    Operand::Const(Const::IntlSlot(key))
}

/// Unpack an `Intl.LocalesArgument | undefined` value (`string`, `Intl.Locale`,
/// `undefined`, arrays/tuples thereof, or `Opt`/`Sum` combinations) into an
/// optional BCP 47 tag string (`TsString *` or `NULL` for the host default).
fn locale_value_to_opt_str<'a>(
    b: &mut Builder<'a>,
    val: Operand,
    ty: Ty,
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let out_ty = Ty::Str.opt();
    if matches!(ty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
        return Ok((RValue::Use(Operand::Const(Const::Undef)), out_ty, Repr::F64));
    }
    if ty.is_opt() {
        let out = b.temp(out_ty.clone(), Repr::F64);
        let absent = b.is_nullish(val.clone(), &ty);
        let (none_bb, some_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: absent, then: none_bb, else_: some_bb });
        b.start(none_bb);
        b.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        b.terminate(Term::Goto(join_bb));
        b.start(some_bb);
        let inner = ty.inner().clone();
        let (urv, ut, ur) = b.convert(RValue::Use(val), ty, Repr::F64, &inner, Repr::F64);
        let u = b.materialise(urv, ut.clone(), ur);
        let (rv, _, _) = locale_value_to_opt_str(b, u, ut, span)?;
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join_bb));
        b.start(join_bb);
        return Ok((RValue::Use(Operand::Copy(Place::Local(out))), out_ty, Repr::F64));
    }
    match ty.inner().clone() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            Ok(b.convert(RValue::Use(val), ty, Repr::F64, &out_ty, Repr::F64))
        }
        Ty::Locale => {
            let rv = b.rt_call("ts_intl_locale_string", vec![val], Ty::Str, Repr::F64);
            Ok(b.convert(rv, Ty::Str, Repr::F64, &out_ty, Repr::F64))
        }
        Ty::ArrayMin(arr, _) => locale_value_to_opt_str(b, val, (*arr).clone(), span),
        Ty::Array(elem) => {
            let Some(base) = val.local() else {
                return err(b.file, span, "locale list must be in a local");
            };
            let out = b.temp(out_ty.clone(), Repr::F64);
            let len = b.into_temp(RValue::Len(val), Ty::Num, Repr::Int);
            let has = b.into_temp(
                RValue::Binary(BinOp::Gt, len, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let (some_bb, empty_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: has, then: some_bb, else_: empty_bb });
            b.start(some_bb);
            let elem_ty = (*elem).clone();
            let elem_repr = b.elem_r(&elem_ty);
            let first = b.into_temp(
                RValue::Load(Place::Index {
                    base,
                    index: Box::new(Operand::Const(Const::Int(0))),
                }),
                elem_ty.clone(),
                elem_repr,
            );
            let (rv, _, _) = locale_value_to_opt_str(b, first, elem_ty, span)?;
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            b.terminate(Term::Goto(join_bb));
            b.start(empty_bb);
            b.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Undef)),
            ));
            b.terminate(Term::Goto(join_bb));
            b.start(join_bb);
            Ok((RValue::Use(Operand::Copy(Place::Local(out))), out_ty, Repr::F64))
        }
        Ty::Tuple(items) => {
            if items.is_empty() {
                return Ok((RValue::Use(Operand::Const(Const::Undef)), out_ty, Repr::F64));
            }
            let (rv, et, er) = b.element_of(val, &ty, 0, span)?;
            let first = b.materialise(rv, et.clone(), er);
            locale_value_to_opt_str(b, first, et, span)
        }
        Ty::Sum(_) => b.dispatch_members(val, &ty, out_ty, Repr::F64, span, |b, member_val, member_ty| {
            locale_value_to_opt_str(b, member_val, member_ty, span)
        }),
        _ => Ok(b.convert(RValue::Use(val), ty, Repr::F64, &out_ty, Repr::F64)),
    }
}

/// The locale, which may be an expression: a tag is something a program reads
/// out of a request header. Everything else has to be written at the call.
fn locale_operand<'a>(
    b: &mut Builder<'a>,
    locales: Option<&'a Argument<'a>>,
) -> R<Operand> {
    // Which tags this program can reach, recorded on the way past. It is what
    // the data is sliced to, so a tag it cannot read has to widen the slice to
    // everything rather than be left out: `--icu` is how a program that builds
    // its tag says which locales it means.
    match locales.and_then(|a| a.as_expression()) {
        Some(Expression::StringLiteral(s)) => b.icu.saw(&s.value),
        Some(e) if matches!(b.node_ty_opt(e.node_id()), Some(Ty::Undef | Ty::Void)) => {
            b.icu.saw(&crate::icu::host_locale());
        }
        Some(_) => b.icu.dynamic = true,
        None => b.icu.saw(&crate::icu::host_locale()),
    }
    match locales.and_then(|a| a.as_expression()) {
        Some(e) => {
            let span = e.span();
            let (rv, ty, repr) = b.expr(e)?;
            let val = b.materialise(rv, ty.clone(), repr);
            let (rv, out_ty, out_repr) = locale_value_to_opt_str(b, val, ty, span)?;
            Ok(b.materialise(rv, out_ty, out_repr))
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
    if let (Some(low), Some(high)) = (min_fraction, max_fraction)
        && low > high
    {
        return err(
            b.file,
            span,
            format!("`minimumFractionDigits` is {low} and `maximumFractionDigits` is {high}"),
        );
    }
    if let (Some(low), Some(high)) = (min_significant, max_significant)
        && low > high
    {
        return err(
            b.file,
            span,
            format!(
                "`minimumSignificantDigits` is {low} and `maximumSignificantDigits` is {high}"
            ),
        );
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
    if let Some(step) = increment
        && step != 1
    {
        let places = max_fraction.unwrap_or(0);
        stem = Some(format!("precision-increment/{}", scaled(step, places)));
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
        Expression::BooleanLiteral(v) => {
            if v.value { "always" } else { "never-boolean" }.to_string()
        }
        Expression::StringLiteral(s) => s.value.to_string(),
        _ => {
            return err(
                b.file,
                span,
                "`useGrouping` has to be written out at the call, as a string or a boolean",
            );
        }
    };
    // `"true"` and `"false"` written as *strings* are neither of the booleans:
    // the standard keeps them for the web and resolves both to `auto`, so
    // `{ useGrouping: "false" }` groups and `{ useGrouping: false }` does not.
    // `"never"` is a `RangeError` in node and is a compile error here, the
    // value having been written at the call.
    Ok(Some(match text.as_str() {
        "always" => "group-on-aligned",
        "never-boolean" => "group-off",
        "min2" => "group-min2",
        "auto" | "true" | "false" => "group-auto",
        other => {
            return err(
                b.file,
                span,
                format!(
                    "`{other}` is not a useGrouping this build has; it takes {}, or \
                     `true` and `false` written as booleans",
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
/// A boolean option whose written `false` is not the same as nothing written.
///
/// A collator's attributes are the locale's until something says otherwise:
/// `th` ignores punctuation unasked, `da` puts uppercase first, and a `kn` or
/// `kf` keyword on the tag sets one too. So the three states travel as -1, 0
/// and 1, and the runtime turns the attribute *off* for a written `false`
/// rather than leaving it where ICU had it. Folding the absence into `false`
/// made `{ numeric: false }` on `de-u-kn-true` sort `a10` before `a9`.
fn tristate<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    span: Span,
) -> R<f64> {
    match property(opts, key) {
        None => Ok(-1.0),
        Some(Expression::BooleanLiteral(v)) => Ok(f64::from(u8::from(v.value))),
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
    Ok(collator_parts(b, n.arguments.first(), n.arguments.get(1), n.span)?.0)
}

/// `a.localeCompare(b, locales, options)`, a collator made from the two.
///
/// The standard defines it as one built and asked once. The collator lives in
/// the call site's slot where the locale is written, and the thread keeps its
/// last one where it is not, so a sort comparing through it opens ICU once
/// either way.
pub fn locale_compare<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(that) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`localeCompare` needs the string to compare with");
    };
    let (rv, t, r) = b.expr_as(that, &Ty::Str, Repr::F64)?;
    let that = b.materialise(rv, t, r);
    let locales = cx.call.arguments.get(1);
    let (rest, key) = collator_parts(b, locales, cx.call.arguments.get(2), cx.span)?;
    let mut args = vec![formatter_slot(b, locales, &format!("collator {key}")), recv, that];
    args.extend(rest);
    let rv = b.rt_call("ts_intl_collator_once", args, Ty::Num, Repr::F64);
    Ok((rv, Ty::Num, Repr::F64))
}

/// The seven operands and the text that tells two collators apart, which is
/// every option since each is written at the call.
fn collator_parts<'a>(
    b: &mut Builder<'a>,
    locales: Option<&'a Argument<'a>>,
    options: Option<&'a Argument<'a>>,
    span: Span,
) -> R<(Vec<Operand>, String)> {
    let tag = locale_operand(b, locales)?;
    let opts = options.and_then(|a| a.as_expression());
    let usage = index(b, opts, "usage", COLLATOR_USAGE, 0, span)?;
    // The standard's default is `"variant"` for sorting and the locale's own
    // for searching, and ICU's is `variant` either way, so writing it out is
    // what makes the two agree.
    let sensitivity = index(b, opts, "sensitivity", SENSITIVITY, 3, span)?;
    // All three of these are the locale's own where the call wrote nothing, so
    // the absence travels beside the values rather than folded into one of
    // them.
    let ignore = tristate(b, opts, "ignorePunctuation", span)?;
    let numeric = tristate(b, opts, "numeric", span)?;
    let case_first = match index_written(b, opts, "caseFirst", CASE_FIRST, span)? {
        Some(at) => at as f64,
        None => -1.0,
    };
    let written_collation = written(b, opts, "collation", span)?;
    let key = format!(
        "{usage} {sensitivity} {ignore} {numeric} {case_first} {}",
        written_collation.as_deref().unwrap_or("")
    );
    let collation = match written_collation {
        Some(name) => Operand::Const(Const::Str(b.intern(&name))),
        None => Operand::Const(Const::Undef),
    };
    let operands = vec![
        tag,
        folded(usage),
        folded(sensitivity),
        Operand::Const(Const::F64(ignore.to_bits())),
        Operand::Const(Const::F64(numeric.to_bits())),
        Operand::Const(Const::F64(case_first.to_bits())),
        collation,
    ];
    Ok((operands, key))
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
            "`new Intl.DisplayNames` needs a `type` written beside it, one of language, region, script, currency, calendar or dateTimeField",
        );
    }
    let kind = index(b, opts, "type", DISPLAY_TYPE, 0, n.span)?;
    let style = index(b, opts, "style", DISPLAY_STYLE, 0, n.span)?;
    let fallback = index(b, opts, "fallback", DISPLAY_FALLBACK, 1, n.span)?;
    let language = index(b, opts, "languageDisplay", LANGUAGE_DISPLAY, 0, n.span)?;
    Ok(vec![tag, folded(kind), folded(style), folded(fallback), folded(language)])
}

/// What `ToDateTimeOptions` is asked, which is the whole of the difference
/// between the four ways into `Intl.DateTimeFormat`.
///
/// The standard's own two parameters. *Required* is which fields, if the call
/// wrote one of them, mean the call has already said what it wants; *defaults*
/// is which fields are added when it has not. `new Intl.DateTimeFormat` asks
/// `("any", "date")`, so `{ hour: "numeric" }` is an hour and nothing else and
/// an empty bag is a date. `toLocaleDateString` asks `("date", "date")`, which
/// is why `{ hour: "numeric" }` there is a *date and* an hour: an hour is not
/// one of the fields it counts as having been asked.
#[derive(Clone, Copy, PartialEq)]
pub enum DateNeeds {
    /// `new Intl.DateTimeFormat`: required any, defaults date.
    Format,
    /// `toLocaleString`: required any, defaults all.
    All,
    /// `toLocaleDateString`: required date, defaults date.
    Date,
    /// `toLocaleTimeString`: required time, defaults time.
    Time,
}

/// The fields that count as the call having said what it wants.
const DATE_PARTS: &[&str] = &["weekday", "year", "month", "day"];
const TIME_PARTS: &[&str] =
    &["dayPeriod", "hour", "minute", "second", "fractionalSecondDigits"];

/// The fields added where it has not, as the values the standard gives them.
const DATE_DEFAULTS: &[(&str, &str)] =
    &[("year", "numeric"), ("month", "numeric"), ("day", "numeric")];
const TIME_DEFAULTS: &[(&str, &str)] =
    &[("hour", "numeric"), ("minute", "numeric"), ("second", "numeric")];
const ALL_DEFAULTS: &[(&str, &str)] = &[
    ("year", "numeric"),
    ("month", "numeric"),
    ("day", "numeric"),
    ("hour", "numeric"),
    ("minute", "numeric"),
    ("second", "numeric"),
];

impl DateNeeds {
    fn required(self) -> &'static [&'static [&'static str]] {
        match self {
            DateNeeds::Format | DateNeeds::All => &[DATE_PARTS, TIME_PARTS],
            DateNeeds::Date => &[DATE_PARTS],
            DateNeeds::Time => &[TIME_PARTS],
        }
    }

    fn defaults(self) -> &'static [(&'static str, &'static str)] {
        match self {
            DateNeeds::Format | DateNeeds::Date => DATE_DEFAULTS,
            DateNeeds::All => ALL_DEFAULTS,
            DateNeeds::Time => TIME_DEFAULTS,
        }
    }

    /// The style this way in may not be written beside, which is a `TypeError`
    /// at construction in node and a compile error here.
    fn forbidden_style(self) -> Option<&'static str> {
        match self {
            DateNeeds::Date => Some("timeStyle"),
            DateNeeds::Time => Some("dateStyle"),
            _ => None,
        }
    }

    fn what(self) -> &'static str {
        match self {
            DateNeeds::Format => "new Intl.DateTimeFormat",
            DateNeeds::All => "toLocaleString",
            DateNeeds::Date => "toLocaleDateString",
            DateNeeds::Time => "toLocaleTimeString",
        }
    }
}

/// `new Intl.DateTimeFormat(locales, options)`, as the eight the runtime takes.
///
/// The two ways in are exclusive and the standard says so: a `dateStyle` or a
/// `timeStyle` is CLDR's length pattern read whole, and the field options are
/// a skeleton. Writing both is a `TypeError` in node at construction and is a
/// compile error naming it here.
pub fn datetime_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    datetime_operands(
        b,
        n.arguments.first(),
        n.arguments.get(1),
        n.span,
        DateNeeds::Format,
    )
}

/// The slot, the locale, the skeleton, the zone, the cycle and the two
/// lengths, which is what both ways in take: `new Intl.DateTimeFormat` and the
/// three `toLocale*` members that build no object at all.
pub(crate) fn datetime_operands<'a>(
    b: &mut Builder<'a>,
    locales: Option<&'a Argument<'a>>,
    options: Option<&'a Argument<'a>>,
    span: Span,
    needs: DateNeeds,
) -> R<Vec<Operand>> {
    let opts = options.and_then(|a| a.as_expression());
    // The same calendar written as a locale keyword rather than an option,
    // which is the other way a program reaches it.
    if let Some(Expression::StringLiteral(tag)) = locales.and_then(|a| a.as_expression()) {
        let text = tag.value.to_ascii_lowercase();
        if let Some(rest) = text.split("-u-").nth(1) {
            let mut parts = rest.split('-');
            while let Some(key) = parts.next() {
                if key == "ca" {
                    if let Some(value) = parts.next() {
                        no_iso8601(b, value, span)?;
                    }
                    break;
                }
            }
        }
    }
    if let Some(key) = needs.forbidden_style()
        && written(b, opts, key, span)?.is_some()
    {
        return err(
            b.file,
            span,
            format!("`{}` cannot be given a `{key}`", needs.what()),
        );
    }
    let styled = written(b, opts, "dateStyle", span)?.is_some()
        || written(b, opts, "timeStyle", span)?.is_some();
    // `hour12` and `hourCycle` are not field options: they say how an hour is
    // written rather than that there is one, so they travel beside both ways
    // in and neither of them makes this the skeleton path.
    let implied = date_defaults(b, opts, span, needs)?;
    let skeleton = datetime_skeleton(b, opts, span, implied)?;
    if styled && !skeleton.is_empty() {
        return err(
            b.file,
            span,
            "`dateStyle` and `timeStyle` cannot be written beside the field options; they are the locale's own pattern and the fields are a skeleton",
        );
    }
    // -1 is `UDAT_NONE`, so a style the call did not write leaves that half of
    // the format out. Both absent is the skeleton path, which the runtime
    // takes when neither is a style.
    let date_style = match written(b, opts, "dateStyle", span)? {
        Some(_) => index(b, opts, "dateStyle", DATE_STYLE, 0, span)? as f64,
        None => -1.0,
    };
    let time_style = match written(b, opts, "timeStyle", span)? {
        Some(_) => index(b, opts, "timeStyle", DATE_STYLE, 0, span)? as f64,
        None => -1.0,
    };
    let text = if styled { String::new() } else { skeleton };
    // The zone may be an expression, which is the one option here that may:
    // a program reads it out of a profile or a request the way it reads a
    // locale, and the runtime takes it as a string either way. What it costs
    // is the slot, a formatter carrying the zone it was opened with.
    let zone = match property(opts, "timeZone") {
        None => Operand::Const(Const::Undef),
        Some(Expression::StringLiteral(z)) => {
            Operand::Const(Const::Str(b.intern(z.value.as_str())))
        }
        Some(e) => {
            let (rv, ty, repr) = b.expr(e)?;
            let (rv, _, _) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
            b.materialise(rv, Ty::Str, Repr::F64)
        }
    };
    // The hour cycle as a keyword on the locale, which is where ICU takes it
    // and is the only place it reaches both ways in: a `dateStyle` has no
    // skeleton for a letter to sit in, and `hour12` applies to one all the
    // same.
    let (cycle, hour12) = hour_rules(b, opts, span, implied)?;
    // The three keywords a date-time format may carry on its identifier, which
    // is where ICU takes all of them: two are options as well as locale
    // keywords, and the hour cycle is only ever an option here.
    let mut keys: Vec<String> = Vec::new();
    if let Some(c) = unicode_type(b, opts, "calendar", span)? {
        no_iso8601(b, &c, span)?;
        keys.push(format!("calendar={c}"));
    }
    if let Some(nu) = unicode_type(b, opts, "numberingSystem", span)? {
        keys.push(format!("numbers={nu}"));
    }
    if let Some(c) = &cycle {
        keys.push(format!("hours={c}"));
    }
    let keywords = keys.join(";");
    // The zone goes in the key: two call sites written the same way share one
    // formatter, and a `UDateFormat` carries the zone it was opened with.
    let zone_key = match property(opts, "timeZone") {
        None => String::new(),
        Some(Expression::StringLiteral(z)) => z.value.to_string(),
        // Nothing the compiler can key a slot on, so there is no slot: the
        // marker is a character no zone name carries.
        Some(_) => "\u{1}".to_string(),
    };
    let slot = if zone_key == "\u{1}" {
        Operand::Const(Const::Undef)
    } else {
        formatter_slot(
            b,
            locales,
            &format!("date {text} {zone_key} {keywords} {hour12} {date_style} {time_style}"),
        )
    };
    let tag = locale_operand(b, locales)?;
    Ok(vec![
        slot,
        tag,
        Operand::Const(Const::Str(b.intern(&text))),
        zone,
        Operand::Const(Const::Str(b.intern(&keywords))),
        Operand::Const(Const::F64(hour12.to_bits())),
        Operand::Const(Const::F64(date_style.to_bits())),
        Operand::Const(Const::F64(time_style.to_bits())),
    ])
}

/// `ToDateTimeOptions`, which decides what a bag that named no field means.
///
/// Nothing where the call already asked for one of the fields this way in
/// counts, or where it wrote a style, which is CLDR's pattern read whole and
/// has no room for a default beside it.
fn date_defaults<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
    needs: DateNeeds,
) -> R<&'static [(&'static str, &'static str)]> {
    if written(b, opts, "dateStyle", span)?.is_some()
        || written(b, opts, "timeStyle", span)?.is_some()
    {
        return Ok(&[]);
    }
    for group in needs.required() {
        for key in *group {
            if property(opts, key).is_some() {
                return Ok(&[]);
            }
        }
    }
    Ok(needs.defaults())
}

/// `date.toLocaleString(locales, options)` and its two siblings, which are one
/// formatter, one format and no object left over.
pub fn date_to_locale<'a>(
    b: &mut Builder<'a>,
    cx: Cx<'a>,
    needs: DateNeeds,
) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let ms = b.rt_call("ts_date_time", vec![recv], Ty::Num, Repr::F64);
    let ms = b.materialise(ms, Ty::Num, Repr::F64);
    let rest = datetime_operands(
        b,
        cx.call.arguments.first(),
        cx.call.arguments.get(1),
        cx.span,
        needs,
    )?;
    // The slot comes first, then the value, then everything the formatter is.
    let mut args = vec![rest[0].clone(), ms];
    args.extend(rest[1..].iter().cloned());
    let rv = b.rt_call("ts_intl_datetime_once", args, Ty::Str, Repr::F64);
    Ok((rv, Ty::Str, Repr::F64))
}

pub fn date_to_locale_string<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    date_to_locale(b, cx, DateNeeds::All)
}

pub fn date_to_locale_date<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    date_to_locale(b, cx, DateNeeds::Date)
}

pub fn date_to_locale_time<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    date_to_locale(b, cx, DateNeeds::Time)
}

/// The field options as a CLDR skeleton, built while compiling.
///
/// The hour is the one that is not a straight lookup. ECMA-402 resolves the
/// cycle from the locale unless the call wrote one, and CLDR spells exactly
/// that `j`: `h` and `H` name a cycle and `j` asks for whichever the locale
/// prefers, which is what makes `{ hour: "numeric" }` twelve-hour in `en` and
/// twenty-four in `de` without this having to carry a table of preferences.
fn datetime_skeleton<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
    implied: &'static [(&'static str, &'static str)],
) -> R<String> {
    let mut out = String::new();
    let hour_at = field(b, opts, "dayPeriod", implied, span)?.is_some();
    for (key, values) in DATE_FIELDS {
        // Before the day period where there is one and before the minute
        // otherwise, which is the same rule: the hour comes first of the two
        // it has to pair with.
        if (*key == "dayPeriod" && hour_at) || (*key == "minute" && !hour_at) {
            out.push_str(&hour_stem(b, opts, implied, span)?);
        }
        let Some(text) = field(b, opts, key, implied, span)? else { continue };
        let Some((_, stem)) = values.iter().find(|(name, _)| *name == text) else {
            return err(
                b.file,
                span,
                format!(
                    "`{text}` is not a value `{key}` takes; it is one of {}",
                    values.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
                ),
            );
        };
        out.push_str(stem);
    }
    // `fractionalSecondDigits` is a count rather than a name: one `S` each.
    if let Some(digits) = count(b, opts, "fractionalSecondDigits", span)? {
        if !(1..=3).contains(&digits) {
            return err(
                b.file,
                span,
                format!("`fractionalSecondDigits` is 1, 2 or 3; this is {digits}"),
            );
        }
        for _ in 0..digits {
            out.push('S');
        }
    }
    Ok(out)
}

/// A field option, as the call wrote it or as `ToDateTimeOptions` supplied it.
fn field<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    implied: &'static [(&'static str, &'static str)],
    span: Span,
) -> R<Option<String>> {
    if let Some(text) = written(b, opts, key, span)? {
        return Ok(Some(text));
    }
    Ok(implied.iter().find(|(k, _)| *k == key).map(|(_, v)| (*v).to_string()))
}

/// The hour, whose stem is the cycle the call asked for or the locale's own.
fn hour_stem<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    implied: &'static [(&'static str, &'static str)],
    span: Span,
) -> R<String> {
    let Some(text) = field(b, opts, "hour", implied, span)? else { return Ok(String::new()) };
    let two = match text.as_str() {
        "2-digit" => true,
        "numeric" => false,
        _ => return err(b.file, span, format!("`{text}` is not a value `hour` takes")),
    };
    // Always the locale's own letter, which is what `j` is. The cycle goes on
    // the locale instead: CLDR has a letter for each of the four, but the
    // pattern generator normalises `K` and `k` to whichever of `h` and `H` the
    // locale prefers, so `hourCycle: "h11"` came back as h12 and midnight read
    // as 12 where node writes 0. It has to be the locale either way, because
    // `hour12` reaches the `dateStyle` path too, where there is no skeleton
    // for a letter to be in.
    Ok(if two { "jj".to_string() } else { "j".to_string() })
}

/// How the hour is written: the cycle as ICU's own keyword, and the flag the
/// runtime resolves against the locale.
///
/// Three rules, and two of them are node's rather than the standard's.
///
/// **`hour12` wins over `hourCycle`.** The standard says so, and node does it:
/// `{ hour12: false, hourCycle: "h12" }` is h23 in every locale swept. The
/// cycle a call wrote beside a flag is dropped rather than applied.
///
/// **A cycle reaches an hour the call wrote and not one `ToDateTimeOptions`
/// supplied.** `toLocaleString(l, { hourCycle: "h11", hour: "numeric" })` is
/// `0 AM` in node and the same call without the `hour` is `12:00:00 AM`, which
/// is h12. So where the hour is one of the defaults this member added, the
/// four cycles collapse to the two halves and the locale picks its own
/// twelve-hour form, which is what `hour12` means. Measured over 30 locales
/// and four cycles, that is 90 of 360 values where node's two ways of asking
/// for the same cycle part company.
fn hour_rules<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
    implied: &'static [(&'static str, &'static str)],
) -> R<(Option<String>, f64)> {
    let flag = hour12_flag(b, opts, span)?;
    let Some(c) = written(b, opts, "hourCycle", span)? else { return Ok((None, flag)) };
    if !matches!(c.as_str(), "h11" | "h12" | "h23" | "h24") {
        return err(b.file, span, format!("`{c}` is not an hour cycle"));
    }
    if flag >= 0.0 {
        return Ok((None, flag));
    }
    if implied.iter().any(|(k, _)| *k == "hour") && written(b, opts, "hour", span)?.is_none() {
        return Ok((None, f64::from(u8::from(c == "h11" || c == "h12"))));
    }
    Ok((Some(c), flag))
}

/// `hour12`, which is not a cycle and cannot be folded into one.
///
/// The standard reads the locale's own default before choosing, so `true` is
/// h11 in `ja-JP` and h12 in `en-US`. The locale may be a request header, so
/// what is folded here is the boolean and the runtime does the rest: -1 is
/// nothing written.
fn hour12_flag<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<f64> {
    match property(opts, "hour12") {
        None => Ok(-1.0),
        Some(Expression::BooleanLiteral(v)) => Ok(if v.value { 1.0 } else { 0.0 }),
        Some(_) => err(
            b.file,
            span,
            "`hour12` has to be written out as `true` or `false` at the call here",
        ),
    }
}

/// `format(date)`, whose argument is a `Date` or the milliseconds one holds.
///
/// node's own signature takes either, and the two are one value here: a `Date`
/// is a pointer to the number, so reading it is the same call `getTime` is and
/// what crosses the boundary is a double whichever was written.
pub fn datetime_format<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (recv, ms) = datetime_receiver(b, &cx)?;
    let rv = b.rt_call("ts_intl_datetime_format", vec![recv, ms], Ty::Str, Repr::F64);
    Ok((rv, Ty::Str, Repr::F64))
}

/// `formatToParts(date)`, whose argument is read exactly as `format`'s is and
/// whose record's counting pair travels beside it.
pub fn datetime_parts<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (recv, ms) = datetime_receiver(b, &cx)?;
    let out = cx.ty.clone();
    // The same pair `Arg::Ops` would have named, which is the record's: this
    // member is `Custom` for its argument's two shapes and not for its result.
    let Ty::Array(part) = out.inner() else {
        return err(b.file, cx.call.span, "`formatToParts` answers a list of parts");
    };
    let ops = Operand::Const(Const::ElemOps((**part).clone()));
    let rv = b.rt_call("ts_intl_datetime_parts", vec![recv, ms, ops], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// `formatRange(a, b)`, whose two arguments are read exactly as `format`'s one
/// is: a `Date` or the milliseconds one holds.
pub fn datetime_range<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.recv.clone().expect("a receiver, the member being on the prototype");
    let from = datetime_value(b, &cx, 0)?;
    let to = datetime_value(b, &cx, 1)?;
    let rv = b.rt_call("ts_intl_datetime_format_range", vec![recv, from, to], Ty::Str, Repr::F64);
    Ok((rv, Ty::Str, Repr::F64))
}

/// The same range in pieces, each carrying which half it came from.
pub fn datetime_range_parts<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.recv.clone().expect("a receiver, the member being on the prototype");
    let from = datetime_value(b, &cx, 0)?;
    let to = datetime_value(b, &cx, 1)?;
    let out = cx.ty.clone();
    let Ty::Array(part) = out.inner() else {
        return err(b.file, cx.call.span, "`formatRangeToParts` answers a list of parts");
    };
    let ops = Operand::Const(Const::ElemOps((**part).clone()));
    let rv =
        b.rt_call("ts_intl_datetime_range_parts", vec![recv, from, to, ops], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// The formatter and the milliseconds, which `format` and `formatToParts` read
/// the same way: node's own signature takes a `Date` or the number one holds,
/// and a `Date` is a pointer to that number, so what crosses the boundary is a
/// double whichever was written.
fn datetime_receiver<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<(Operand, Operand)> {
    let recv = cx.recv.clone().expect("a receiver, the member being on the prototype");
    Ok((recv, datetime_value(b, cx, 0)?))
}

/// One date argument, as the double that crosses the boundary.
fn datetime_value<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Operand> {
    let Some(arg) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.call.span, format!("`{}` takes the date to write", cx.name()));
    };
    let (rv, ty, repr) = b.expr(arg)?;
    let value = b.materialise(rv, ty.clone(), repr);
    if ty.inner() == &Ty::Date {
        let got = b.rt_call("ts_date_time", vec![value], Ty::Num, Repr::F64);
        return Ok(b.materialise(got, Ty::Num, Repr::F64));
    }
    if ty.inner().is_num() {
        return Ok(value);
    }
    err(
        b.file,
        cx.call.span,
        format!(
            "`{}` takes a `Date` or the milliseconds one holds; this is a {}",
            cx.name(),
            b.a.show(&ty)
        ),
    )
}

impl<'a> Builder<'a> {
    /// Which `Intl` construction a call's receiver came from, which is the
    /// same walk the checker made: a `new` expression, or a `const` bound to
    /// one.
    pub(in crate::build) fn intl_of_callee(
        &self,
        callee: &Expression<'a>,
    ) -> Option<u32> {
        let Expression::StaticMemberExpression(m) = callee else { return None };
        if let Some(i) = self.a.intl_at.get(&m.object.node_id()) {
            return Some(*i);
        }
        let Expression::Identifier(id) = m.object.without_parentheses() else { return None };
        self.a.intl_of.get(&self.sym_of_ref(id)?).copied()
    }
}

/// `resolvedOptions()`, which is one object built from what the construction
/// wrote and the handful of things ICU decides.
///
/// The layout is the checker's: it interned one for this construction, and the
/// builder finds it rather than making a second, because a second would have a
/// different id and so be a different type. What is stored into it is a
/// constant per field, except for the locale and the few ICU resolves, which
/// are one helper call each.
pub fn resolved_options<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(at) = b.intl_of_callee(&cx.call.callee) else {
        return err(
            b.file,
            cx.call.span,
            "`resolvedOptions` needs the construction its options were written at",
        );
    };
    let out = cx.ty.clone();
    let Ty::Shape(idx) = out.inner().clone() else {
        return err(b.file, cx.call.span, "`resolvedOptions` answers a layout");
    };
    let Some(shape) = b.a.shapes.get(idx as usize).cloned() else {
        return err(b.file, cx.call.span, "unknown object layout");
    };
    let resolved = b.a.intl_opts[at as usize].clone();
    // The layout is alphabetical and the entries are in node's enumeration
    // order, so each is placed by name rather than by position.
    let mut fields: Vec<Option<Operand>> = vec![None; shape.fields.len()];
    for (name, value) in &resolved.entries {
        let Some(slot) = shape.fields.iter().position(|f| f.name == *name) else {
            return err(b.file, cx.call.span, format!("this layout has no field `{name}`"));
        };
        let repr = shape.fields[slot].repr;
        fields[slot] = Some(match value {
            crate::intl::Value::Str(text) => {
                Operand::Const(Const::Str(b.intern(text)))
            }
            crate::intl::Value::Num(n) => match repr {
                Repr::Int => Operand::Const(Const::Int(*n as i64)),
                _ => Operand::Const(Const::F64(n.to_bits())),
            },
            crate::intl::Value::Bool(v) => Operand::Const(Const::Bool(*v)),
            crate::intl::Value::Live(helper, args, kind) => {
                let mut call = vec![recv.clone()];
                for a in args {
                    call.push(match a {
                        crate::intl::Arg::Str(text) => {
                            Operand::Const(Const::Str(b.intern(text)))
                        }
                        crate::intl::Arg::Num(n) => Operand::Const(Const::F64(n.to_bits())),
                    });
                }
                // A list of strings carries the pair that releases one, which
                // is what every runtime-built array takes.
                if *kind == crate::intl::Kind::StrList {
                    call.push(Operand::Const(Const::ElemOps(Ty::Str)));
                }
                let ty = value.ty();
                let rv = b.rt_call(helper, call, ty.clone(), repr);
                b.materialise(rv, ty, repr)
            }
        });
    }
    let mut items = Vec::new();
    for (i, v) in fields.into_iter().enumerate() {
        items.push(match v {
            Some(o) => o,
            None => crate::build::zero_of(&shape.fields[i].ty, shape.fields[i].repr),
        });
    }
    let present = crate::mir::Presence::all();
    Ok((RValue::Object { shape: idx, fields: items, present, spread: Vec::new(), on_stack: false }, out, Repr::F64))
}

/// `new Intl.Segmenter(locales, { granularity })`.
pub fn segmenter_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    let tag = locale_operand(b, n.arguments.first())?;
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let granularity = index(b, opts, "granularity", GRANULARITY, 0, n.span)?;
    Ok(vec![tag, folded(granularity)])
}

/// Whether a segmenter written here walks words, which decides the record.
pub fn segmenter_words<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<bool> {
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    Ok(index(b, opts, "granularity", GRANULARITY, 0, n.span)? == 1)
}

/// `containing(i)`, whose answer is one segment or nothing.
///
/// The record's counting operations travel as an argument, because which
/// record it is depends on the granularity and a shape's id is interning order
/// rather than anything the runtime can know.
pub fn segments_containing<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.recv.expect("a receiver, the member being on the prototype");
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.call.span, "`containing` takes the index to look up");
    };
    let (rv, ty, repr) = b.expr(arg)?;
    let at = b.materialise(rv, ty, repr);
    let out = cx.ty.clone();
    let rv = b.rt_call("ts_intl_segments_containing", vec![recv, at], out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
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
    b.icu.currency = true;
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
    b.icu.unit = true;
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
    Ok(index_written(b, opts, key, names, span)?.unwrap_or(default))
}

/// The same with the absence kept, for an option whose default is not one of
/// the names: a collator's `caseFirst` is the locale's own until the call
/// writes one, and `"false"` is a value it can write.
fn index_written<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    names: &[&str],
    span: Span,
) -> R<Option<usize>> {
    let Some(text) = written(b, opts, key, span)? else { return Ok(None) };
    match names.iter().position(|n| *n == text) {
        Some(at) => Ok(Some(at)),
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

/// The ten units a duration names, in the order the standard lists them.
const DURATION_UNITS: &[&str] = &[
    "years", "months", "weeks", "days", "hours",
    "minutes", "seconds", "milliseconds", "microseconds", "nanoseconds",
];

/// The widths a unit may be written in. The last two put it in the digital run
/// rather than in the list, which is what `5:06:07` is.
const DURATION_STYLE: &[&str] = &["long", "short", "narrow", "numeric", "2-digit"];
const DURATION_DISPLAY: &[&str] = &["auto", "always"];

/// What each unit is written as where the call said nothing, which is the
/// style's own default: `digital` is the only one that differs, and it differs
/// only in the hours, minutes and seconds.
fn duration_default(style: &str, at: usize) -> (char, char) {
    if style != "digital" {
        let code = match style {
            "long" => 'l',
            "narrow" => 'n',
            _ => 's',
        };
        return (code, 'a');
    }
    match at {
        4 => ('u', 'w'),
        5 | 6 => ('d', 'w'),
        7..=9 => ('u', 'a'),
        _ => ('s', 'a'),
    }
}

/// `new Intl.DurationFormat(locales, options)`, as the two constant strings and
/// the fraction count the runtime takes.
///
/// Twenty options become twenty characters, which is the same trick the number
/// half plays with a skeleton: what the call wrote is one constant before the
/// program runs, so a construction in a loop opens nothing.
pub fn duration_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    let tag = locale_operand(b, n.arguments.first())?;
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let style = named(b, opts, "style", DURATION_STYLE_NAMES, "short", n.span)?;
    let mut styles = String::new();
    let mut shown = String::new();
    for (at, unit) in DURATION_UNITS.iter().enumerate() {
        let (mut code, mut display) = duration_default(&style, at);
        let mut wrote_style = false;
        if let Some(written) = written(b, opts, unit, n.span)? {
            wrote_style = true;
            let Some(which) = DURATION_STYLE.iter().position(|s| *s == written) else {
                return err(
                    b.file,
                    n.span,
                    format!(
                        "`{written}` is not a {unit} this build has; it takes {}",
                        DURATION_STYLE.join(", ")
                    ),
                );
            };
            // The three below a second have no width of their own to write and
            // the four above an hour take no numeric form, which is the
            // standard's own table rather than a limit here.
            code = ['l', 's', 'n', 'u', 'd'][which];
            if at < 4 && which >= 3 {
                return err(
                    b.file,
                    n.span,
                    format!("`{unit}` takes long, short or narrow; only an hour and what is under it may be numeric"),
                );
            }
        }
        // A unit the call gave a width of its own is shown whatever it holds,
        // which is the standard's rule and not an obvious one: `{ years:
        // "long" }` of an hour and a half is `0 years, 1 hr, 30 min`.
        if wrote_style {
            display = 'w';
        }
        let key = format!("{unit}Display");
        if let Some(w) = written(b, opts, &key, n.span)? {
            let Some(which) = DURATION_DISPLAY.iter().position(|s| *s == w) else {
                return err(
                    b.file,
                    n.span,
                    format!("`{w}` is not a {key} this build has; it takes auto, always"),
                );
            };
            display = if which == 1 { 'w' } else { 'a' };
        }
        styles.push(code);
        shown.push(display);
    }
    let frac = match count(b, opts, "fractionalDigits", n.span)? {
        Some(v) => {
            bound(b, Some(v), 0, 9, "fractionalDigits", n.span)?;
            v as f64
        }
        None => -1.0,
    };
    let styles = b.intern(&styles);
    let shown = b.intern(&shown);
    // The list the items are joined with follows the `style` option alone and
    // not the widths the units were given: `{ years: "narrow" }` still joins
    // with the short list, which is a comma here and `und` in German.
    let width = DURATION_STYLE_NAMES.iter().position(|s| *s == style).unwrap_or(1) as f64;
    Ok(vec![
        tag,
        Operand::Const(Const::Str(styles)),
        Operand::Const(Const::Str(shown)),
        Operand::Const(Const::F64(frac.to_bits())),
        Operand::Const(Const::F64(width.to_bits())),
    ])
}

/// The four the standard spells, which `named` needs as an iterator.
const DURATION_STYLE_NAMES: &[&str] = &["long", "short", "narrow", "digital"];

/// `format(duration)`, which reads the ten fields where the argument's layout
/// has them and hands the runtime ten doubles and the word saying which were
/// written.
///
/// A duration is data rather than an option bag, so this does not ask for it to
/// be written at the call: what it asks is that its *type* name the fields,
/// which an object literal, a `const` bound to one and a parameter all do.
pub fn duration_format<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let args = duration_values(b, &cx)?;
    let rv = b.rt_call("ts_intl_duration_format", args, Ty::Str, Repr::F64);
    Ok((rv, Ty::Str, Repr::F64))
}

/// The receiver and the ten fields, which both members take.
fn duration_values<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Vec<Operand>> {
    let recv = cx.recv.clone().expect("a receiver, the member being on the prototype");
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.call.span, "`format` takes the duration to write");
    };
    let (rv, ty, repr) = b.expr(arg)?;
    let value = b.materialise(rv, ty.clone(), repr);
    let Ty::Shape(shape) = ty.inner().clone() else {
        return err(
            b.file,
            cx.call.span,
            format!(
                "`format` takes a duration whose fields this compiler can name, and this is a {}",
                b.a.show(&ty)
            ),
        );
    };
    let sh = b.a.shapes[shape as usize].clone();
    let mut values = Vec::new();
    for unit in DURATION_UNITS {
        match sh.field(unit) {
            Some((i, f)) => {
                let load = RValue::Load(Place::Field {
                    base: value.local().expect("a materialised object"),
                    index: i as u32,
                    owner: FieldOwner::Shape(shape),
                });
                let (rv, t, r) = b.convert(load, f.ty.clone(), f.repr, &Ty::Num, Repr::F64);
                values.push(b.materialise(rv, t, r));
            }
            // A field the type does not have is absent, which is the same NaN
            // a field the layout has and the literal never wrote reads as.
            None => values.push(Operand::Const(Const::F64(f64::NAN.to_bits()))),
        }
    }
    let mut args = vec![recv];
    args.extend(values);
    Ok(args)
}

/// The same duration in pieces, which is the same ten doubles and the record's
/// counting pair beside them.
pub fn duration_parts<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let out = cx.ty.clone();
    let Ty::Array(part) = out.inner() else {
        return err(b.file, cx.call.span, "`formatToParts` answers a list of parts");
    };
    let ops = Operand::Const(Const::ElemOps((**part).clone()));
    let mut args = duration_values(b, &cx)?;
    args.push(ops);
    let rv = b.rt_call("ts_intl_duration_parts", args, out.clone(), Repr::F64);
    Ok((rv, out, Repr::F64))
}

/// The six keywords `new Intl.Locale(tag, options)` may set, under ICU's own
/// legacy names: what the runtime holds is one identifier and
/// `uloc_forLanguageTag` writes a tag's extensions with those keys, so an
/// option folded onto it has to use the same ones or the two would not meet.
const LOCALE_KEYS: &[(&str, &str)] = &[
    ("calendar", "calendar"),
    ("collation", "collation"),
    ("hourCycle", "hours"),
    ("caseFirst", "colcasefirst"),
    ("numberingSystem", "numbers"),
    ("firstDayOfWeek", "fw"),
    ("numeric", "colnumeric"),
];

/// `new Intl.Locale(locales, options)`, as the tag and the keywords it carries.
pub fn locale_args<'a>(b: &mut Builder<'a>, n: &'a NewExpression<'a>) -> R<Vec<Operand>> {
    let tag = locale_operand(b, n.arguments.first())?;
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let mut keywords: Vec<String> = Vec::new();
    for (name, key) in LOCALE_KEYS {
        // `numeric` is the one written as a boolean, which ICU takes as the
        // word rather than the value.
        if *name == "numeric" {
            match property(opts, name) {
                None => {}
                Some(Expression::BooleanLiteral(v)) => {
                    keywords.push(format!("{key}={}", if v.value { "yes" } else { "no" }));
                }
                Some(_) => {
                    return err(
                        b.file,
                        n.span,
                        "`numeric` has to be written out as `true` or `false` at the call here",
                    );
                }
            }
            continue;
        }
        if let Some(v) = written(b, opts, name, n.span)? {
            keywords.push(format!("{key}={v}"));
        }
    }
    let text = keywords.join(";");
    let at = b.intern(&text);
    Ok(vec![tag, Operand::Const(Const::Str(at))])
}
