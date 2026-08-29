// Decoding bytes as UTF-8, which is what reading a file with an encoding is.
//
// These cases are node's answers, taken from it rather than from the standard:
// each was run through `Buffer.from(bytes).toString("utf8")` and the code units
// it produced are what is asserted here. bun agrees with node on every one of
// them, and so does this.
//
// The rule they pin is the one that is easy to get wrong and impossible to
// notice: a broken sequence becomes one U+FFFD per *maximal subpart*, not one
// per byte and not one per sequence. `c3 62` consumes only the `c3`, so the
// `62` survives; `c0 af` is two replacements because `c0` is never a lead and
// `af` is then a stray continuation; `ed a0 80` is three, because a surrogate
// cannot be spelled and each byte after the rejected lead is stray in turn.
//
// Getting the lead-byte ranges wrong is what this catches. Written with
// `c <= 0xEF` where `c >= 0xEE && c <= 0xEF` was meant, every stray
// continuation byte is read as a three-byte lead and four of these cases come
// out short.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int64_t tsi_utf8_measure(const char *data, size_t n);
char *tsi_utf8_repair(const char *data, size_t n, size_t *out_n, int64_t *u16);
void tsi_big_free(void *p, size_t n);

static int failures;

// What the bytes decode to, as the UTF-16 length and the resulting UTF-8.
static void check(const char *name, const unsigned char *in, size_t n,
                  int64_t want_u16, const char *want_bytes) {
  int64_t u16 = tsi_utf8_measure((const char *)in, n);
  const char *got = (const char *)in;
  size_t got_n = n;
  char *fixed = NULL;
  if (u16 < 0) {
    size_t fixed_n = 0;
    int64_t fixed_u = 0;
    fixed = tsi_utf8_repair((const char *)in, n, &fixed_n, &fixed_u);
    if (!fixed) {
      printf("FAIL  %s: out of memory\n", name);
      failures++;
      return;
    }
    got = fixed;
    got_n = fixed_n;
    u16 = fixed_u;
  }
  size_t want_n = strlen(want_bytes);
  int ok = u16 == want_u16 && got_n == want_n && !memcmp(got, want_bytes, want_n);
  if (!ok) {
    printf("FAIL  %s: u16 %lld want %lld, %zu bytes want %zu\n", name,
           (long long)u16, (long long)want_u16, got_n, want_n);
    failures++;
  }
  if (fixed) tsi_big_free(fixed, got_n + 1);
}

#define R "\xEF\xBF\xBD"  // U+FFFD

int main(void) {
  // Valid, and the fast path: nothing is rebuilt and the length is the byte
  // count.
  check("ascii", (const unsigned char *)"hello", 5, 5, "hello");
  check("two byte", (const unsigned char *)"a\xC3\xA9" "b", 4, 3, "a\xC3\xA9" "b");
  check("three byte", (const unsigned char *)"a\xE4\xB8\xAD" "b", 5, 3,
        "a\xE4\xB8\xAD" "b");
  // Outside the basic plane is two UTF-16 code units for one code point, which
  // is the whole reason the length is counted rather than measured in bytes.
  check("four byte", (const unsigned char *)"a\xF0\x9F\x98\x80" "b", 6, 4,
        "a\xF0\x9F\x98\x80" "b");
  // A byte order mark is a code point like any other here: node keeps it.
  check("bom", (const unsigned char *)"\xEF\xBB\xBF" "a", 4, 2, "\xEF\xBB\xBF" "a");
  check("empty", (const unsigned char *)"", 0, 0, "");
  // Thirty two bytes and more take the wide ASCII loop, and a non-ASCII byte
  // after it has to be picked up by the narrow one rather than skipped.
  check("wide then not", (const unsigned char *)
        "0123456789abcdefghijklmnopqrstuv\xC3\xA9", 34, 33,
        "0123456789abcdefghijklmnopqrstuv\xC3\xA9");

  // Broken, and each one is a rule.
  check("lone ff", (const unsigned char *)"a\xFF" "b", 3, 3, "a" R "b");
  check("two bad", (const unsigned char *)"a\xFF\xFE" "b", 4, 4, "a" R R "b");
  // Only the lead is consumed, so the byte that failed the test survives.
  check("truncated two", (const unsigned char *)"a\xC3" "b", 3, 3, "a" R "b");
  check("truncated three", (const unsigned char *)"a\xE4\xB8" "b", 4, 3, "a" R "b");
  check("truncated at end", (const unsigned char *)"a\xE4\xB8", 3, 2, "a" R);
  check("lead alone at end", (const unsigned char *)"a\xC2", 2, 2, "a" R);
  // `c0` is an overlong lead and never valid, so `af` is left as a stray.
  check("overlong", (const unsigned char *)"a\xC0\xAF" "b", 4, 4, "a" R R "b");
  // A surrogate cannot be spelled: `ed` demands 80..9F.
  check("surrogate", (const unsigned char *)"a\xED\xA0\x80" "b", 5, 5, "a" R R R "b");
  // `e0` demands A0..BF, which is what rejects the overlong three-byte forms.
  check("overlong three", (const unsigned char *)"a\xE0\x80\x80" "b", 5, 5,
        "a" R R R "b");
  // Nothing above U+10FFFF: `f5` and up are never leads.
  check("above max", (const unsigned char *)"a\xF5\x80\x80\x80" "b", 6, 6,
        "a" R R R R "b");
  // `f4` demands 80..8F for the same reason.
  check("f4 too high", (const unsigned char *)"a\xF4\x90\x80\x80" "b", 6, 6,
        "a" R R R R "b");

  if (failures) {
    printf("utf8: %d case(s) failed\n", failures);
    return 1;
  }
  printf("ok    utf8 decode matches node on 18 cases\n");
  return 0;
}
