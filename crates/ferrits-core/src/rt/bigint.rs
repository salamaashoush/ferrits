//! `bigint`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_bigint_dup", "void", &["ptr"], Flag::NOUNWIND),
    // The heap form of a value that may be the inline word, for a sum that
    // tags the low bits of its member's pointer.
    rt("ts_bigint_heap", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_share_bigint", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_bigint_drop", "void", &["ptr"], Flag::NOUNWIND),
    // The digits as the source wrote them, which is a `SyntaxError` when they
    // are not digits of the radix they claim.
    rt("ts_bigint_parse", "ptr", &["ptr"], Flag::NONE),
    // `BigInt("...")`, whose grammar is not a literal's.
    rt("ts_bigint_from_str", "ptr", &["ptr"], Flag::NONE),
    rt("ts_bigint_literal", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_bigint_from_i64", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_bigint_from_i128_words", "ptr", &["i64", "i64"], Flag::NOUNWIND),
    rt("ts_bigint_from_u64", "ptr", &["i64"], Flag::NOUNWIND),
    // `BigInt(x)` refuses a number that is not an integer.
    rt("ts_bigint_from_f64", "ptr", &["double"], Flag::NONE),
    rt("ts_bigint_to_str", "ptr", &["ptr"], Flag::NOUNWIND),
    // The radix form, which throws for one outside two to thirty-six.
    rt("ts_bigint_to_radix", "ptr", &["ptr", "double"], Flag::NONE),
    // What `console.log` writes, which is the digits and an `n`. `String(10n)`
    // is `"10"`, so the two conversions are not the same one.
    rt("ts_bigint_inspect", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_bigint_to_f64", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_bigint_to_i64_wrap", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_bigint_word", "i64", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_bigint_add", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_bigint_sub", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_bigint_mul", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // Dividing by zero is a `RangeError`, where a `number` answers an
    // infinity: there is no infinite integer.
    rt("ts_bigint_div", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_bigint_rem", "ptr", &["ptr", "ptr"], Flag::NONE),
    // A negative exponent is a `RangeError`, there being no fractions.
    rt("ts_bigint_pow", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_bigint_neg", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_bigint_cmp", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_bigint_cmp_f64", "i32", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_bigint_and", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_bigint_or", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_bigint_xor", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_bigint_not", "ptr", &["ptr"], Flag::NOUNWIND),
    // A shift past what a program could want the memory for is a `RangeError`
    // rather than an attempt.
    rt("ts_bigint_shl", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_bigint_shr", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_bigint_as_int_n", "ptr", &["double", "ptr"], Flag::NONE),
    rt("ts_bigint_as_uint_n", "ptr", &["double", "ptr"], Flag::NONE),
];
