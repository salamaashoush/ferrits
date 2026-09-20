#include "../bigint.h"

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures;
static int checked;

static uint64_t bits_of(double value) {
  uint64_t bits;
  memcpy(&bits, &value, sizeof bits);
  return bits;
}

static void check(const uint64_t *words, int nwords) {
  int digits = nwords;
  while (digits > 0 && words[digits - 1] == 0) digits--;
  for (int negative = 0; negative <= 1; negative++) {
    char text[400];
    int at = snprintf(text, sizeof text, "%s0x0", negative ? "-" : "");
    for (int i = digits - 1; i >= 0; i--)
      at += snprintf(text + at, sizeof text - (size_t)at, "%016" PRIx64, words[i]);
    snprintf(text + at, sizeof text - (size_t)at, "p0");
    double expected = strtod(text, NULL);
    if (expected == 0) expected = 0;
    TsBigInt *value = tsi_bigint_from_words(negative, nwords, words);
    double actual = ts_bigint_to_f64(value);
    ts_bigint_drop(value);
    checked++;
    if (bits_of(actual) != bits_of(expected)) {
      if (failures < 8)
        printf("FAIL %s: %a expected %a\n", text, actual, expected);
      failures++;
    }
  }
}

static void increment(uint64_t *words) {
  for (int i = 0; ++words[i] == 0; i++) {}
}

static void decrement(uint64_t *words) {
  for (int i = 0; words[i]-- == 0; i++) {}
}

static void set_bit(uint64_t *words, int bit) {
  words[bit / 64] |= UINT64_C(1) << (bit % 64);
}

static void check_division_normalization(void) {
  const int widths[] = {2, 3, 8, 9, 20};
  const uint32_t quotients[] = {0, 1, UINT32_MAX};
  for (size_t width = 0; width < sizeof widths / sizeof widths[0]; width++) {
    int n = widths[width];
    for (int top = 0; top < 64; top++) {
      uint64_t divisor[20];
      for (int i = 0; i < n - 1; i++)
        divisor[i] = UINT64_C(0x9e3779b97f4a7c15) ^ ((uint64_t)i << 32);
      divisor[n - 1] = UINT64_C(1) << top;
      for (size_t qi = 0; qi < sizeof quotients / sizeof quotients[0]; qi++) {
        uint64_t quotient = quotients[qi];
        for (int ri = 0; ri < 3; ri++) {
          uint64_t remainder[20] = {0};
          if (ri == 1) remainder[0] = 1;
          if (ri == 2) {
            memcpy(remainder, divisor, (size_t)n * sizeof(uint64_t));
            decrement(remainder);
          }
          uint64_t dividend[21] = {0};
          unsigned __int128 carry = 0;
          for (int i = 0; i < n; i++) {
            unsigned __int128 product = (unsigned __int128)divisor[i] * quotient
                                        + remainder[i] + carry;
            dividend[i] = (uint64_t)product;
            carry = product >> 64;
          }
          dividend[n] = (uint64_t)carry;
          for (int signs = 0; signs < 4; signs++) {
            int negative_a = signs & 1;
            int negative_b = (signs >> 1) & 1;
            TsBigInt *a = tsi_bigint_from_words(negative_a, n + 1, dividend);
            TsBigInt *b = tsi_bigint_from_words(negative_b, n, divisor);
            TsBigInt *expected_q = tsi_bigint_from_words(negative_a ^ negative_b, 1, &quotient);
            TsBigInt *expected_r = tsi_bigint_from_words(negative_a, n, remainder);
            TsBigInt *q = ts_bigint_div(a, b);
            TsBigInt *r = ts_bigint_rem(a, b);
            checked++;
            if (ts_bigint_cmp(q, expected_q) != 0 || ts_bigint_cmp(r, expected_r) != 0) {
              if (failures < 8)
                printf("FAIL division normalization: words=%d top=%d quotient=%" PRIu64 " remainder=%d signs=%d\n",
                       n, top, quotient, ri, signs);
              failures++;
            }
            ts_bigint_drop(a);
            ts_bigint_drop(b);
            ts_bigint_drop(expected_q);
            ts_bigint_drop(expected_r);
            ts_bigint_drop(q);
            ts_bigint_drop(r);
          }
        }
      }
    }
  }
}

static void check_division_pair(const uint64_t divisor[2], uint64_t quotient,
                                const uint64_t remainder[2]) {
  uint64_t dividend[3];
  unsigned __int128 carry = 0;
  for (int i = 0; i < 2; i++) {
    unsigned __int128 product = (unsigned __int128)divisor[i] * quotient
                                + remainder[i] + carry;
    dividend[i] = (uint64_t)product;
    carry = product >> 64;
  }
  dividend[2] = (uint64_t)carry;
  for (int signs = 0; signs < 4; signs++) {
    int negative_a = signs & 1;
    int negative_b = (signs >> 1) & 1;
    TsBigInt *a = tsi_bigint_from_words(negative_a, 3, dividend);
    TsBigInt *b = tsi_bigint_from_words(negative_b, 2, divisor);
    TsBigInt *expected_q = tsi_bigint_from_words(negative_a ^ negative_b, 1, &quotient);
    TsBigInt *expected_r = tsi_bigint_from_words(negative_a, 2, remainder);
    TsBigInt *q = ts_bigint_div(a, b);
    TsBigInt *r = ts_bigint_rem(a, b);
    checked++;
    if (ts_bigint_cmp(q, expected_q) != 0 || ts_bigint_cmp(r, expected_r) != 0) {
      if (failures < 8)
        printf("FAIL wide division: divisor=%016" PRIx64 "%016" PRIx64
               " quotient=%" PRIu64 " remainder=%016" PRIx64 "%016" PRIx64 " signs=%d\n",
               divisor[1], divisor[0], quotient, remainder[1], remainder[0], signs);
      failures++;
    }
    ts_bigint_drop(a);
    ts_bigint_drop(b);
    ts_bigint_drop(expected_q);
    ts_bigint_drop(expected_r);
    ts_bigint_drop(q);
    ts_bigint_drop(r);
  }
}

static uint64_t random_word(uint64_t *state) {
  *state ^= *state << 13;
  *state ^= *state >> 7;
  *state ^= *state << 17;
  return *state;
}

static void check_wide_division(void) {
  const uint64_t lows[] = {0, 1, UINT32_MAX, UINT64_C(1) << 32,
                           UINT64_C(1) << 63, UINT64_MAX};
  for (int top = 0; top < 64; top++) {
    for (size_t low = 0; low < sizeof lows / sizeof lows[0]; low++) {
      for (int dense = 0; dense < 2; dense++) {
        uint64_t divisor[2] = {lows[low], UINT64_C(1) << top};
        if (dense) divisor[1] |= divisor[1] - 1;
        uint64_t quotients[] = {0, 1, UINT64_MAX >> top};
        for (size_t qi = 0; qi < sizeof quotients / sizeof quotients[0]; qi++) {
          uint64_t remainder[2] = {0, 0};
          check_division_pair(divisor, quotients[qi], remainder);
          remainder[0] = 1;
          check_division_pair(divisor, quotients[qi], remainder);
          memcpy(remainder, divisor, sizeof remainder);
          decrement(remainder);
          check_division_pair(divisor, quotients[qi], remainder);
        }
      }
    }
  }
  uint64_t state = UINT64_C(0x243f6a8885a308d3);
  for (int sample = 0; sample < 8192; sample++) {
    int top = sample % 64;
    uint64_t divisor[2];
    divisor[0] = random_word(&state);
    divisor[1] = (random_word(&state) >> (63 - top)) | (UINT64_C(1) << top);
    uint64_t quotient = random_word(&state) >> top;
    uint64_t remainder[2];
    remainder[0] = random_word(&state);
    remainder[1] = (random_word(&state) & divisor[1]) >> 1;
    check_division_pair(divisor, quotient, remainder);
  }
}

int main(void) {
  uint64_t words[20] = {0};
  check(words, 0);
  for (int bit = 0; bit <= 1100; bit++) {
    memset(words, 0, sizeof words);
    set_bit(words, bit);
    check(words, 20);
    decrement(words);
    check(words, 20);
    increment(words);
    increment(words);
    check(words, 20);
    if (bit >= 53) {
      decrement(words);
      set_bit(words, bit - 53);
      check(words, 20);
      decrement(words);
      check(words, 20);
      increment(words);
      increment(words);
      check(words, 20);
      decrement(words);
      set_bit(words, bit - 52);
      check(words, 20);
    }
  }
  for (int shift = 10; shift <= 11; shift++) {
    memset(words, 0, sizeof words);
    words[15] = UINT64_MAX << shift;
    check(words, 20);
    decrement(words);
    check(words, 20);
    increment(words);
    increment(words);
    check(words, 20);
  }
  uint64_t state = UINT64_C(0x9e3779b97f4a7c15);
  for (int sample = 0; sample < 4096; sample++) {
    int nwords = sample % 20 + 1;
    for (int i = 0; i < nwords; i++) {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      words[i] = state;
    }
    check(words, nwords);
  }
  check_division_normalization();
  check_wide_division();
  printf("bigint arithmetic: %d checked, %d failures\n", checked, failures);
  return failures != 0;
}
