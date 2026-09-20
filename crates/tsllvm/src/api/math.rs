//! `Math`.
//!
//! Two kinds of member. The exact ones are LLVM intrinsics: `floor`, `sqrt`
//! and the rest are defined by IEEE 754 rather than by an implementation, so
//! they fold at compile time for a constant argument and are one instruction
//! otherwise.
//!
//! The rest are not exact, and there the answer has to be node's. Measured as
//! raw bits, this machine's `libm` disagrees with node on 62 of 225 values for
//! the functions that were missing, and on `cos`, `exp` and `log10` for three
//! that were already shipping through `llvm.*`. So those go to `ts_math_*`,
//! which is the fdlibm V8 itself compiles, and over 8400 values every one of
//! them is bit-identical to node. `runtime/vendor/NOTICE` has the measurement.
//!
//! `min`, `max` and `pow` are `Custom` because node does not compute them by
//! calling anything: `Math.pow(x, 2)` is lowered to `x * x`, which answers
//! differently from `pow(x, 2.0)`, and `min`/`max` take any number of
//! arguments and have to order the two zeros.

use super::*;

members! {
    "Math" {
        // Exact by definition, so an intrinsic is not an approximation of
        // anything and constant folding cannot move the answer.
        fn floor(Num) -> Num = Lower::Intrinsic("floor");
        fn ceil(Num) -> Num = Lower::Intrinsic("ceil");
        fn trunc(Num) -> Num = Lower::Intrinsic("trunc");
        fn sqrt(Num) -> Num = Lower::Intrinsic("sqrt");
        fn abs(Num) -> Num = Lower::Intrinsic("fabs");

        // Everything with a polynomial behind it, from the source node uses.
        fn sin(Num) -> Num = Lower::Rt("ts_math_sin", &[At(0)]);
        fn cos(Num) -> Num = Lower::Rt("ts_math_cos", &[At(0)]);
        fn tan(Num) -> Num = Lower::Rt("ts_math_tan", &[At(0)]);
        fn asin(Num) -> Num = Lower::Rt("ts_math_asin", &[At(0)]);
        fn acos(Num) -> Num = Lower::Rt("ts_math_acos", &[At(0)]);
        fn atan(Num) -> Num = Lower::Rt("ts_math_atan", &[At(0)]);
        fn atan2(Num, Num) -> Num = Lower::Rt("ts_math_atan2", &[At(0), At(1)]);
        fn sinh(Num) -> Num = Lower::Rt("ts_math_sinh", &[At(0)]);
        fn cosh(Num) -> Num = Lower::Rt("ts_math_cosh", &[At(0)]);
        fn tanh(Num) -> Num = Lower::Rt("ts_math_tanh", &[At(0)]);
        fn asinh(Num) -> Num = Lower::Rt("ts_math_asinh", &[At(0)]);
        fn acosh(Num) -> Num = Lower::Rt("ts_math_acosh", &[At(0)]);
        fn atanh(Num) -> Num = Lower::Rt("ts_math_atanh", &[At(0)]);
        fn cbrt(Num) -> Num = Lower::Rt("ts_math_cbrt", &[At(0)]);
        fn exp(Num) -> Num = Lower::Rt("ts_math_exp", &[At(0)]);
        fn expm1(Num) -> Num = Lower::Rt("ts_math_expm1", &[At(0)]);
        fn log(Num) -> Num = Lower::Rt("ts_math_log", &[At(0)]);
        fn log1p(Num) -> Num = Lower::Rt("ts_math_log1p", &[At(0)]);
        fn log2(Num) -> Num = Lower::Rt("ts_math_log2", &[At(0)]);
        fn log10(Num) -> Num = Lower::Rt("ts_math_log10", &[At(0)]);

        // A cast down and back, and the rounding is the hardware's.
        fn fround(Num) -> Num = Lower::Rt("ts_math_fround", &[At(0)]);
        fn f16round(Num) -> Num = Lower::Rt("ts_math_f16round", &[At(0)]);
        fn clz32(Num) -> Num = Lower::Rt("ts_math_clz32", &[At(0)]);

        // Neither `llvm.round`, which rounds halves away from zero, nor
        // `floor(x + 0.5)`, which is wrong at a negative zero, just below a
        // half, and past 2^52. `runtime/math.c` says what each of those is.
        fn round(Num) -> Num = Lower::Rt("ts_math_round", &[At(0)]);
        // `imul` and `sign` are arithmetic rather than a call.
        fn sign(Num) -> Num = Lower::Custom(crate::build::lower::math::custom);
        fn imul(Num, Num) -> Num = Lower::Custom(crate::build::lower::math::custom);
        fn random() -> Num = Lower::Custom(crate::build::lower::math::custom);

        // Any number of arguments, and the arity decides the answer rather
        // than only the work: `hypot` has one reduction for three arguments
        // and another for four, and V8 branches on the same boundary.
        rest min(Num) -> Num = Lower::Custom(crate::build::lower::math::custom);
        rest max(Num) -> Num = Lower::Custom(crate::build::lower::math::custom);
        rest hypot(Num) -> Num = Lower::Custom(crate::build::lower::math::custom);
        loose pow(Num, Num) -> Num = Lower::Custom(crate::build::lower::math::custom);

        // ES2026, and node has neither yet. `sumPrecise` is the exactly
        // rounded sum, so the order of the arguments cannot move it.
        fn sumPrecise([Num]) -> Num = Lower::Rt("ts_math_sum_precise", &[At(0)]);
    }
}
