//! `String`.
//!
//! Every one of these was a signature in one file and a match arm in another,
//! with nothing tying them. They were the first surface moved onto the table,
//! and they moved needing only one thing it could not already say: `slice` and
//! `substring` pass the runtime a flag for whether the end was given at all,
//! which `Have` is.

use super::*;

/// Why Annex B's HTML methods are not built. One sentence, thirteen members.
const HTML_METHOD: &str = "it is an Annex B method that wraps the receiver in an HTML tag, \
                           which is in the specification so the web does not break and has \
                           nothing to do with strings; write the markup where the markup is";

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
        fn match(_) -> ([Str]) = Lower::Todo;
        fn matchAll(_) -> (Iter<[Str]>) = Lower::Todo;
        fn search(_) -> Num = Lower::Todo;

        // Annex B's HTML methods, which wrap the receiver in a tag. They are
        // in the specification only so that the web does not break, every one
        // of them builds markup by string concatenation that no program should
        // be writing, and none has anything to do with strings. Refused rather
        // than left undeclared so a program reaching one is told it is a
        // decision rather than a gap.
        fn anchor(Str) -> Str = Lower::Refused(HTML_METHOD);
        fn big() -> Str = Lower::Refused(HTML_METHOD);
        fn blink() -> Str = Lower::Refused(HTML_METHOD);
        fn bold() -> Str = Lower::Refused(HTML_METHOD);
        fn fixed() -> Str = Lower::Refused(HTML_METHOD);
        fn fontcolor(Str) -> Str = Lower::Refused(HTML_METHOD);
        fn fontsize(Str) -> Str = Lower::Refused(HTML_METHOD);
        fn italics() -> Str = Lower::Refused(HTML_METHOD);
        fn link(Str) -> Str = Lower::Refused(HTML_METHOD);
        fn small() -> Str = Lower::Refused(HTML_METHOD);
        fn strike() -> Str = Lower::Refused(HTML_METHOD);
        fn sub() -> Str = Lower::Refused(HTML_METHOD);
        fn sup() -> Str = Lower::Refused(HTML_METHOD);

        // The fourth argument says whether an end was written at all, which is
        // not the same as it being zero: `slice(2)` runs to the end and
        // `slice(2, 0)` is empty.
        opt1 slice(Num, Num) -> Str =
            Lower::Rt("ts_str_slice", &[Recv, At(0), AtOr(1, F(0.0)), Have(1)]);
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

        opt1 split(Str, Num) -> [Str] =
            Lower::Rt("ts_str_split", &[Recv, At(0), AtOr(1, F(-1.0))]);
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

        fn replace(Str, Str) -> Str =
            Lower::Rt("ts_str_replace", &[Recv, At(0), At(1), Const(B(false))]);
        fn replaceAll(Str, Str) -> Str =
            Lower::Rt("ts_str_replace", &[Recv, At(0), At(1), Const(B(true))]);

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
        fn valueOf() -> Str = Lower::Custom(crate::build::lower::string::identity);
        fn toString() -> Str = Lower::Custom(crate::build::lower::string::identity);

        // Strings here are UTF-8, which cannot hold a lone surrogate, so every
        // one of them is well formed and the repair is the identity.
        fn isWellFormed() -> Bool = Lower::Rt("ts_str_is_well_formed", &[Recv]);
        fn toWellFormed() -> Str = Lower::Rt("ts_str_to_well_formed", &[Recv]);

        // The root locale, which is what these two are for every locale but
        // Turkish, Azeri and Lithuanian: only those three map a letter
        // differently, and reaching them needs a locale argument this does not
        // take. `Number.prototype.toLocaleString` is a `Todo` rather than this,
        // because its default differs from the plain answer for every number.
        fn toLocaleUpperCase() -> Str = Lower::Rt("ts_str_upper", &[Recv]);
        fn toLocaleLowerCase() -> Str = Lower::Rt("ts_str_lower", &[Recv]);

        // Unicode normalisation needs the decomposition and composition
        // tables, which are a hundred kilobytes of data this does not carry.
        // Declared so a program asking for it is told that by name.
        // ICU's normaliser under the four names the standard gives it,
        // which is `runtime/intl.c` because that is the file that has ICU.
        // Outside those four is the `RangeError` node throws.
        opt0 normalize(Str) -> Str =
            Lower::Rt("ts_str_normalize", &[Recv, AtOr(0, S("NFC"))]);
    }

    "String" {
        // Any number of arguments, so the call site gathers them into an
        // array. `fromCharCode` takes UTF-16 code units and pairs the
        // surrogates; `fromCodePoint` takes code points and refuses what is
        // not one.
        rest fromCharCode(Num) -> Str = Lower::Rt("ts_str_from_char_code", &[RestFrom(0)]);
        rest fromCodePoint(Num) -> Str = Lower::Rt("ts_str_from_code_point", &[RestFrom(0)]);
    
        // A tagged template's cooked strings joined with the substitutions
        // between them, and the one member of this surface that is about
        // templates rather than about strings. A tagged template already
        // passes a frozen strings array that is a compile-time constant here,
        // so what this needs is the `raw` half of that array beside it.
        rest raw(_, _) -> Str = Lower::Todo;
}
}
