//! `Intl`, which is a locale table and a formatter over it.
//!
//! `runtime/intl/data.h` is 42 KB of constants read out of node by
//! `runtime/intl/gen.mjs`, and a program that never writes `Intl` links none
//! of it: `intl.c` is a translation unit of its own and the linker takes an
//! archive member whole or not at all.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Thirteen arguments and twelve of them are constants the caller folded,
    // the options being read where they are written. That is the type's whole
    // reason for existing: what node does on every construction is done here
    // once, at compile time.
    rt(
        "ts_intl_number_new",
        "ptr",
        &[
            "ptr", "double", "double", "double", "double", "double", "double", "double",
            "double", "double", "double", "double", "double",
        ],
        Flag::NONE,
    ),
    // The same without an object: `toLocaleString` builds one formatter,
    // formats once and throws it away, so this holds it on the stack and
    // allocates nothing at all.
    rt(
        "ts_intl_number_once",
        "ptr",
        &[
            "double", "ptr", "double", "double", "double", "double", "double", "double",
            "double", "double", "double", "double", "double", "double",
        ],
        Flag::NONE,
    ),
    rt("ts_intl_number_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_format", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_intl_number_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_number_numbering", "ptr", &["ptr"], Flag::NOUNWIND),
    // `new Intl.ListFormat(locales, { type, style })`, which is the same two
    // constants a locale and a pattern set need and nothing else.
    rt("ts_intl_list_new", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_intl_list_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_format", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_intl_list_locale", "ptr", &["ptr"], Flag::NOUNWIND),
    // `new Intl.PluralRules(locales, { type, ...digits })`. The digit options
    // are here because they decide the answer: `v` and `f` are read off the
    // number *as the rules would write it*, so a minimum fraction digit moves
    // English's 1 from `one` to `other`.
    rt(
        "ts_intl_plural_new",
        "ptr",
        &["ptr", "double", "double", "double", "double", "double", "double", "double"],
        Flag::NONE,
    ),
    rt("ts_intl_plural_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_plural_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_intl_plural_select", "ptr", &["ptr", "double"], Flag::NOUNWIND),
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
    // Its own pair, because the components do not carry the same set of
    // locales: 198 of the 869 have numbers of their own and borrow their
    // lists, and `supportedLocalesOf` reports each surface's own answer.
    rt("ts_intl_list_supported_one", "ptr", &["ptr"], Flag::NONE),
    rt("ts_intl_list_supported_many", "ptr", &["ptr"], Flag::NONE),
];
