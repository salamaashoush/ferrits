// What `ieee754.cc` needs from V8, so the file beside it can stay verbatim.
//
// The point of vendoring it is that its answers are node's by construction
// rather than by chasing last-ulp differences, so the copy is not edited. Six
// names is the whole of what it reaches for outside itself.
#ifndef TS_FDLIBM_H
#define TS_FDLIBM_H

#include <cmath>
#include <cstdint>
#include <cstring>
#include <limits>
#include <type_traits>

#define V8_INLINE inline
#define V8_WARN_UNUSED_RESULT

namespace v8 {
namespace base {

template <class To, class From>
inline To bit_cast(const From &f) {
  static_assert(sizeof(To) == sizeof(From), "a bit cast may not change the width");
  To t;
  std::memcpy(&t, &f, sizeof t);
  return t;
}

// Division that answers rather than trapping, which is what JavaScript's `/`
// does and what the fdlibm code below assumes.
template <typename T>
inline T Divide(T x, T y) {
  if (y != 0) return x / y;
  if (x == 0 || x != x) return std::numeric_limits<T>::quiet_NaN();
  if ((x >= 0) == (std::signbit(y) == 0)) return std::numeric_limits<T>::infinity();
  return -std::numeric_limits<T>::infinity();
}

// Signed overflow is undefined, so V8 wraps through the unsigned type. fdlibm's
// word arithmetic negates and subtracts values where that can happen.
template <typename T>
inline T NegateWithWraparound(T a) {
  using U = typename std::make_unsigned<T>::type;
  return static_cast<T>(static_cast<U>(0) - static_cast<U>(a));
}

template <typename T>
inline T SubWithWraparound(T a, T b) {
  using U = typename std::make_unsigned<T>::type;
  return static_cast<T>(static_cast<U>(a) - static_cast<U>(b));
}

}  // namespace base
}  // namespace v8

namespace v8 {
namespace base {
namespace ieee754 {
double acos(double x);
double acosh(double x);
double asin(double x);
double asinh(double x);
double atan(double x);
double atan2(double y, double x);
double atanh(double x);
double cbrt(double x);
double cos(double x);
double cosh(double x);
double exp(double x);
double expm1(double x);
double log(double x);
double log1p(double x);
double log2(double x);
double log10(double x);
double sin(double x);
double sinh(double x);
double tan(double x);
double tanh(double x);
// fdlibm's own `pow`, which V8 keeps beside the one `Math.pow` uses and which
// Chrome's Web Audio computes automation curves with.
namespace legacy {
double pow(double x, double y);
}  // namespace legacy
}  // namespace ieee754
}  // namespace base
}  // namespace v8

#endif
