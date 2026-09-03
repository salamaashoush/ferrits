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
    rt("ts_intl_number_new", "ptr", &["ptr", "ptr", "ptr", "double", "double"], Flag::NONE),
    // The same without an object: `toLocaleString` builds one formatter,
    // formats once and throws it away, so this holds it on the stack.
    rt(
        "ts_intl_number_once",
        "ptr",
        &["ptr", "double", "ptr", "ptr", "double", "double"],
        Flag::NONE,
    ),
    rt("ts_intl_number_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_format", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_intl_number_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_numbering", "ptr", &["ptr"], Flag::NOUNWIND),
    // `new Intl.ListFormat(locales, { type, style })`, which is the two
    // constants ICU's own list formatter takes and nothing else.
    rt("ts_intl_list_new", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_intl_list_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_format", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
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
    rt("ts_intl_plural_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_plural_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_plural_supported_many", "ptr", &["ptr"], Flag::NONE),
    // The canonical spelling of a tag, and whether there is data under it.
    // Both are about a locale rather than about a formatter, so neither takes
    // one: `Intl.getCanonicalLocales` is a static and answers for a tag no
    // constructor ever saw.
    rt("ts_intl_canonical_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_canonical_many", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_supported_many", "ptr", &["ptr"], Flag::NONE),
    // Its own pair, because ICU's packages do not carry the same set of
    // locales: one may have numbers of its own and borrow its lists, and
    // `supportedLocalesOf` reports each surface's own answer.
    rt("ts_intl_list_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_list_supported_many", "ptr", &["ptr"], Flag::NONE),
];
