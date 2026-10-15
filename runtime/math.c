// Numeric conversions and array reductions. The fdlibm functions are in math.cpp.
#include "rt.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

static int64_t integer_lower_bound(double value) {
  if (!(value > -9223372036854775808.0)) return INT64_MIN;
  // The midpoint that first rounds to 2^63 is 2^63 - 512, still an i64.
  if (value >= 9223372036854775808.0) return INT64_MAX - 511;
  if (value > -9007199254740992.0 && value <= 9007199254740992.0) {
    return (int64_t)ceil(value);
  }
  uint64_t bits;
  memcpy(&bits, &value, sizeof bits);
  int gap_shift = (int)((bits >> 52) & 2047) - 1075;
  if (value > 0 && (bits & UINT64_C(0xfffffffffffff)) == 0) gap_shift--;
  // At a rounding midpoint, the even significand owns the integer tie.
  int64_t half_gap = INT64_C(1) << (gap_shift - 1);
  return (int64_t)value - half_gap + (int64_t)(bits & 1);
}

int64_t ts_f64_integer_bound(double value, int32_t upper) {
  if (!upper) return integer_lower_bound(value);
  if (!(value >= -9223372036854775808.0)) return INT64_MIN;
  if (value >= 9223372036854775808.0) return INT64_MAX;
  return 1 - integer_lower_bound(-value);
}

double ts_math_hypot2(double a, double b);
double ts_math_hypot3(double a, double b, double c);

// Four arguments or more, which is V8's slow path and a different answer from
// its fast one: a Kahan sum of the squares, normalised by the largest so
// nothing overflows on the way. Fewer than four goes to the two above, so the
// arity that decides which is the same arity V8 branches on.
double ts_math_hypot(TsArray *a) {
  int64_t n = a ? a->len : 0;
  if (n == 0) return 0;
  const char *p = a->data;
  double v0;
  memcpy(&v0, p, sizeof v0);
  if (n == 1) return fabs(v0);
  double v1;
  memcpy(&v1, p + 8, sizeof v1);
  if (n == 2) return ts_math_hypot2(v0, v1);
  double v2;
  memcpy(&v2, p + 16, sizeof v2);
  if (n == 3) return ts_math_hypot3(v0, v1, v2);

  int nan_seen = 0;
  double max = 0;
  for (int64_t i = 0; i < n; i++) {
    double v;
    memcpy(&v, p + i * 8, sizeof v);
    if (isnan(v)) {
      nan_seen = 1;
      continue;
    }
    double m = fabs(v);
    if (m > max) max = m;
  }
  if (isinf(max)) return TS_INF;
  if (nan_seen) return TS_NAN;
  if (max == 0) return 0;

  double sum = 0, comp = 0;
  for (int64_t i = 0; i < n; i++) {
    double v;
    memcpy(&v, p + i * 8, sizeof v);
    // A NaN contributed nothing to `max` and contributes nothing here; the
    // answer for one was already taken above.
    double x = (isnan(v) ? 0.0 : fabs(v)) / max;
    double summand = x * x - comp;
    double next = sum + summand;
    comp = (next - sum) - summand;
    sum = next;
  }
  return sqrt(sum) * max;
}

// `Math.sumPrecise`, which is the exactly rounded sum: the order of the
// arguments cannot move it, which a fold of additions cannot promise.
//
// Shewchuk's partial sums are the usual way and they are not enough here. They
// are exact only while no intermediate overflows, and `[1e308, 1e308, -1e308]`
// overflows on the second value though its answer is an ordinary double. So
// the accumulator is fixed point over the whole exponent range instead: every
// double is an integer times a power of two, and adding one is a shift and an
// add into a wide two's-complement register.
//
// 2098 bits covers 2^-1074 up to 2^1023, and the rest is headroom for the
// carries of as many additions as an array can hold.
//
// There is no engine to be held to here. node has no `Math.sumPrecise` and
// bun's is not exactly rounded: checked against rational arithmetic over
// 14748 sums spanning the whole exponent range, this answers the correctly
// rounded double every time and bun differs on 287 of them.
#define TS_SUM_WORDS 36
#define TS_SUM_BIAS 1074

static void sum_add(uint64_t *acc, uint64_t mag, int lsb, int negative) {
  int w = lsb >> 6, s = lsb & 63;
  // A shift by the width is undefined, so the high half is only taken when
  // there is one.
  uint64_t lo = mag << s;
  uint64_t hi = s ? mag >> (64 - s) : 0;
  if (negative) {
    uint64_t borrow = acc[w] < lo;
    acc[w] -= lo;
    for (int i = w + 1; i < TS_SUM_WORDS; i++) {
      // `hi` is at most 2^63 and the borrow at most one, so this cannot wrap.
      uint64_t sub = (i == w + 1 ? hi : 0) + borrow;
      uint64_t next = acc[i] < sub;
      acc[i] -= sub;
      borrow = next;
      if (!borrow && i > w) break;
    }
    return;
  }
  uint64_t carry = acc[w] + lo < lo;
  acc[w] += lo;
  for (int i = w + 1; i < TS_SUM_WORDS; i++) {
    uint64_t add = (i == w + 1 ? hi : 0) + carry;
    uint64_t next = acc[i] + add < add;
    acc[i] += add;
    carry = next;
    if (!carry && i > w) break;
  }
}

double ts_math_sum_precise(TsArray *a) {
  int64_t n = a ? a->len : 0;
  const char *p = a ? a->data : NULL;
  uint64_t acc[TS_SUM_WORDS] = {0};
  int saw_pos_inf = 0, saw_neg_inf = 0;

  for (int64_t i = 0; i < n; i++) {
    double x;
    memcpy(&x, p + i * 8, sizeof x);
    if (isnan(x)) return TS_NAN;
    if (isinf(x)) {
      if (x > 0) saw_pos_inf = 1;
      else saw_neg_inf = 1;
      continue;
    }
    if (x == 0) continue;
    uint64_t bits;
    memcpy(&bits, &x, sizeof bits);
    int negative = (int)(bits >> 63);
    int biased = (int)((bits >> 52) & 0x7FF);
    uint64_t mag = bits & 0xFFFFFFFFFFFFFull;
    // A subnormal carries no implicit bit and its exponent is the smallest
    // normal one rather than zero.
    int e2 = biased ? biased - 1075 : -1074;
    if (biased) mag |= 1ull << 52;
    sum_add(acc, mag, e2 + TS_SUM_BIAS, negative);
  }

  // Both infinities is the same answer as `Infinity + -Infinity`.
  if (saw_pos_inf && saw_neg_inf) return TS_NAN;
  if (saw_pos_inf) return TS_INF;
  if (saw_neg_inf) return -TS_INF;

  // A negative total is held as its two's complement, so the sign comes off
  // before the bits are read as a magnitude.
  int negative = (acc[TS_SUM_WORDS - 1] >> 63) != 0;
  if (negative) {
    uint64_t carry = 1;
    for (int i = 0; i < TS_SUM_WORDS; i++) {
      uint64_t v = ~acc[i] + carry;
      carry = carry && v == 0;
      acc[i] = v;
    }
  }

  int hb = -1;
  for (int i = TS_SUM_WORDS - 1; i >= 0; i--) {
    if (acc[i]) {
      hb = i * 64 + 63 - __builtin_clzll(acc[i]);
      break;
    }
  }
  // Nothing was added, or everything cancelled. The standard's identity is
  // negative zero; a sum that cancelled to nothing is positive.
  if (hb < 0) return n == 0 ? -0.0 : 0.0;

  // Round where a double rounds: 53 significant bits, or down to 2^-1074
  // where that is coarser, which is what makes a subnormal exact.
  int shift = hb - 52;
  if (shift < 0) shift = 0;
  uint64_t mant = 0;
  for (int b = 0; b < 53 && shift + b < TS_SUM_WORDS * 64; b++) {
    int idx = shift + b;
    if ((acc[idx >> 6] >> (idx & 63)) & 1) mant |= 1ull << b;
  }
  if (shift > 0) {
    int gi = shift - 1;
    int guard = (int)((acc[gi >> 6] >> (gi & 63)) & 1);
    int sticky = 0;
    for (int b = 0; b < gi && !sticky; b++) {
      if ((acc[b >> 6] >> (b & 63)) & 1) sticky = 1;
    }
    // Ties to even, which is what every other rounding here does.
    if (guard && (sticky || (mant & 1))) mant += 1;
  }
  double out = ldexp((double)mant, shift - TS_SUM_BIAS);
  return negative ? -out : out;
}

// JavaScript breaks half ties upwards; roundeven differs only when it chose
// the lower integer. Keeping its result otherwise preserves negative zero
// and avoids adding a half before rounding away a significant bit.
double ts_math_round(double x) {
  double r = __builtin_roundeven(x);
  return x - r == 0.5 ? r + 1.0 : r;
}

// `Math.random`.
//
// xorshift128+, which is the generator V8 uses, seeded from the operating
// system. The sequence is not node's and cannot be: what a program may rely on
// is the distribution and that two runs differ, and a fixed seed would break
// the second. So this is the one member here with no byte-identical answer to
// be held to.
// Each thread its own sequence, seeded on its first draw: two threads
// stepping one state would race on it.
static _Thread_local uint64_t rng_state[2];
static _Thread_local int rng_ready;

double ts_math_random(void) {
  if (!rng_ready) {
    // Two words from the OS, through whichever name it has for the
    // generator: `core.c` carries the one helper both callers use.
    tsi_random_bytes(rng_state, sizeof rng_state);
    // An all-zero state is a fixed point of the generator, and the odds are
    // negligible rather than zero.
    if (rng_state[0] == 0 && rng_state[1] == 0) rng_state[0] = 0x9E3779B97F4A7C15ull;
    rng_ready = 1;
  }
  uint64_t s1 = rng_state[0];
  const uint64_t s0 = rng_state[1];
  rng_state[0] = s0;
  s1 ^= s1 << 23;
  s1 ^= s1 >> 17;
  s1 ^= s0;
  s1 ^= s0 >> 26;
  rng_state[1] = s1;
  // The top 52 bits become the mantissa of a double in [1, 2), and one is
  // taken off. That is exactly V8's conversion, so the distribution is the
  // same even though the stream is not.
  uint64_t bits = ((rng_state[0] + rng_state[1]) >> 12) | 0x3FF0000000000000ull;
  double d;
  memcpy(&d, &bits, sizeof d);
  return d - 1.0;
}

// `a % b`, which for doubles is `fmod`: a routine of a hundred cycles that
// answers every case, where nearly every `%` a program writes is over two
// whole numbers, `i % 2` and `seconds % 86400`, and the machine's remainder
// answers those in a few. Both operands whole and within a word take that
// path, and a divisor written in the source is then a multiply once this is
// inlined. The sign is the dividend's, as `fmod`'s is, and a zero result
// keeps it too: `-4 % 2` is `-0`. A remainder of two doubles is exact as a
// double, being a multiple of the smaller's unit and below the divisor.
double ts_num_rem(double a, double b) {
  if (fabs(a) < 0x1p63 && fabs(b) < 0x1p63) {
    int64_t x = (int64_t)a, y = (int64_t)b;
    if ((double)x == a && (double)y == b && y != 0) {
      int64_t r = x % y;
      return r ? (double)r : copysign(0.0, a);
    }
  }
  return fmod(a, b);
}

// `Object.is` over two numbers, which is `===` everywhere but the two places
// the specification calls SameValue and StrictEquals apart: NaN is the same
// value as itself and +0 is not the same value as -0. Both are one bit pattern
// test, and neither is expressible as a comparison.
int32_t ts_num_same_value(double a, double b) {
  uint64_t x, y;
  memcpy(&x, &a, sizeof x);
  memcpy(&y, &b, sizeof y);
  return x == y || (a != a && b != b);
}
