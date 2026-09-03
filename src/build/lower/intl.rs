//! `Intl`: the two statics that take a locale rather than a formatter, and the
//! option reading `new Intl.NumberFormat` is made of.
//!
//! Every option here is read at the call and folded, which is the whole reason
//! `Intl.NumberFormat` is a type rather than a `lib/` class: what node does on
//! each construction, negotiating the locale and resolving the options against
//! what the data has, is done once here.

use super::super::*;
use super::Cx;

/// The names each option may take, in the order the runtime numbers them.
///
/// A written value that is not one of these is refused naming it, which is
/// what the standard does at run time and what the option types would do if a
/// constructor were a member the table could spell.
const STYLE: &[&str] = &["decimal", "percent"];
const NOTATION: &[&str] = &["standard", "scientific", "engineering"];
const SIGN: &[&str] = &["auto", "never", "always", "exceptZero", "negative"];
const GROUPING: &[&str] = &["auto", "always", "never", "min2"];
const ROUNDING: &[&str] = &[
    "ceil", "floor", "expand", "trunc", "halfCeil", "halfFloor", "halfExpand", "halfTrunc",
    "halfEven",
];
const TRAILING: &[&str] = &["auto", "stripIfInteger"];
const LIST_TYPE: &[&str] = &["conjunction", "disjunction", "unit"];
const PLURAL_TYPE: &[&str] = &["cardinal", "ordinal"];
const LIST_STYLE: &[&str] = &["long", "short", "narrow"];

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

/// A tag or a list of them, as the list every one of these answers.
///
/// Two helpers rather than an array built here: the argument is one shape or
/// the other and the type says which, so nothing has to be wrapped at run
/// time to find out.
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
    let mut args = vec![recv];
    args.extend(format_args(b, cx.call.arguments.first(), cx.call.arguments.get(1), cx.span)?);
    let rv = b.rt_call("ts_intl_number_once", args, Ty::Str, Repr::F64);
    Ok((rv, Ty::Str, Repr::F64))
}

/// `new Intl.NumberFormat(locales, options)`, as the thirteen constants the
/// runtime takes.
///
/// The locale may be an expression, a tag being something a program reads out
/// of a header. Everything else has to be written at the call, which is the
/// same rule `fs` and `text` follow for an options bag and is what makes a
/// misspelling an error naming it rather than a default nobody asked for.
pub fn number_format_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    format_args(b, n.arguments.first(), n.arguments.get(1), n.span)
}

/// The thirteen the runtime takes, out of the two arguments both forms have.
fn format_args<'a>(
    b: &mut Builder<'a>,
    locales: Option<&'a Argument<'a>>,
    options: Option<&'a Argument<'a>>,
    span: Span,
) -> R<Vec<Operand>> {
    let tag = match locales.and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr(e)?;
            let (rv, _, _) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
            b.materialise(rv, Ty::Str, Repr::F64)
        }
        None => Operand::Const(Const::Undef),
    };
    let opts = options.and_then(|a| a.as_expression());
    let mut args = vec![tag];
    args.push(named(b, opts, "style", STYLE, 0, span)?);
    args.push(named(b, opts, "notation", NOTATION, 0, span)?);
    args.push(named(b, opts, "signDisplay", SIGN, 0, span)?);
    args.push(grouping(b, opts, span)?);
    args.push(named(b, opts, "roundingMode", ROUNDING, 6, span)?);
    args.push(named(b, opts, "trailingZeroDisplay", TRAILING, 0, span)?);

    // The digit options, and the rule that decides between the two sets:
    // significant digits win where both are written and nobody said otherwise,
    // which is what `roundingPriority` of `auto` means.
    let percent = written(b, opts, "style", span)?.as_deref() == Some("percent");
    let min_significant = number(b, opts, "minimumSignificantDigits", span)?;
    let max_significant = number(b, opts, "maximumSignificantDigits", span)?;
    let significant = min_significant.is_some() || max_significant.is_some();
    let min_fraction = number(b, opts, "minimumFractionDigits", span)?;
    let max_fraction = number(b, opts, "maximumFractionDigits", span)?;
    args.push(count(number(b, opts, "minimumIntegerDigits", span)?.unwrap_or(1.0)));
    let low = min_fraction.unwrap_or(0.0);
    let default_high = if percent { 0.0 } else { 3.0 };
    args.push(count(low));
    args.push(count(max_fraction.unwrap_or(if low > default_high { low } else { default_high })));
    if significant {
        args.push(count(min_significant.unwrap_or(1.0)));
        args.push(count(max_significant.unwrap_or(21.0)));
    } else {
        args.push(count(0.0));
        args.push(count(0.0));
    }
    args.push(count(number(b, opts, "roundingIncrement", span)?.unwrap_or(1.0)));
    Ok(args)
}

/// `new Intl.PluralRules(locales, { type, ...digits })`, as the eight the
/// runtime takes.
///
/// The digit options are the same ones `NumberFormat` reads and they decide
/// the answer rather than only its shape: the category is the number's *as
/// written*, so a minimum fraction digit moves English's 1 from `one` to
/// `other`.
pub fn plural_args<'a>(b: &mut Builder<'a>, n: &'a NewExpression<'a>) -> R<Vec<Operand>> {
    let span = n.span;
    let tag = match n.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr(e)?;
            let (rv, _, _) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
            b.materialise(rv, Ty::Str, Repr::F64)
        }
        None => Operand::Const(Const::Undef),
    };
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    let min_significant = number(b, opts, "minimumSignificantDigits", span)?;
    let max_significant = number(b, opts, "maximumSignificantDigits", span)?;
    let significant = min_significant.is_some() || max_significant.is_some();
    let low = number(b, opts, "minimumFractionDigits", span)?.unwrap_or(0.0);
    let high = number(b, opts, "maximumFractionDigits", span)?
        .unwrap_or(if low > 3.0 { low } else { 3.0 });
    Ok(vec![
        tag,
        named(b, opts, "type", PLURAL_TYPE, 0, span)?,
        count(number(b, opts, "minimumIntegerDigits", span)?.unwrap_or(1.0)),
        count(low),
        count(high),
        count(if significant { min_significant.unwrap_or(1.0) } else { 0.0 }),
        count(if significant { max_significant.unwrap_or(21.0) } else { 0.0 }),
        named(b, opts, "roundingMode", ROUNDING, 6, span)?,
    ])
}

/// `new Intl.ListFormat(locales, { type, style })`, as the three the runtime
/// takes.
pub fn list_format_args<'a>(
    b: &mut Builder<'a>,
    n: &'a NewExpression<'a>,
) -> R<Vec<Operand>> {
    let tag = match n.arguments.first().and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, ty, repr) = b.expr(e)?;
            let (rv, _, _) = b.convert(rv, ty, repr, &Ty::Str, Repr::F64);
            b.materialise(rv, Ty::Str, Repr::F64)
        }
        None => Operand::Const(Const::Undef),
    };
    let opts = n.arguments.get(1).and_then(|a| a.as_expression());
    Ok(vec![
        tag,
        named(b, opts, "type", LIST_TYPE, 0, n.span)?,
        named(b, opts, "style", LIST_STYLE, 0, n.span)?,
    ])
}

fn count(v: f64) -> Operand {
    Operand::Const(Const::F64(v.to_bits()))
}

/// A written option, as its index in the list of names it may take.
fn named<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    names: &[&str],
    default: usize,
    span: Span,
) -> R<Operand> {
    let Some(text) = written(b, opts, key, span)? else {
        return Ok(count(default as f64));
    };
    match names.iter().position(|n| *n == text) {
        Some(at) => Ok(count(at as f64)),
        None => err(
            b.file,
            span,
            format!("`{text}` is not a {key} this build has; it takes {}", names.join(", ")),
        ),
    }
}

/// `useGrouping`, which the standard lets a program write five ways and two of
/// them are booleans: `true` is `always` and `false` is `never`.
fn grouping<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    span: Span,
) -> R<Operand> {
    let Some(value) = property(opts, "useGrouping") else { return Ok(count(0.0)) };
    match value {
        Expression::BooleanLiteral(v) => Ok(count(if v.value { 1.0 } else { 2.0 })),
        Expression::StringLiteral(s) => {
            let text = s.value.as_str();
            match GROUPING.iter().position(|n| *n == text) {
                Some(at) => Ok(count(at as f64)),
                None if text == "true" => Ok(count(1.0)),
                None if text == "false" => Ok(count(2.0)),
                None => err(
                    b.file,
                    span,
                    format!(
                        "`{text}` is not a useGrouping this build has; it takes {}",
                        GROUPING.join(", ")
                    ),
                ),
            }
        }
        _ => err(
            b.file,
            span,
            "`useGrouping` has to be written out at the call, as a string or a boolean",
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

/// A numeric option written at the call, folded to its value.
fn number<'a>(
    b: &mut Builder<'a>,
    opts: Option<&'a Expression<'a>>,
    key: &str,
    span: Span,
) -> R<Option<f64>> {
    match property(opts, key) {
        None => Ok(None),
        Some(Expression::NumericLiteral(v)) => Ok(Some(v.value)),
        Some(_) => err(
            b.file,
            span,
            format!("`{key}` has to be written out as a number at the call here"),
        ),
    }
}
