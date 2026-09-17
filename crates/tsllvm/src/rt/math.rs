//! `Math`, from the fdlibm V8 ships rather than from the machine's `libm`.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_f64_integer_bound", "i64", &["double", "i32"], f(Flag::NOUNWIND, Flag::PURE)),
    // `Object.is` over numbers. `===` answers differently for NaN and for the
    // two zeroes, and neither difference is a comparison the emitter can write.
    rt("ts_num_same_value", "i32", &["double", "double"], Flag::NOUNWIND),
    // `%` over doubles, with the whole-number case answered by the machine's
    // own remainder rather than by `fmod`.
    rt("ts_num_rem", "double", &["double", "double"], Flag::NOUNWIND),
    // `Math`, from the fdlibm V8 ships rather than from the machine's `libm`,
    // which disagrees with node on a quarter of the values tried. See
    // `runtime/math.cpp` and `runtime/vendor/NOTICE`.
    rt("ts_math_acos", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_acosh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_asin", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_asinh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_atan", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_atan2", "double", &["double", "double"], Flag::NOUNWIND),
    rt("ts_math_atanh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_cbrt", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_cos", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_cosh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_exp", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_expm1", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log1p", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log2", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log10", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_sin", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_sinh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_tan", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_tanh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_fround", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_f16round", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_clz32", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_hypot2", "double", &["double", "double"], Flag::NOUNWIND),
    rt("ts_math_hypot3", "double", &["double", "double", "double"], Flag::NOUNWIND),
    rt("ts_math_hypot", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_math_sum_precise", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_math_round", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_random", "double", &[], Flag::NOUNWIND),
];
