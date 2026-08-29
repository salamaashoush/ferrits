// The hard half of turning a double into the string JavaScript prints.
//
// ECMAScript's `Number::toString` asks for the shortest decimal that reads
// back as the same double, and then formats it by rules that are entirely
// arithmetic. The formatting is in `text.c` where it has always been; this is
// the digit generation, which is the part with an algorithm behind it.
//
// What was here before was the obvious loop: `snprintf("%.*e")` at rising
// precision until `strtod` of the result compared equal. That is correct and
// it costs about 1050 nanoseconds a number on this machine, because it runs
// the formatter and the parser up to eighteen times each. Measured beside it,
// Ryū answers in 18 and Dragonbox in 7, and the two agree with each other and
// with the loop on every one of 2.6 million values tried, so the only thing
// separating them is speed.
//
// This is the second C++ in the runtime and it is thirty lines of it. The
// library is header-only, allocates nothing, and has no I/O and no state, so
// what it costs the build is a translation unit and nothing else.
#include "vendor/dragonbox/dragonbox.h"

#include <cstdint>

extern "C" {

// The shortest round-trip decimal of a finite, non-zero, positive double, as
// `significand * 10^exponent`. The caller has already dealt with the sign,
// with zero and with what is not a number, because each of those has an answer
// that is not a decimal at all.
void tsi_shortest_digits(double x, uint64_t *significand, int32_t *exponent) {
  auto v = jkj::dragonbox::to_decimal(x);
  *significand = v.significand;
  *exponent = v.exponent;
}
}
