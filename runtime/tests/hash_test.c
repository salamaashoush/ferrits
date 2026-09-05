// The string hash, held against the copy the compiler keeps.
//
// `crates/tsllvm/src/emit.rs::str_hash` computes this for a literal at compile time and
// everything else computes `hash_bytes` at run time. A table cannot have two
// opinions about where a key lives, so the two have to answer the same number
// for the same bytes, and nothing else looks at both.
//
// The vectors below are the answers. `str_hash_agrees_with_the_runtime` in
// `crates/tsllvm/src/emit.rs` asserts the same list, so a change to either implementation
// fails one of the two.

#include <stdint.h>
#include <stdio.h>
#include <string.h>

uint32_t tsi_hash_bytes_for_test(const char *p, int64_t n);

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
  if (fails) {
    printf("hash: %d vector(s) disagree\n", fails);
    return 1;
  }
  printf("hash: every vector agrees\n");
  return 0;
}
