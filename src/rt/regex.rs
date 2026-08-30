//! What a compiled pattern calls.
//!
//! The matching is emitted by the compiler: see `src/regex/emit.rs`. These are
//! the two things it cannot do for itself, decoding one character above ASCII
//! and building the strings an operation over a whole subject answers with.
//! Every one of them takes the matcher as a pointer, which is what makes one
//! helper serve every pattern in the program.

use super::*;

pub static MEMBERS: &[Rt] = &[
    rt("ts_re_cp", "i64", &["ptr", "i64", "i64"], Flag::NOUNWIND),
    // The two a matcher reaches for itself, which is why they are here rather
    // than with the other string helpers: what calls them is emitted IR.
    rt("ts_str_bytes", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_flatten", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_re_test", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_re_search", "double", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_re_find", "i64", &["ptr", "ptr", "i64", "ptr"], Flag::NOUNWIND),
    rt("ts_re_replace", "ptr", &["ptr", "ptr", "i32", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_re_split", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_re_match", "ptr", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_re_match_all", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // The replacer is called through this, so it can unwind: a `throw` inside
    // one has to pass through the helper the way it would through any frame.
    rt("ts_re_replace_fn", "ptr", &["ptr", "ptr", "i32", "ptr", "i32"], Flag::NONE),
];
