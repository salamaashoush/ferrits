//! `String`.
//!
//! Every one of these was a signature in one file and a match arm in another,
//! with nothing tying them. They were the first surface moved onto the table,
//! and they moved needing only one thing it could not already say: `slice` and
//! `substring` pass the runtime a flag for whether the end was given at all,
//! which `Have` is.

use std::sync::Arc;
use super::*;

members! {
    "String.prototype" {
        fn toUpperCase() -> Str = Lower::Rt("ts_str_upper", &[Recv]);
        fn toLowerCase() -> Str = Lower::Rt("ts_str_lower", &[Recv]);

        // One helper, two flags: which ends to trim.
        fn trim() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(true)), Const(B(true))]);
        fn trimStart() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(true)), Const(B(false))]);
        fn trimEnd() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(false)), Const(B(true))]);
        // Annex B's names for the same two, which every engine has and which a
        // program written before ES2019 uses. One helper and the same flags,
        // so they cannot come to disagree with the pair above.
        fn trimLeft() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(true)), Const(B(false))]);
        fn trimRight() -> Str =
            Lower::Rt("ts_str_trim", &[Recv, Const(B(false)), Const(B(true))]);

        // The three that take a pattern. Each is `src/regex/`'s matcher over
        // the receiver, and what they answer is where the work is: `match`
        // answers an array with `index` and `input` on it, `matchAll` an
        // iterator of those, and `search` an offset. A pattern written at the
        // call is compiled to a matcher this compiler emits, so none of these
        // waits on a regexp engine; they wait on the result shapes.
        // The declared results are the shape without the extras: a match is an
        // array of the whole match and its groups, and node hangs `index`,
        // `input` and `groups` off that array. A `Todo` only has to be
        // printable enough to name itself, and `_` is not: with no rule beside
        // it that resolves to `void`, and a program was told it could not
        // declare a variable of that type rather than which member it was
        // waiting on.
        opt0 match(_) -> (Null<MatchResult>) from pattern_ty = Lower::Custom(crate::build::lower::string::pattern);
        opt0 matchAll(_) -> (Iter<MatchResult>) from pattern_ty = Lower::Custom(crate::build::lower::string::pattern);
        opt0 search(_) -> Num from pattern_ty = Lower::Custom(crate::build::lower::string::pattern);

        // Annex B's HTML wrapper methods (`CreateHTML`).
        opt0 anchor(_) -> Str = Lower::Custom(crate::build::lower::string::html);
        fn big() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("big")), Const(S("")), Const(S(""))]);
        fn blink() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("blink")), Const(S("")), Const(S(""))]);
        fn bold() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("b")), Const(S("")), Const(S(""))]);
        fn fixed() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("tt")), Const(S("")), Const(S(""))]);
        opt0 fontcolor(_) -> Str = Lower::Custom(crate::build::lower::string::html);
        opt0 fontsize(_) -> Str = Lower::Custom(crate::build::lower::string::html);
        fn italics() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("i")), Const(S("")), Const(S(""))]);
        opt0 link(_) -> Str = Lower::Custom(crate::build::lower::string::html);
        fn small() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("small")), Const(S("")), Const(S(""))]);
        fn strike() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("strike")), Const(S("")), Const(S(""))]);
        fn sub() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("sub")), Const(S("")), Const(S(""))]);
        fn sup() -> Str = Lower::Rt("ts_str_html", &[Recv, Const(S("sup")), Const(S("")), Const(S(""))]);

        // The fourth argument says whether an end was written at all, which is
        // not the same as it being zero: `slice(2)` runs to the end and
        // `slice(2, 0)` is empty. A start left off is `0`, so `slice()` is
        // the whole string.
        opt0 slice(Num, Num) -> Str =
            Lower::Rt("ts_str_slice", &[Recv, AtOr(0, F(0.0)), AtOr(1, F(0.0)), Have(1)]);
        opt1 substring(Num, Num) -> Str =
            Lower::Rt("ts_str_substring", &[Recv, At(0), AtOr(1, F(0.0)), Have(1)]);

        // Every one of these takes a position the standard measures in UTF-16
        // code units, and leaving it off is not the same as passing zero for
        // the last two: `endsWith(p)` asks about the end of the string and
        // `endsWith(p, 0)` about the empty prefix, so `Have` carries which.
        opt1 indexOf(Str, Num) -> Num =
            Lower::Rt("ts_str_index_of", &[Recv, At(0), AtOr(1, I(0))]);
        // The default is the end, and `NaN` is how the helper is told so: zero
        // would mean "no match may start past the first character".
        opt1 lastIndexOf(Str, Num) -> Num =
            Lower::Rt("ts_str_last_index_of", &[Recv, At(0), AtOr(1, F(f64::NAN))]);
        opt1 includes(Str, Num) -> Bool =
            Lower::Rt("ts_str_includes", &[Recv, At(0), AtOr(1, F(0.0))]);
        opt1 startsWith(Str, Num) -> Bool =
            Lower::Rt("ts_str_starts_with", &[Recv, At(0), AtOr(1, F(0.0))]);
        opt1 endsWith(Str, Num) -> Bool =
            Lower::Rt("ts_str_ends_with", &[Recv, At(0), AtOr(1, F(0.0)), Have(1)]);

        opt1 split(_, Num) -> [Str] from split_ty =
            Lower::Custom(crate::build::lower::string::split);
        fn repeat(Num) -> Str = Lower::Rt("ts_str_repeat", &[Recv, At(0)]);
        fn concat(Str) -> Str = Lower::Rt("ts_str_concat", &[Recv, At(0)]);
        opt1 localeCompare(Str, _, Opts) -> Num = Lower::Custom(crate::build::lower::intl::locale_compare);

        // Two members and not one. `charAt` clamps and answers the empty
        // string outside the range; `at` counts a negative index back from the
        // end and answers `undefined` outside it. They shared a helper under a
        // comment saying a negative index could not be reached, and
        // `"Hello".at(-1)` is one.
        fn charAt(Num) -> Str = Lower::Rt("ts_str_char_at", &[Recv, At(0)]);
        fn at(Num) -> (Opt<Str>) = Lower::Rt("ts_str_at", &[Recv, At(0)]);
        fn charCodeAt(Num) -> Num = Lower::Rt("ts_str_char_code_at", &[Recv, At(0)]);
        // Not the same helper as `charCodeAt`, which is what it used to be:
        // outside the basic plane one answers a surrogate and the other the
        // code point, and outside the string one answers NaN and the other
        // `undefined`, which is why this one is optional.
        fn codePointAt(Num) -> (Opt<Num>) =
            Lower::Rt("ts_str_code_point_at", &[Recv, At(0)]);

        fn replace(_, Str) -> Str from replace_ty =
            Lower::Custom(crate::build::lower::string::replace);
        fn replaceAll(_, Str) -> Str from replace_ty =
            Lower::Custom(crate::build::lower::string::replace);

        // The pad defaults to a space, which the table interns like any other
        // literal the source never wrote.
        opt1 padStart(Num, Str) -> Str =
            Lower::Rt("ts_str_pad", &[Recv, At(0), AtOr(1, S(" ")), Const(B(true))]);
        opt1 padEnd(Num, Str) -> Str =
            Lower::Rt("ts_str_pad", &[Recv, At(0), AtOr(1, S(" ")), Const(B(false))]);

        // Annex B, and not the same as `slice`: the second argument is a
        // count rather than an end, and a negative start counts back.
        opt1 substr(Num, Num) -> Str =
            Lower::Rt("ts_str_substr", &[Recv, At(0), AtOr(1, F(0.0)), Have(1)]);

        // A string is already itself, which is what both of these answer.
        // They are here because a program written against the standard calls
        // them, and refusing a no-op is a stop for nothing.
        fn valueOf() -> Str value crate::build::lower::string::proto_value_of_value =
            Lower::Custom(crate::build::lower::string::identity);
        fn toString() -> Str = Lower::Custom(crate::build::lower::string::identity);

        // Strings here are UTF-8, which cannot hold a lone surrogate, so every
        // one of them is well formed and the repair is the identity.
        fn isWellFormed() -> Bool = Lower::Rt("ts_str_is_well_formed", &[Recv]);
        fn toWellFormed() -> Str = Lower::Rt("ts_str_to_well_formed", &[Recv]);

        // Root-locale case mapping, accepting the optional `locales` argument
        // (`string | Intl.Locale | (string | Intl.Locale)[] | undefined`).
        opt0 toLocaleUpperCase(_) -> Str from locale_case_ty =
            Lower::Custom(crate::build::lower::string::locale_case);
        opt0 toLocaleLowerCase(_) -> Str from locale_case_ty =
            Lower::Custom(crate::build::lower::string::locale_case);

        // ICU's normaliser under the four names the standard gives it,
        // which is `runtime/intl.c` because that is the file that has ICU.
        // Outside those four is the `RangeError` node throws.
        opt0 normalize((Opt<Str>)) -> Str = Lower::Custom(crate::build::lower::string::normalize);
    }

    "TemplateStringsArray.prototype" {
        prop raw() -> ([Str]) = Lower::Rt("ts_template_strings_raw", &[Recv]);
    }

    "String" {
        // Any number of arguments, so the call site gathers them into an
        // array. `fromCharCode` takes UTF-16 code units and pairs the
        // surrogates; `fromCodePoint` takes code points and refuses what is
        // not one.
        rest fromCharCode(Num) -> Str = Lower::Rt("ts_str_from_char_code", &[RestFrom(0)]);
        rest fromCodePoint(Num) -> Str = Lower::Rt("ts_str_from_code_point", &[RestFrom(0)]);
        rest raw(_, _) -> Str = Lower::Custom(crate::build::lower::string::raw);
    }
}

fn is_string_pattern(r: &dyn Ret, t: &Ty, allow_undef: bool) -> bool {
    if !allow_undef && t.is_opt() {
        return false;
    }
    match t.inner() {
        Ty::Str
        | Ty::StrLit(_)
        | Ty::StrSet(_)
        | Ty::RegExp
        | Ty::Regex
        | Ty::Any
        | Ty::Never
        | Ty::Error => true,
        Ty::Undef | Ty::Void => allow_undef,
        Ty::Sum(_) => r.tagged_members(t.inner()).is_some_and(|ms| {
            !ms.is_empty() && ms.iter().all(|m| is_string_pattern(r, m, allow_undef))
        }),
        _ => false,
    }
}

fn pattern_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args();
    if args.len() > 1 {
        return Err(format!("`{}` takes 0..1 argument(s), got {}", r.member(), args.len()));
    }
    if let Some(pat) = args.first()
        && !is_string_pattern(r, pat, true)
    {
        return Err(format!(
            "`{}` takes a `string | RegExp` pattern, got `{}`",
            r.member(),
            r.show(pat)
        ));
    }
    Ok(match r.member() {
        "match" => Ty::MatchResult.opt_with(crate::ty::Nullish::NULL),
        "matchAll" => Ty::Iter(Arc::new(Ty::MatchResult)),
        "search" => Ty::Num,
        _ => Ty::Error,
    })
}

fn split_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args();
    if args.is_empty() || args.len() > 2 {
        return Err(format!("`split` takes 1..2 argument(s), got {}", args.len()));
    }
    let pat = &args[0];
    if !is_string_pattern(r, pat, false) {
        return Err(format!(
            "`split` takes a `string | RegExp` separator, got `{}`",
            r.show(pat)
        ));
    }
    if let Some(limit) = args.get(1)
        && !matches!(limit.inner(), Ty::Error)
        && !r.compatible(limit, &Ty::Num.opt())
    {
        return Err(format!("`split` limit must be a number, got `{}`", r.show(limit)));
    }
    Ok(Ty::Array(Arc::new(Ty::Str)))
}

fn is_locale_arg(r: &dyn Ret, t: &Ty) -> bool {
    match t.inner() {
        Ty::Str
        | Ty::StrLit(_)
        | Ty::StrSet(_)
        | Ty::Locale
        | Ty::Undef
        | Ty::Void
        | Ty::Any
        | Ty::Unknown
        | Ty::Never
        | Ty::Error => true,
        Ty::Array(e) => is_locale_arg(r, e),
        Ty::Tuple(items) => items.iter().all(|item| is_locale_arg(r, item)),
        Ty::Sum(_) => r.tagged_members(t.inner()).is_some_and(|ms| {
            !ms.is_empty() && ms.iter().all(|m| is_locale_arg(r, m))
        }),
        _ => false,
    }
}

fn locale_case_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args();
    if args.len() > 1 {
        return Err(format!("`{}` takes 0..1 argument(s), got {}", r.member(), args.len()));
    }
    if let Some(locales) = args.first()
        && !is_locale_arg(r, locales)
    {
        return Err(format!(
            "`{}` locales must be a string, `Intl.Locale`, or list of them, got `{}`",
            r.member(),
            r.show(locales)
        ));
    }
    Ok(Ty::Str)
}

fn replace_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args();
    if args.len() != 2 {
        return Err(format!("`{}` takes 2 argument(s), got {}", r.member(), args.len()));
    }
    let pat = &args[0];
    if !is_string_pattern(r, pat, false) {
        return Err(format!(
            "`{}` takes a `string | RegExp` pattern, got `{}`",
            r.member(),
            r.show(pat)
        ));
    }
    let rep = &args[1];
    if !matches!(rep.inner(), Ty::Error) && !r.compatible(rep, &Ty::Str) {
        return Err(format!(
            "`{}` replacement must be a string, got `{}`",
            r.member(),
            r.show(rep)
        ));
    }
    Ok(Ty::Str)
}
