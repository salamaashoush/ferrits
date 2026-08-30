// The decimal reader, held against `strtod`.
//
// `tsi_dec_to_double` is Eisel-Lemire: one multiply against a table of the
// truncated powers of five, answering the correctly rounded double without
// going near the C library. Correctly rounded is a claim, and the only honest
// way to make it is to compare with something that is already trusted for
// every corner and for a great many values that are not corners.
//
// `strtod` under the C locale is that. What is compared is the bits, so a
// zero of the wrong sign or a NaN would show up, and the loop below spells the
// digits out rather than printing a double and reading it back: a value that
// only differs in its last bit has to arrive as digits, or the two sides are
// being handed the same rounding rather than being compared.

#include <inttypes.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int tsi_dec_to_double(uint64_t sig, int64_t exp10, int truncated, double *out);

static int fails;
static long long checked;
static long long fellback;

static uint64_t bits_of(double d) {
  uint64_t b;
  memcpy(&b, &d, sizeof b);
  return b;
}

// The same decimal both ways: as digits for `strtod` and as a significand and
// an exponent for the reader.
static void want(uint64_t sig, int64_t exp10) {
  char text[64];
  snprintf(text, sizeof text, "%" PRIu64 "e%" PRId64, sig, exp10);
  double theirs = strtod(text, NULL);
  double mine;
  if (!tsi_dec_to_double(sig, exp10, 0, &mine)) {
    // An exact significand is never refused.
    printf("  %s was refused\n", text);
    fails++;
    return;
  }
  checked++;
  if (bits_of(mine) != bits_of(theirs)) {
    printf("  %s: %.17g (%016" PRIx64 ") against %.17g (%016" PRIx64 ")\n", text, mine,
           bits_of(mine), theirs, bits_of(theirs));
    fails++;
  }
}

// A significand longer than sixty-four bits, which is the case the reader may
// refuse. Where it answers, the answer still has to be `strtod`'s.
static void want_truncated(const char *digits, int64_t exp10) {
  // The first nineteen digits, and whether anything past them was not a zero.
  uint64_t sig = 0;
  int nd = 0;
  int truncated = 0;
  int64_t shift = 0;
  for (const char *p = digits; *p; p++) {
    if (nd < 19) {
      sig = sig * 10 + (uint64_t)(*p - '0');
      if (sig) nd++;
    } else {
      shift++;
      truncated |= *p != '0';
    }
  }
  char text[512];
  snprintf(text, sizeof text, "%se%" PRId64, digits, exp10);
  double theirs = strtod(text, NULL);
  double mine;
  if (!tsi_dec_to_double(sig, exp10 + shift, truncated, &mine)) {
    fellback++;
    return;
  }
  checked++;
  if (bits_of(mine) != bits_of(theirs)) {
    printf("  %s: %.17g against %.17g\n", text, mine, theirs);
    fails++;
  }
}

// A repeatable stream, so a failure here is a failure anyone can reproduce.
static uint64_t seed = 0x9E3779B97F4A7C15ull;
static uint64_t next_rand(void) {
  seed ^= seed << 13;
  seed ^= seed >> 7;
  seed ^= seed << 17;
  return seed;
}

int main(void) {
  // Zero, and the two ends of the format.
  want(0, 0);
  want(1, 0);
  want(1, -400);   // under everything, which is zero
  want(1, 400);    // over everything, which is infinite
  want(1, 308);
  want(1, -308);
  want(5, -324);   // the smallest subnormal
  want(4, -324);   // and the one that rounds to it
  want(2, -324);   // and the one that rounds to zero
  want(17976931348623157ull, 292);   // the largest finite double
  want(17976931348623159ull, 292);   // and the one past it
  want(9007199254740993ull, 0);      // the first integer a double cannot hold
  want(9007199254740992ull, 0);
  want(1000000000000000000ull, 0);
  want(UINT64_C(9999999999999999999), 0);
  // Halfway cases, which is where round-to-even is the whole of the answer.
  want(1, 23);
  want(1, 22);
  want(1, -22);
  want(1, -23);

  // Every exponent, with a handful of significands each.
  for (int64_t e = -340; e <= 308; e++) {
    want(1, e);
    want(9, e);
    want(1234567890123456789ull, e);
    want(9007199254740993ull, e);
  }

  // And a few million values that are nothing in particular.
  for (long long i = 0; i < 2000000; i++) {
    uint64_t sig = next_rand();
    // Every width of significand, because the leading-zero count is what the
    // algorithm normalises by.
    sig >>= (int)(next_rand() % 64);
    int64_t e = (int64_t)(next_rand() % 640) - 330;
    want(sig, e);
  }

  // Significands past nineteen digits, which is the path that may refuse.
  const char *longs[] = {
      "12345678901234567890123456789",
      "99999999999999999999999999999",
      "10000000000000000000000000001",
      "17976931348623157081452742373170435679807056752584499659891747680315726"
      "07800285387605895586327668781715404589535143824642343213268894641827684"
      "675",
      "50000000000000000000000000000000000000001",
      "20000000000000000000000000000000000000000",
      "45035996273704966",
      "450359962737049660000000000000000000000001",
  };
  for (size_t i = 0; i < sizeof longs / sizeof longs[0]; i++) {
    for (int64_t e = -40; e <= 40; e++) want_truncated(longs[i], e);
  }

  if (fails) {
    printf("dec2flt: %d value(s) disagree with strtod\n", fails);
    return 1;
  }
  printf("dec2flt: %lld values agree with strtod, %lld fell back\n", checked, fellback);
  return 0;
}
