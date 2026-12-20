//! What a pattern calls, whichever engine holds it.
//!
//! Every operation over a whole subject takes the matcher as two arguments: the
//! function the compiler emitted for a pattern written down, and the object the
//! runtime parsed for one that arrived as a string. Exactly one of them is set.
//! That is what lets `s.replace(re, ...)` mean the same thing either way rather
//! than existing only for the half the compiler could see.
//!
//! The matching is emitted by the compiler: see `src/regex/emit.rs`. These are
//! the two things it cannot do for itself, decoding one character above ASCII
//! and building the strings an operation over a whole subject answers with.
//! Every one of them takes the matcher as a pointer, which is what makes one
//! helper serve every pattern in the program.

use super::*;

pub static MEMBERS: &[Rt] = &[
    rt("ts_re_cp", "i64", &["ptr", "i64", "i64"], Flag::NOUNWIND),
    // The literal first byte a match must begin with, found rather than
    // tested for at every position.
    rt("ts_re_skip", "i64", &["ptr", "i64", "i64", "i32"], Flag::NOUNWIND),
    // A pattern written down that the emitted code cannot match: libregexp
    // over the pattern's own cached bytecode, behind the matcher's signature.
    rt("ts_re_lre_find", "i64", &["ptr", "ptr", "i64", "ptr", "i64", "ptr", "i64", "i64", "ptr"], Flag::NOUNWIND),
    // The two a matcher reaches for itself, which is why they are here rather
    // than with the other string helpers: what calls them is emitted IR.
    rt("ts_str_bytes", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_flatten", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_re_test", "i32", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_re_search", "double", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_re_find", "i64", &["ptr", "ptr", "ptr", "i64", "ptr"], Flag::NOUNWIND),
    rt("ts_re_replace", "ptr", &["ptr", "ptr", "ptr", "i32", "ptr", "i32", "ptr"], Flag::NOUNWIND),
    rt("ts_re_split", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_re_match", "ptr", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    // `exec`, and a `match` without `g`, which answer an array carrying where
    // it matched and what it matched against.
    rt("ts_re_exec", "ptr", &["ptr", "ptr", "ptr", "i32", "ptr"], Flag::NOUNWIND),
    rt("ts_re_match_iter", "ptr", &["ptr", "ptr", "ptr", "i32", "ptr"], Flag::NOUNWIND),
    rt("ts_match_index", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_match_input", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_match_groups", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_match_indices", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_match_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_re_match_all", "ptr", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_re_match_dyn", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_match_carries", "i32", &["ptr"], Flag::NOUNWIND),
    // The replacer is called through this, so it can unwind: a `throw` inside
    // one has to pass through the helper the way it would through any frame.
    rt("ts_re_replace_fn", "ptr", &["ptr", "ptr", "ptr", "i32", "ptr", "i32"], Flag::NONE),
    rt("ts_re_replace_dyn_fn", "ptr", &["ptr", "ptr", "ptr", "i32", "i32"], Flag::UNKNOWN),
    // A pattern that was not known where it was written, which is a counted
    // object rather than a function the emitter wrote. `runtime/regexp.c`.
    //
    // `ts_regexp_new` can throw, because a pattern that arrives as a string can
    // be one no engine here will match and the program has to be told which
    // construct that was.
    rt("ts_regexp_new", "ptr", &["ptr", "ptr"], Flag::NONE),
    // The pattern was parsed where it was written, so this one cannot throw.
    rt("ts_regexp_new_compiled", "ptr", &["ptr", "ptr", "ptr", "i32", "ptr"], Flag::NOUNWIND),
    rt("ts_regexp_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_test", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_regexp_search", "i64", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_regexp_source", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_to_str", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_flags", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_global", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_ignore_case", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_multiline", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_dot_all", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_sticky", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_unicode", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_unicode_sets", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_has_indices", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_escape", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_last_index", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_regexp_set_last_index", "void", &["ptr", "double"], Flag::NOUNWIND),
];
