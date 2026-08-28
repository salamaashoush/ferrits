//! `Math`.
//!
//! Every implemented member is an LLVM intrinsic over doubles, so it folds at
//! compile time for a constant argument and is one instruction otherwise. The
//! rest are listed rather than omitted, so the surface is one place and a
//! program reaching an unimplemented one is told which.

use super::*;

members! {
    "Math" {
        fn floor(Num) -> Num = Lower::Intrinsic("floor");
        fn ceil(Num) -> Num = Lower::Intrinsic("ceil");
        fn trunc(Num) -> Num = Lower::Intrinsic("trunc");
        fn sqrt(Num) -> Num = Lower::Intrinsic("sqrt");
        fn abs(Num) -> Num = Lower::Intrinsic("fabs");
        fn sin(Num) -> Num = Lower::Intrinsic("sin");
        fn cos(Num) -> Num = Lower::Intrinsic("cos");
        fn exp(Num) -> Num = Lower::Intrinsic("exp");
        fn log(Num) -> Num = Lower::Intrinsic("log");
        fn log10(Num) -> Num = Lower::Intrinsic("log10");
        fn log2(Num) -> Num = Lower::Intrinsic("log2");
        fn pow(Num, Num) -> Num = Lower::Intrinsic("pow");
        fn min(Num, Num) -> Num = Lower::Intrinsic("minnum");
        fn max(Num, Num) -> Num = Lower::Intrinsic("maxnum");

        // Rounding away from zero at .5 is not what `llvm.round` does for
        // negatives, and `imul` and `sign` are arithmetic rather than a call.
        fn round(Num) -> Num = Lower::Custom;
        fn sign(Num) -> Num = Lower::Custom;
        fn imul(Num, Num) -> Num = Lower::Custom;
        fn random() -> Num = Lower::Custom;

        fn tan(Num) -> Num = Lower::Todo;
        fn asin(Num) -> Num = Lower::Todo;
        fn acos(Num) -> Num = Lower::Todo;
        fn atan(Num) -> Num = Lower::Todo;
        fn atan2(Num, Num) -> Num = Lower::Todo;
        fn sinh(Num) -> Num = Lower::Todo;
        fn cosh(Num) -> Num = Lower::Todo;
        fn tanh(Num) -> Num = Lower::Todo;
        fn asinh(Num) -> Num = Lower::Todo;
        fn acosh(Num) -> Num = Lower::Todo;
        fn atanh(Num) -> Num = Lower::Todo;
        fn cbrt(Num) -> Num = Lower::Todo;
        fn hypot(Num, Num) -> Num = Lower::Todo;
        fn expm1(Num) -> Num = Lower::Todo;
        fn log1p(Num) -> Num = Lower::Todo;
        fn fround(Num) -> Num = Lower::Todo;
        fn clz32(Num) -> Num = Lower::Todo;
        // ES2026.
        fn f16round(Num) -> Num = Lower::Todo;
        fn sumPrecise([Num]) -> Num = Lower::Todo;
    }
}
