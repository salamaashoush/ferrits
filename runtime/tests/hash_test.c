// The string hash, held against the copy the compiler keeps.
//
// `crates/ferrits/src/emit.rs::str_hash` computes this for a literal at compile time and
// everything else computes `hash_bytes` at run time. A table cannot have two
// opinions about where a key lives, so the two have to answer the same number
// for the same bytes, and nothing else looks at both.
//
// The vectors below are the answers. `str_hash_agrees_with_the_runtime` in
// `crates/ferrits/src/emit.rs` asserts the same list, so a change to either implementation
// fails one of the two.

#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <math.h>

uint32_t tsi_hash_bytes_for_test(const char *p, int64_t n);
uint32_t tsi_hash_number(double value);

static int fails;

static void want(const char *s, uint32_t expect) {
  uint32_t got = tsi_hash_bytes_for_test(s, (int64_t)strlen(s));
  if (got != expect) {
    printf("  hash(\"%s\") = %u, expected %u\n", s, got, expect);
    fails++;
  }
}

int main(void) {
  // Every length class the hash branches on: nothing, under four, four to
  // seven, eight to sixteen, and past sixteen where it loops.
  want("", 0x00000001u);
  want("a", 0xea58017du);
  want("ab", 0xdd66dd7du);
  want("abc", 0xba9dcc58u);
  want("abcd", 0x0d7c4838u);
  want("abcdefg", 0xc4cd3c5eu);
  want("abcdefgh", 0xf1650c3au);
  want("alpha", 0xeb53db05u);
  want("configPath", 0x5ea64429u);
  want("the quick brown fox jumps over the lazy dog", 0x71faf079u);
  unsigned char buckets[2048] = {0};
  int occupied = 0;
  for (int i = 0; i < 1024; i++) {
    uint32_t bucket = tsi_hash_number((double)i) & 2047;
    if (!buckets[bucket]) occupied++;
    buckets[bucket] = 1;
  }
  if (occupied < 700) {
    printf("numeric hash: 1024 keys occupy only %d of 2048 buckets\n", occupied);
    fails++;
  }
  if (tsi_hash_number(0.0) != tsi_hash_number(-0.0)) fails++;
  uint64_t nan_bits = UINT64_C(0x7ff8000000000042);
  double other_nan;
  memcpy(&other_nan, &nan_bits, sizeof other_nan);
  if (tsi_hash_number((double)NAN) != tsi_hash_number(other_nan)) fails++;
  if (fails) {
    printf("hash: %d vector(s) disagree\n", fails);
    return 1;
  }
  printf("hash: every vector agrees\n");
  return 0;
}
