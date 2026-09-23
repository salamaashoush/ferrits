// `Math`, where the answer has to be node's to the last bit.
//
// Every one of these has a `libm` on the machine already, and using it was a
// divergence: measured over eight thousand values, macOS `libm` disagrees with
// node on 62 of 225 for the functions that were missing, and on `cos`, `exp`
// and `log10` for three that were already shipping. A last-ulp difference is
// still a different program output, which the contract does not allow.
//
// So the source is V8's own, and the argument is the one the URL parser makes
// in `vendor/NOTICE`: what this answers is what node answers by construction,
// rather than by chasing the cases where two `libm`s disagree. Over the same
// eight thousand values every function here is bit-identical to node.
//
// `pow` is not here, because node does not compute it this way: `Math.pow(x, 2)`
// is lowered to `x * x`, which is a different answer from `pow(x, 2.0)` for
// values like 24.000000000000004. `build.rs` does the same reduction.
#include "vendor/fdlibm/fdlibm.h"

#include <cmath>
#include <cstdint>
#include <cstring>

namespace ie = v8::base::ieee754;

extern "C" {

#define TS_MATH1(name)                                     \
  double ts_math_##name(double x) { return ie::name(x); }

TS_MATH1(acos)
TS_MATH1(acosh)
TS_MATH1(asin)
TS_MATH1(asinh)
TS_MATH1(atan)
TS_MATH1(atanh)
TS_MATH1(cbrt)
TS_MATH1(cos)
TS_MATH1(cosh)
TS_MATH1(exp)
TS_MATH1(expm1)
TS_MATH1(log)
TS_MATH1(log1p)
TS_MATH1(log2)
TS_MATH1(log10)
TS_MATH1(sin)
TS_MATH1(sinh)
TS_MATH1(tan)
TS_MATH1(tanh)

#undef TS_MATH1

double ts_math_atan2(double y, double x) { return ie::atan2(y, x); }

// Chrome's Web Audio raises with this `pow` rather than libm's, so an
// exponential ramp here agrees with the page's to the bit.
double tsi_fdlibm_pow(double x, double y) { return ie::legacy::pow(x, y); }

// The nearest float to `x`, back as a double. Two casts, and the rounding is
// the hardware's.
double ts_math_fround(double x) { return (double)(float)x; }

// The same for binary16, which is ES2025's `Math.f16round`. `_Float16` is a
// C23 type and arm64 has the instruction; where the compiler has neither, the
// scaling below rounds through a float, which is exact for every finite half.
double ts_math_f16round(double x) {
  // The same rule `rt.h` keeps for `TS_HAS_FLOAT16`, which this C++ unit
  // does not include: the wasm32 backend rounds the conversion to a float
  // on the way, so it takes the arithmetic below.
#if defined(__FLT16_MAX__) && !defined(__STDC_NO_FLOAT16__) && !defined(__wasm__)
  return (double)(_Float16)x;
#else
  if (!std::isfinite(x) || x == 0) return x;
  double a = std::fabs(x);
  // 65520 is halfway between the largest half, 65504, and the power of two
  // past it, and ties go to even, which is the infinity.
  if (a >= 65520.0) return std::copysign(INFINITY, x);
  // The grid a half sits on: 2^(e-10) above the smallest normal, and the
  // smallest subnormal's own 2^-24 below it. Dividing by a power of two is
  // exact and the quotient is under 2^11, so `nearbyint` under the default
  // rounding is the round-to-nearest-even the standard asks for.
  int e = 0;
  std::frexp(a, &e);
  int exp = e - 1;
  double q = exp >= -14 ? std::ldexp(1.0, exp - 10) : std::ldexp(1.0, -24);
  return std::copysign(std::nearbyint(a / q) * q, x);
#endif
}

// `Math.hypot` for two and three arguments, which is what a program writes.
//
// Not `std::hypot`: V8 does not call it either, and the two disagree. What is
// here is V8's own reduction, scaling by the largest so the squares cannot
// overflow, and for three arguments the compensation term it adds. Copying the
// shape is what makes the answer node's rather than close to it.
double ts_math_hypot2(double a, double b) {
  a = std::fabs(a);
  b = std::fabs(b);
  if (std::isinf(a) || std::isinf(b)) return INFINITY;
  double max = a > b ? a : b;
  if (std::isnan(max)) return (double)NAN;
  if (max == 0) return 0;
  double x = a / max, y = b / max;
  return std::sqrt(x * x + y * y) * max;
}

double ts_math_hypot3(double a, double b, double c) {
  a = std::fabs(a);
  b = std::fabs(b);
  c = std::fabs(c);
  if (std::isinf(a) || std::isinf(b) || std::isinf(c)) return INFINITY;
  double max = a > b ? a : b;
  if (c > max) max = c;
  if (std::isnan(max)) return (double)NAN;
  if (max == 0) return 0;
  double pa = (a / max) * (a / max);
  double pb = (b / max) * (b / max);
  double comp = (pa + pb) - pa - pb;
  double pc = (c / max) * (c / max) - comp;
  return std::sqrt(pa + pb + pc) * max;
}

// `Math.clz32`, over the ToUint32 of the argument.
double ts_math_clz32(double x) {
  if (!std::isfinite(x) || x == 0) return 32;
  double t = std::trunc(x);
  // ToUint32 is modulo 2^32 on the truncated value, which is what a cast
  // through a 64-bit integer gives for everything in range.
  uint32_t u = (uint32_t)(int64_t)std::fmod(t, 4294967296.0);
  if (u == 0) return 32;
  return (double)__builtin_clz(u);
}

}  // extern "C"
