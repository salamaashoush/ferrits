// `bigint`. `bigint.h` has the representation and why it is that one.
#include "bigint.h"

#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// ------------------------------------------------------------ magnitudes
//
// A magnitude is `n` limbs of 32 bits, little-endian, with no leading zero.
// Arithmetic works on magnitudes; signs are applied when results are packed.

// The header comes from the bump allocator's size classes, as a string's
// does: a value made and dropped per operation is a pop and a push there,
// where `malloc` and `free` were a third of `benchmarks/micro/bigintdiv.ts`.
static TsBigInt *make(int32_t nlimbs) {
  TsBigInt *b = tsi_bump_k(sizeof(TsBigInt), TS_K_OBJECT);
  b->rc = 1;
  b->kind = TS_OBJ_BIGINT;
  b->sign = 0;
  b->nlimbs = nlimbs;
  b->alloc = nlimbs;
  // Every caller writes each limb it later reads, so the small case needs no
  // zeroing and the header can come from the uninitialised allocator.
  b->limbs = nlimbs <= TS_BIG_INLINE
                 ? b->small
                 : tsi_xalloc_k((size_t)nlimbs * sizeof(uint32_t), TS_K_MISC);
  return b;
}

// Drops the leading zeros a computed magnitude may carry, and makes a value
// with none of them zero. One representation per value is what lets a
// comparison stop at the lengths.
static void trim(TsBigInt *b) {
  while (b->nlimbs > 0 && b->limbs[b->nlimbs - 1] == 0) b->nlimbs--;
  if (b->nlimbs == 0) b->sign = 0;
}

// ------------------------------------------------------------ inline
//
// A value that fits sixty-two bits is not on the heap at all. It is the word
// `(v << 1) | 1`, which no pointer to a heap value is, every allocation being
// eight-byte aligned; `ts_bigint_dup` and `ts_bigint_drop` see the low bit
// and do nothing, and every operation begins by asking. Two such values are
// added, multiplied and compared in the machine's own 128-bit arithmetic, and
// only an answer past sixty-two bits takes the limbs. That is what JSC's
// `Int128` and temporal_rs's `i128` are for their engines, done once here for
// every `bigint` a program holds: an epoch in nanoseconds is sixty-one bits,
// and `benchmarks/micro/temporal.ts` was a fifth allocation, carry walks and
// frees for values that fit a register.
//
// The one word is also the one representation a small value has, because
// `from_mag` packs every computed answer that fits: a `Map` keyed by one
// compares the words, and `5n + 5n` has to be the word `10n` is.
//
// Sixty-two rather than sixty-three so that a sum, a difference or a shift
// by one of two inline values fits an `int64_t` before it is tested, and so
// that the low-bit tag leaves the value its sign.
//
// Two fewer than the pointer has, because the word is the pointer: sixty-two
// where a pointer is eight bytes, thirty where it is four. A value past that
// takes the limbs, and every rule below is written against the width rather
// than the number.
#define TS_BIG_INLINE_BITS ((int)sizeof(void *) * 8 - 2)
#define TS_BIG_INLINE_MAX (((int64_t)1 << TS_BIG_INLINE_BITS) - 1)
#define TS_BIG_INLINE_MIN (-((int64_t)1 << TS_BIG_INLINE_BITS))

static inline int is_inline(const TsBigInt *b) { return ((uintptr_t)b & 1u) != 0; }

// An arithmetic shift of the signed word, so the sign survives whatever the
// width; through `uintptr_t` a negative value on a four-byte pointer lost
// its top half.
static inline int64_t inline_value(const TsBigInt *b) {
  return (int64_t)((intptr_t)b >> 1);
}

static inline TsBigInt *make_inline(int64_t v) {
  return (TsBigInt *)(uintptr_t)(((uintptr_t)(intptr_t)v << 1) | 1u);
}

static inline int fits_inline(__int128 v) {
  return v >= TS_BIG_INLINE_MIN && v <= TS_BIG_INLINE_MAX;
}

// A heap value in the form the arithmetic below reads, whichever form it
// arrived in: an inline word is spelled into `tmp`, whose limbs are its own,
// and a heap value is itself. `tmp` lives in the caller's frame, so nothing
// that reads it may keep it.
static const TsBigInt *unpack_const(const TsBigInt *b, TsBigInt *tmp) {
  if (!is_inline(b)) return b;
  int64_t v = inline_value(b);
  uint64_t u = v < 0 ? 0u - (uint64_t)v : (uint64_t)v;
  tmp->rc = 1;
  tmp->kind = TS_OBJ_BIGINT;
  tmp->sign = v == 0 ? 0 : (v < 0 ? -1 : 1);
  tmp->small[0] = (uint32_t)u;
  tmp->small[1] = (uint32_t)(u >> 32);
  tmp->nlimbs = u >> 32 ? 2 : (u ? 1 : 0);
  tmp->alloc = 2;
  tmp->limbs = tmp->small;
  return tmp;
}

static TsBigInt *unpack(TsBigInt *b, TsBigInt *tmp) {
  if (!is_inline(b)) return b;
  unpack_const(b, tmp);
  return tmp;
}

static TsBigInt *from_u128_mag(unsigned __int128 v);
static TsBigInt *from_mag(TsBigInt *m, int32_t sign);

static TsBigInt *from_u128(unsigned __int128 mag, int32_t sign) {
  if (mag <= (unsigned __int128)TS_BIG_INLINE_MAX + (sign < 0)) {
    int64_t value = (int64_t)mag;
    return make_inline(sign < 0 ? -value : value);
  }
  TsBigInt *r = from_u128_mag(mag);
  r->sign = sign;
  return r;
}

// A 128-bit answer as a value: the word where it fits, the limbs where not.
static TsBigInt *from_i128(__int128 v) {
  if (fits_inline(v)) return make_inline((int64_t)v);
  int32_t sign = v < 0 ? -1 : 1;
  unsigned __int128 mag = v < 0 ? (unsigned __int128)0 - (unsigned __int128)v : (unsigned __int128)v;
  TsBigInt *r = from_u128_mag(mag);
  r->sign = sign;
  return r;
}

// A value on the heap whatever form it arrived in, owned by the caller: a
// sum holds its members by pointer with the tag in the low bits, which is
// where the word keeps its own, so a `bigint` entering one is spelled out
// first. A heap value is the reference handed in.
TsBigInt *ts_bigint_heap(TsBigInt *b) {
  if (!is_inline(b)) return b;
  TsBigInt tmp;
  unpack(b, &tmp);
  TsBigInt *r = make(tmp.nlimbs);
  if (tmp.nlimbs) memcpy(r->limbs, tmp.limbs, (size_t)tmp.nlimbs * sizeof(uint32_t));
  r->sign = tmp.sign;
  return r;
}

// Marked shared for another thread, which a word needs no mark for: there is
// no count to make negative, and the word is its own copy.
void ts_share_bigint(TsBigInt *b) {
  if (!b || is_inline(b)) return;
  tsi_rc_share(&b->rc);
}

// Counted through the shared pair rather than by a plain increment, which a
// string already is and for the same reason: a bigint is immutable, so a
// `postMessage` shares one rather than copying it, and a shared count is
// negative. A plain `b->rc++` on one of those counts the wrong way, and the
// `rc < 0` guard below it called the second thread's reference a bug.
void ts_bigint_dup(TsBigInt *b) {
  if (!b || is_inline(b)) return;
  int32_t n = tsi_rc_read(&b->rc);
  if (n == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (b->kind != TS_OBJ_BIGINT)
    rc_fail("dup of a bigint with a corrupt kind, probably already freed", b);
#endif
  tsi_rc_dup_read(&b->rc, n);
}

void ts_bigint_drop(TsBigInt *b) {
  if (!b || is_inline(b)) return;
  int32_t n = tsi_rc_read(&b->rc);
  if (n == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (b->kind != TS_OBJ_BIGINT)
    rc_fail("drop of a bigint with a corrupt kind, probably already freed", b);
#endif
  if (!tsi_rc_release_read(&b->rc, n)) return;
  if (b->alloc > TS_BIG_INLINE) {
    tsi_stat_release((size_t)b->alloc * sizeof(uint32_t));
    free(b->limbs);
  }
#ifdef TS_RC_CHECK
  memset(b, TS_POISON, sizeof(TsBigInt));
#endif
  tsi_bump_free(b, sizeof(TsBigInt));
}

TS_ELEM_OPS(ts_elem_bigint, TsBigInt, ts_bigint_dup, ts_bigint_drop);

static int mag_cmp(const uint32_t *a, int32_t an, const uint32_t *b, int32_t bn) {
  if (an != bn) return an < bn ? -1 : 1;
  for (int32_t i = an - 1; i >= 0; i--) {
    if (a[i] != b[i]) return a[i] < b[i] ? -1 : 1;
  }
  return 0;
}

// The value where it fits a machine word, which is nearly every one a program
// writes: two limbs is sixty-four bits.
static int mag_u64(const uint32_t *m, int32_t n, uint64_t *out) {
  if (n > 2) return 0;
  uint64_t v = 0;
  if (n > 0) v |= m[0];
  if (n > 1) v |= (uint64_t)m[1] << 32;
  *out = v;
  return 1;
}

static TsBigInt *from_u64_mag(uint64_t v) {
  TsBigInt *b = make(2);
  b->limbs[0] = (uint32_t)v;
  b->limbs[1] = (uint32_t)(v >> 32);
  trim(b);
  return b;
}

static int mag_u128(const uint32_t *m, int32_t n, unsigned __int128 *out) {
  if (n > 4) return 0;
  unsigned __int128 v = 0;
  for (int32_t i = n - 1; i >= 0; i--) v = (v << 32) | m[i];
  *out = v;
  return 1;
}

static TsBigInt *from_u128_mag(unsigned __int128 v) {
  TsBigInt *b = make(4);
  for (int32_t i = 0; i < 4; i++) {
    b->limbs[i] = (uint32_t)v;
    v >>= 32;
  }
  trim(b);
  return b;
}

// Each of the three takes the word-sized case first, which is nearly every
// value a program holds: an epoch in nanoseconds is sixty-one bits, and the
// limb loops below cost `benchmarks/micro/temporal.ts` a fifth of its time
// adding and multiplying two limbs by one.
static TsBigInt *mag_add(const uint32_t *a, int32_t an, const uint32_t *b, int32_t bn,
                        int32_t sign) {
  uint64_t x, y;
  if (mag_u64(a, an, &x) && mag_u64(b, bn, &y)) {
    return from_u128((unsigned __int128)x + y, sign);
  }
  int32_t n = (an > bn ? an : bn) + 1;
  TsBigInt *r = make(n);
  uint64_t carry = 0;
  for (int32_t i = 0; i < n; i++) {
    uint64_t v = carry;
    if (i < an) v += a[i];
    if (i < bn) v += b[i];
    r->limbs[i] = (uint32_t)v;
    carry = v >> 32;
  }
  trim(r);
  return from_mag(r, sign);
}

// `a` must be at least `b`, which every caller checks with `mag_cmp` first.
static TsBigInt *mag_sub(const uint32_t *a, int32_t an, const uint32_t *b, int32_t bn,
                        int32_t sign) {
  uint64_t x, y;
  if (mag_u64(a, an, &x) && mag_u64(b, bn, &y)) return from_u128(x - y, sign);
  TsBigInt *r = make(an);
  int64_t borrow = 0;
  for (int32_t i = 0; i < an; i++) {
    int64_t v = (int64_t)a[i] - borrow - (i < bn ? (int64_t)b[i] : 0);
    if (v < 0) {
      v += (int64_t)1 << 32;
      borrow = 1;
    } else {
      borrow = 0;
    }
    r->limbs[i] = (uint32_t)v;
  }
  trim(r);
  return from_mag(r, sign);
}

static TsBigInt *mag_mul(const uint32_t *a, int32_t an, const uint32_t *b, int32_t bn,
                        int32_t sign) {
  uint64_t x, y;
  if (mag_u64(a, an, &x) && mag_u64(b, bn, &y)) {
    return from_u128((unsigned __int128)x * y, sign);
  }
  if (an == 0 || bn == 0) return make_inline(0);
  TsBigInt *r = make(an + bn);
  memset(r->limbs, 0, (size_t)(an + bn) * sizeof(uint32_t));
  for (int32_t i = 0; i < an; i++) {
    uint64_t carry = 0;
    for (int32_t j = 0; j < bn; j++) {
      uint64_t v = (uint64_t)a[i] * b[j] + r->limbs[i + j] + carry;
      r->limbs[i + j] = (uint32_t)v;
      carry = v >> 32;
    }
    r->limbs[i + bn] = (uint32_t)carry;
  }
  trim(r);
  return from_mag(r, sign);
}

// Division uses machine widths where possible and limbs otherwise.
//
// The first two are worth having separately because they are nearly every
// division a program does: `benchmarks/micro/bigint64.ts` spent 118 of its 163
// milliseconds in the general path, dividing two-limb values by a one-limb one
// three hundred times over per operation.
static void mag_divmod(const uint32_t *a, int32_t an, const uint32_t *b, int32_t bn,
                       int32_t qsign, int32_t rsign, TsBigInt **quot, TsBigInt **rem) {
  // Both in a machine word, which the hardware divides in one instruction.
  // Either half may be left out, `/` wanting no remainder and `%` no
  // quotient, and building one to drop it is an allocation and a free per
  // operation.
  uint64_t x, y;
  if (mag_u64(a, an, &x) && mag_u64(b, bn, &y)) {
    if (quot) *quot = from_u128(x / y, qsign);
    if (rem) *rem = from_u128(x % y, rsign);
    return;
  }
  // A dividend in two words over a divisor in one, which is what a product
  // of two word-sized values reduced by a word-sized modulus is, and the
  // shape `benchmarks/micro/bigintdiv.ts` runs three hundred thousand times.
  // The compiler's own 128-bit division is one `div` where the quotient
  // fits a word, against the general path's normalisation, two estimated
  // digits and their corrections.
  unsigned __int128 wide;
  bool fits_u128 = mag_u128(a, an, &wide);
  if (fits_u128 && mag_u64(b, bn, &y)) {
    unsigned __int128 q = wide / y;
    if (quot) *quot = from_u128(q, qsign);
    if (rem) *rem = from_u128(wide - q * y, rsign);
    return;
  }
#if defined(__x86_64__) && !defined(__arm64ec__)
  unsigned __int128 divisor;
  if (fits_u128 && bn > 2 && mag_u128(b, bn, &divisor)) {
    unsigned leading = (unsigned)__builtin_clzll((uint64_t)(divisor >> 64));
    uint64_t normalized = (uint64_t)(divisor >> (64 - leading));
    uint64_t estimate, unused_remainder;
    // The normalized divisor is >= 2^63, while high(wide >> 1) is < 2^63:
    // divq cannot overflow. The scaled estimate minus one is never too large
    // and needs at most one correction (compiler-builtins' asymmetric division).
    __asm__("divq %[divisor]"
            : "=a"(estimate), "=d"(unused_remainder)
            : [divisor] "r"(normalized), "a"((uint64_t)(wide >> 1)),
              "d"((uint64_t)(wide >> 65))
            : "cc");
    uint64_t q = estimate >> (63 - leading);
    if (q != 0) q--;
    unsigned __int128 r = wide - (unsigned __int128)q * divisor;
    if (r >= divisor) { q++; r -= divisor; }
    if (quot) *quot = from_u128(q, qsign);
    if (rem) *rem = from_u128(r, rsign);
    return;
  }
#endif
  // A divisor of one limb, whatever the dividend: the same digit-by-digit
  // division `ts_bigint_to_str` does against a power of ten, and O(limbs)
  // rather than O(bits times limbs).
  if (bn == 1) {
    TsBigInt *q = quot ? make(an) : NULL;
    uint64_t r = 0;
    for (int32_t i = an - 1; i >= 0; i--) {
      uint64_t cur = r << 32 | a[i];
      if (q) q->limbs[i] = (uint32_t)(cur / b[0]);
      r = cur % b[0];
    }
    if (q) {
      trim(q);
      *quot = from_mag(q, qsign);
    }
    if (rem) *rem = from_u128(r, rsign);
    return;
  }
  if (mag_cmp(a, an, b, bn) < 0) {
    if (quot) *quot = make_inline(0);
    if (rem) {
      TsBigInt *r = make(an);
      memcpy(r->limbs, a, (size_t)an * sizeof(uint32_t));
      trim(r);
      *rem = from_mag(r, rsign);
    }
    return;
  }
  // Knuth's algorithm D, base 2^32: one estimated digit and one
  // multiply-and-subtract per limb of quotient, against the shift-and-subtract
  // loop's one pass per *bit* of dividend. A `% 987654321987654321n` in a
  // three hundred thousand turn loop was 111 milliseconds against node's 14,
  // and a two-limb divisor is all it takes to be here.
  //
  // The divisor is normalised so its top limb has its high bit set, which is
  // what makes the estimate wrong by at most two and the one correction step
  // below enough. `bn` is at least two, the single-limb case having answered
  // above, so `v[n - 2]` is a limb that exists.
  int32_t n = bn;
  int32_t m = an - bn;
  int shift = __builtin_clz(b[n - 1]);
  // Both are written in full before either is read, and a division of a
  // few limbs, which is every division a program's arithmetic makes, keeps
  // them in the frame: with the header they were three allocations and
  // three frees per `%`, a third of `benchmarks/micro/bigintdiv.ts`.
  enum { FRAME_LIMBS = 16 };
  uint32_t uframe[FRAME_LIMBS], vframe[FRAME_LIMBS];
  uint32_t *u = an + 1 <= FRAME_LIMBS ? uframe
              : tsi_bump_k((size_t)(an + 1) * sizeof(uint32_t), TS_K_MISC);
  uint32_t *v = n <= FRAME_LIMBS ? vframe
              : tsi_bump_k((size_t)n * sizeof(uint32_t), TS_K_MISC);
  if (shift == 0) {
    memcpy(u, a, (size_t)an * sizeof(uint32_t));
    u[an] = 0;
    memcpy(v, b, (size_t)n * sizeof(uint32_t));
  } else {
    u[an] = a[an - 1] >> (32 - shift);
    for (int32_t i = an - 1; i > 0; i--) {
      u[i] = (a[i] << shift) | (a[i - 1] >> (32 - shift));
    }
    u[0] = a[0] << shift;
    for (int32_t i = n - 1; i > 0; i--) {
      v[i] = (b[i] << shift) | (b[i - 1] >> (32 - shift));
    }
    v[0] = b[0] << shift;
  }
  // The quotient is built only where it is wanted: `%` wants the remainder
  // alone, and a digit nobody reads is not stored.
  TsBigInt *q = quot ? make(m + 1) : NULL;
  for (int32_t j = m; j >= 0; j--) {
    uint64_t num = ((uint64_t)u[j + n] << 32) | u[j + n - 1];
    uint64_t qhat = num / v[n - 1];
    uint64_t rhat = num % v[n - 1];
    // The estimate is at most two too large after normalisation, and this is
    // what takes those two off. The first test is what keeps the product on
    // the second from overflowing.
    while (qhat > 0xffffffffull
           || qhat * v[n - 2] > ((rhat << 32) | u[j + n - 2])) {
      qhat--;
      rhat += v[n - 1];
      if (rhat > 0xffffffffull) break;
    }
    uint64_t carry = 0;
    int64_t borrow = 0;
    for (int32_t i = 0; i < n; i++) {
      uint64_t p = qhat * v[i] + carry;
      carry = p >> 32;
      int64_t diff = (int64_t)u[i + j] - (int64_t)(uint32_t)p - borrow;
      borrow = diff < 0;
      if (diff < 0) diff += (int64_t)1 << 32;
      u[i + j] = (uint32_t)diff;
    }
    int64_t diff = (int64_t)u[j + n] - (int64_t)carry - borrow;
    int over = diff < 0;
    if (over) diff += (int64_t)1 << 32;
    u[j + n] = (uint32_t)diff;
    if (over) {
      // One too large after all, which is about two divisors in 2^32: put the
      // divisor back and take one off the digit.
      qhat--;
      uint64_t c = 0;
      for (int32_t i = 0; i < n; i++) {
        uint64_t sum = (uint64_t)u[i + j] + v[i] + c;
        u[i + j] = (uint32_t)sum;
        c = sum >> 32;
      }
      u[j + n] = (uint32_t)((uint64_t)u[j + n] + c);
    }
    if (q) q->limbs[j] = (uint32_t)qhat;
  }
  TsBigInt *r = rem ? make(n) : NULL;
  if (r && shift == 0) {
    memcpy(r->limbs, u, (size_t)n * sizeof(uint32_t));
  } else if (r) {
    for (int32_t i = 0; i < n - 1; i++) {
      r->limbs[i] = (u[i] >> shift) | (u[i + 1] << (32 - shift));
    }
    r->limbs[n - 1] = u[n - 1] >> shift;
  }
  if (u != uframe) tsi_bump_free(u, (size_t)(an + 1) * sizeof(uint32_t));
  if (v != vframe) tsi_bump_free(v, (size_t)n * sizeof(uint32_t));
  if (q) {
    trim(q);
    *quot = from_mag(q, qsign);
  }
  if (r) {
    trim(r);
    *rem = from_mag(r, rsign);
  }
}

// The shifts are down with the bitwise operations, and the conversions up here
// need them: a double past an `i64` is a mantissa and an exponent, which is a
// small value shifted left.
static TsBigInt *shl_bits(TsBigInt *a, int64_t bits);

// --------------------------------------------------------------- building

// A computed magnitude as the value it is, which is the word where it fits.
// Every answer leaves through here, so the heap never holds a value the word
// could, and the block a small answer was computed into goes straight back.
static TsBigInt *from_mag(TsBigInt *m, int32_t sign) {
  m->sign = m->nlimbs == 0 ? 0 : sign;
  uint64_t u;
  if (mag_u64(m->limbs, m->nlimbs, &u) && u <= (uint64_t)TS_BIG_INLINE_MAX + (sign < 0)) {
    int64_t v = sign < 0 ? -(int64_t)(u - 1) - 1 : (int64_t)u;
    ts_bigint_drop(m);
    return make_inline(v);
  }
  return m;
}

TsBigInt *ts_bigint_from_i64(int64_t v) {
  if (v >= TS_BIG_INLINE_MIN && v <= TS_BIG_INLINE_MAX) return make_inline(v);
  uint64_t u = v < 0 ? 0u - (uint64_t)v : (uint64_t)v;
  TsBigInt *b = from_u64_mag(u);
  b->sign = v < 0 ? -1 : 1;
  return b;
}

TsBigInt *ts_bigint_from_i128_words(int64_t low, int64_t high) {
  unsigned __int128 bits = (unsigned __int128)(uint64_t)high << 64 | (uint64_t)low;
  return from_u128(high < 0 ? (unsigned __int128)0 - bits : bits, high < 0 ? -1 : 1);
}

// The same bits read the other way, which is what `BigUint64Array` loads and
// what tells `18446744073709551615n` from `-1n`. Signedness is the reader's,
// exactly as it is for every narrower width.
TsBigInt *ts_bigint_from_u64(int64_t v) {
  uint64_t u = (uint64_t)v;
  if (u <= TS_BIG_INLINE_MAX) return make_inline((int64_t)u);
  TsBigInt *b = from_u64_mag(u);
  b->sign = 1;
  return b;
}

// A value from a run of 64-bit words, which is the width Node-API states and
// not the width a magnitude is held at here: one word is two limbs, and the
// sign arrives beside them rather than in them.
TsBigInt *tsi_bigint_from_words(int32_t negative, int64_t nwords,
                                const uint64_t *words) {
  if (nwords <= 0) return ts_bigint_from_i64(0);
  TsBigInt *b = make((int32_t)(nwords * 2));
  for (int64_t i = 0; i < nwords; i++) {
    b->limbs[i * 2] = (uint32_t)words[i];
    b->limbs[i * 2 + 1] = (uint32_t)(words[i] >> 32);
  }
  trim(b);
  return from_mag(b, negative ? -1 : 1);
}

// The same the other way. Node-API's protocol is to ask for the count first
// and the words after, so `out` may be null and the count is answered either
// way.
void tsi_bigint_words(const TsBigInt *b, int32_t *negative, int64_t *nwords,
                      uint64_t *out) {
  TsBigInt tmp;
  b = unpack_const(b, &tmp);
  int64_t n = (b->nlimbs + 1) / 2;
  if (negative) *negative = b->sign < 0;
  if (out) {
    for (int64_t i = 0; i < n; i++) {
      uint64_t lo = b->limbs[i * 2];
      uint64_t hi = i * 2 + 1 < b->nlimbs ? b->limbs[i * 2 + 1] : 0;
      out[i] = lo | (hi << 32);
    }
  }
  if (nwords) *nwords = n;
}

// A single limb on the heap, which the arithmetic below reads the limbs of;
// it never leaves as an answer, so it is not packed.
static TsBigInt *from_u32(uint32_t v) {
  TsBigInt *b = make(1);
  b->limbs[0] = v;
  trim(b);
  b->sign = b->nlimbs == 0 ? 0 : 1;
  return b;
}

static TsBigInt *copy_of(TsBigInt *a) {
  TsBigInt tmp;
  a = unpack(a, &tmp);
  TsBigInt *r = make(a->nlimbs);
  if (a->nlimbs) memcpy(r->limbs, a->limbs, (size_t)a->nlimbs * sizeof(uint32_t));
  r->sign = a->sign;
  return r;
}

// `acc = acc * radix + digit`, in place, on a value sized for the digits it
// will hold. Shared by the two parsers below, which differ in their grammar
// and not in their arithmetic.
static void mul_add_small(TsBigInt *acc, uint32_t radix, uint32_t digit) {
  uint64_t carry = digit;
  for (int32_t k = 0; k < acc->nlimbs; k++) {
    uint64_t x = (uint64_t)acc->limbs[k] * (uint64_t)radix + carry;
    acc->limbs[k] = (uint32_t)x;
    carry = x >> 32;
  }
  if (carry) acc->limbs[acc->nlimbs++] = (uint32_t)carry;
}

// node names the text it could not read, which is what a program printing the
// message sees.
[[noreturn]] static void tsi_bigint_bad(TsString *s) {
  const char *d = ts_str_flatten(s);
  char buf[160];
  int64_t n = s->len < 96 ? s->len : 96;
  snprintf(buf, sizeof buf, "Cannot convert %.*s to a BigInt", (int)n, d);
  tsi_throw_named("SyntaxError", buf);
}

// `BigInt("...")`, which is not the same grammar a literal is written in.
//
// A literal takes `_` separators and no surrounding space; this trims ASCII
// whitespace, answers zero for nothing but space, takes a sign only in front
// of decimal digits and takes `0x`, `0o` and `0b` only without one. Sharing
// `ts_bigint_parse` would have made `BigInt("1_0")` ten where node throws.
TsBigInt *ts_bigint_from_str(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  int64_t i = 0;
  while (i < n && (d[i] == ' ' || d[i] == '\t' || d[i] == '\n' || d[i] == '\r'
                   || d[i] == '\f' || d[i] == '\v')) i++;
  while (n > i && (d[n - 1] == ' ' || d[n - 1] == '\t' || d[n - 1] == '\n'
                   || d[n - 1] == '\r' || d[n - 1] == '\f' || d[n - 1] == '\v')) n--;
  if (i == n) return ts_bigint_from_i64(0);
  int32_t sign = 1;
  int radix = 10;
  if (d[i] == '-' || d[i] == '+') {
    sign = d[i] == '-' ? -1 : 1;
    i++;
  } else if (i + 1 < n && d[i] == '0') {
    char c = d[i + 1];
    if (c == 'x' || c == 'X') { radix = 16; i += 2; }
    else if (c == 'o' || c == 'O') { radix = 8; i += 2; }
    else if (c == 'b' || c == 'B') { radix = 2; i += 2; }
  }
  if (i >= n) tsi_bigint_bad(s);
  // The digits accumulated in a word while they fit one, which is nearly
  // every string a program converts; the limbs from the top otherwise.
  unsigned __int128 word = 0;
  for (int64_t j = i; j < n && word <= (unsigned __int128)TS_BIG_INLINE_MAX; j++) {
    unsigned char c = (unsigned char)d[j];
    int v;
    if (c >= '0' && c <= '9') v = c - '0';
    else if (c >= 'a' && c <= 'f') v = c - 'a' + 10;
    else if (c >= 'A' && c <= 'F') v = c - 'A' + 10;
    else v = 99;
    if (v >= radix) tsi_bigint_bad(s);
    word = word * (unsigned)radix + (unsigned)v;
    if (j + 1 == n && word <= (unsigned __int128)TS_BIG_INLINE_MAX) {
      return make_inline(sign < 0 ? -(int64_t)word : (int64_t)word);
    }
  }
  TsBigInt *acc = make((int32_t)((n - i) / 8 + 2));
  acc->nlimbs = 0;
  for (; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    int v;
    if (c >= '0' && c <= '9') v = c - '0';
    else if (c >= 'a' && c <= 'f') v = c - 'a' + 10;
    else if (c >= 'A' && c <= 'F') v = c - 'A' + 10;
    else v = 99;
    if (v >= radix) {
      ts_bigint_drop(acc);
      tsi_bigint_bad(s);
    }
    mul_add_small(acc, (uint32_t)radix, (uint32_t)v);
  }
  trim(acc);
  return from_mag(acc, sign);
}

TsBigInt *ts_bigint_parse(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  int64_t i = 0;
  int32_t sign = 1;
  if (i < n && (d[i] == '-' || d[i] == '+')) {
    sign = d[i] == '-' ? -1 : 1;
    i++;
  }
  int radix = 10;
  if (i + 1 < n && d[i] == '0') {
    char c = d[i + 1];
    if (c == 'x' || c == 'X') { radix = 16; i += 2; }
    else if (c == 'o' || c == 'O') { radix = 8; i += 2; }
    else if (c == 'b' || c == 'B') { radix = 2; i += 2; }
  }
  if (i >= n) tsi_throw_named("SyntaxError", "Cannot convert to a BigInt");
  // A literal that fits a word is the word, read in one pass; the limbs are
  // for the rest, and a digit that is not one is reported from either.
  unsigned __int128 word = 0;
  for (int64_t j = i; j < n && word <= (unsigned __int128)TS_BIG_INLINE_MAX; j++) {
    unsigned char c = (unsigned char)d[j];
    if (c == '_') continue;
    int v;
    if (c >= '0' && c <= '9') v = c - '0';
    else if (c >= 'a' && c <= 'f') v = c - 'a' + 10;
    else if (c >= 'A' && c <= 'F') v = c - 'A' + 10;
    else v = 99;
    if (v >= radix) tsi_throw_named("SyntaxError", "Cannot convert to a BigInt");
    word = word * (unsigned)radix + (unsigned)v;
    if (j + 1 == n && word <= (unsigned __int128)TS_BIG_INLINE_MAX) {
      return make_inline(sign < 0 ? -(int64_t)word : (int64_t)word);
    }
  }
  // Sized once from the digit count rather than grown a digit at a time. Four
  // bits a digit bounds every radix here, so this is never short, and what it
  // replaced allocated a whole value per digit: a ten-digit literal was ten
  // allocations and ten frees every time it was evaluated.
  TsBigInt *acc = make((int32_t)(n / 8 + 2));
  acc->nlimbs = 0;
  for (; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    // The separator ECMAScript allows in a numeric literal, which reaches
    // here because the digits arrive as the source wrote them.
    if (c == '_') continue;
    int v;
    if (c >= '0' && c <= '9') v = c - '0';
    else if (c >= 'a' && c <= 'f') v = c - 'a' + 10;
    else if (c >= 'A' && c <= 'F') v = c - 'A' + 10;
    else v = 99;
    if (v >= radix) {
      ts_bigint_drop(acc);
      tsi_throw_named("SyntaxError", "Cannot convert to a BigInt");
    }
    mul_add_small(acc, (uint32_t)radix, (uint32_t)v);
  }
  trim(acc);
  return from_mag(acc, sign);
}

TsBigInt *ts_bigint_from_f64(double v) {
  // Only a non-integer is refused. Every finite integral double converts
  // exactly, including the ones past an `i64`, which is why the large case
  // reads the exponent out rather than stopping there: `BigInt(2 ** 64)` is an
  // ordinary thing to write and is exact.
  if (!isfinite(v) || v != trunc(v)) {
    // The number is in the message, which is what node writes and what a
    // program that catches this reads. `tsi_throw_named` copies, so a buffer
    // with automatic storage is what it wants.
    char num[TS_NUM_BUF + 1];
    int64_t k = tsi_num_to_buf(v, num);
    num[k] = 0;
    char msg[TS_NUM_BUF + 96];
    snprintf(msg, sizeof msg,
             "The number %s cannot be converted to a BigInt because it is not an integer", num);
    tsi_throw_named("RangeError", msg);
  }
  if (v >= -9223372036854775808.0 && v < 9223372036854775808.0) {
    return ts_bigint_from_i64((int64_t)v);
  }
  // `v` is `m * 2 ** e` with `m` a 53-bit integer, so the mantissa is an
  // `i64` and the shift is what the exponent says.
  int e = 0;
  double m = frexp(v < 0 ? -v : v, &e);
  // The mantissa is fifty-three bits, which is a word where a word is
  // sixty-two and the limbs where it is thirty: `unpack` answers whichever
  // it was handed, so the shift reads it through what comes back.
  TsBigInt mant;
  TsBigInt *whole = ts_bigint_from_i64((int64_t)ldexp(m, 53));
  TsBigInt *r = shl_bits(unpack(whole, &mant), e - 53);
  ts_bigint_drop(whole);
  r->sign = v < 0 ? -1 : 1;
  return r;
}

// ---------------------------------------------------------------- signed

int32_t ts_bigint_cmp(TsBigInt *a, TsBigInt *b) {
  if (is_inline(a) && is_inline(b)) {
    int64_t x = inline_value(a), y = inline_value(b);
    return x < y ? -1 : (x > y ? 1 : 0);
  }
  TsBigInt ta, tb;
  a = unpack(a, &ta);
  b = unpack(b, &tb);
  if (a->sign != b->sign) return a->sign < b->sign ? -1 : 1;
  int c = mag_cmp(a->limbs, a->nlimbs, b->limbs, b->nlimbs);
  return (int32_t)(a->sign < 0 ? -c : c);
}

// Exact three-way comparison of a bigint `a` against an IEEE-754 double `b`.
// Returns -1 (`a < b`), 0 (`a == b`), 1 (`a > b`), or 2 when `b` is NaN.
int32_t ts_bigint_cmp_f64(TsBigInt *a, double b) {
  if (isnan(b)) return 2;
  if (isinf(b)) return b > 0.0 ? -1 : 1;
  if (is_inline(a)) {
    int64_t x = inline_value(a);
    if (b < -9223372036854775808.0) return 1;
    if (b >= 9223372036854775808.0) return -1;
    double f = floor(b);
    int64_t fi = (int64_t)f;
    if (x < fi) return -1;
    if (x > fi) return 1;
    return b > f ? -1 : 0;
  }
  int b_sign = b == 0.0 ? 0 : (b < 0.0 ? -1 : 1);
  if (a->sign != b_sign) return a->sign < b_sign ? -1 : 1;
  if (a->sign == 0) return 0;
  int32_t s = a->sign;
  double mag = b < 0.0 ? -b : b;
  if (mag < 1.0) return s > 0 ? 1 : -1;
  int e = 0;
  double m = frexp(mag, &e);
  uint32_t top = a->limbs[a->nlimbs - 1];
  int a_bits = (a->nlimbs - 1) * 32 + (32 - __builtin_clz(top));
  if (a_bits < e) return s > 0 ? -1 : 1;
  if (a_bits > e) return s > 0 ? 1 : -1;
  uint64_t b_mant = (uint64_t)ldexp(m, 53);
  int cmp = 0;
  if (e <= 53) {
    uint64_t a_u = a->limbs[0] | (a->nlimbs > 1 ? ((uint64_t)a->limbs[1] << 32) : 0);
    uint64_t a_scaled = a_u << (53 - e);
    cmp = a_scaled < b_mant ? -1 : (a_scaled > b_mant ? 1 : 0);
  } else {
    int shift = e - 53;
    int limb_lo = shift / 32;
    int bit_lo = shift % 32;
    uint64_t a_top = 0;
    if (limb_lo < a->nlimbs) a_top |= (uint64_t)(a->limbs[limb_lo] >> bit_lo);
    if (limb_lo + 1 < a->nlimbs) {
      a_top |= (uint64_t)a->limbs[limb_lo + 1] << (32 - bit_lo);
    }
    if (bit_lo > 11 && limb_lo + 2 < a->nlimbs) {
      a_top |= (uint64_t)a->limbs[limb_lo + 2] << (64 - bit_lo);
    }
    if (a_top < b_mant) {
      cmp = -1;
    } else if (a_top > b_mant) {
      cmp = 1;
    } else {
      int has_low = 0;
      if (bit_lo > 0 && limb_lo < a->nlimbs &&
          (a->limbs[limb_lo] & (((uint32_t)1u << bit_lo) - 1u)) != 0) {
        has_low = 1;
      } else {
        for (int i = 0; i < limb_lo; i++) {
          if (a->limbs[i] != 0) {
            has_low = 1;
            break;
          }
        }
      }
      cmp = has_low ? 1 : 0;
    }
  }
  return s > 0 ? cmp : -cmp;
}

// A value's hash, for a map keyed by a sum that can hold one.
//
// The digits and nothing else, because two bigints of one value are two
// allocations: `10n` and `5n + 5n` hash the same here for the same reason
// `ts_bigint_cmp` calls them equal. A magnitude is trimmed of its leading
// zeros when it is built, so the limbs a value has are the whole of what it is.
uint32_t tsi_bigint_hash(const TsBigInt *b) {
  TsBigInt tmp;
  b = unpack_const(b, &tmp);
  uint32_t h = tsi_hash_bytes((const char *)b->limbs, (int64_t)b->nlimbs * 4);
  h ^= (uint32_t)(b->sign + 1) * 0x9e3779b9u;
  return h ? h : 1;
}

// The one place addition and subtraction meet: `a + b` with unlike signs is a
// magnitude subtraction, and the sign of the answer is the sign of whichever
// magnitude was larger.
static TsBigInt *signed_add(TsBigInt *a, int32_t asign, TsBigInt *b, int32_t bsign) {
  if (asign == 0) return from_mag(copy_of(b), bsign);
  if (bsign == 0) return from_mag(copy_of(a), asign);
  if (asign == bsign) {
    return mag_add(a->limbs, a->nlimbs, b->limbs, b->nlimbs, asign);
  }
  int c = mag_cmp(a->limbs, a->nlimbs, b->limbs, b->nlimbs);
  if (c == 0) return make_inline(0);
  if (c > 0) return mag_sub(a->limbs, a->nlimbs, b->limbs, b->nlimbs, asign);
  return mag_sub(b->limbs, b->nlimbs, a->limbs, a->nlimbs, bsign);
}

// Each operation takes two words in the machine's own arithmetic first,
// which is where nearly every `bigint` a program computes lives; a product of
// two sixty-two bit values is a hundred and twenty-four, so nothing here can
// overflow before `from_i128` asks whether the answer fits a word.
TsBigInt *ts_bigint_add(TsBigInt *a, TsBigInt *b) {
  if (is_inline(a) && is_inline(b)) {
    return from_i128((__int128)inline_value(a) + inline_value(b));
  }
  TsBigInt ta, tb;
  a = unpack(a, &ta);
  b = unpack(b, &tb);
  return signed_add(a, a->sign, b, b->sign);
}

TsBigInt *ts_bigint_sub(TsBigInt *a, TsBigInt *b) {
  if (is_inline(a) && is_inline(b)) {
    return from_i128((__int128)inline_value(a) - inline_value(b));
  }
  TsBigInt ta, tb;
  a = unpack(a, &ta);
  b = unpack(b, &tb);
  return signed_add(a, a->sign, b, -b->sign);
}

TsBigInt *ts_bigint_mul(TsBigInt *a, TsBigInt *b) {
  if (is_inline(a) && is_inline(b)) {
    return from_i128((__int128)inline_value(a) * inline_value(b));
  }
  TsBigInt ta, tb;
  a = unpack(a, &ta);
  b = unpack(b, &tb);
  return mag_mul(a->limbs, a->nlimbs, b->limbs, b->nlimbs, a->sign * b->sign);
}

TsBigInt *ts_bigint_neg(TsBigInt *a) {
  if (is_inline(a)) return from_i128(-(__int128)inline_value(a));
  return from_mag(copy_of(a), -a->sign);
}

// A word divided by a word cannot overflow, the magnitudes being under
// 2^62, and C truncates toward zero as `/` does here.
TsBigInt *ts_bigint_div(TsBigInt *a, TsBigInt *b) {
  if (is_inline(a) && is_inline(b)) {
    int64_t y = inline_value(b);
    if (y == 0) tsi_throw_named("RangeError", "Division by zero");
    // `-2^62 / -1` is the one quotient of two words that is not one.
    return from_i128(inline_value(a) / y);
  }
  TsBigInt ta, tb;
  a = unpack(a, &ta);
  b = unpack(b, &tb);
  if (b->sign == 0) tsi_throw_named("RangeError", "Division by zero");
  TsBigInt *q;
  mag_divmod(a->limbs, a->nlimbs, b->limbs, b->nlimbs, a->sign * b->sign, a->sign, &q, NULL);
  return q;
}

TsBigInt *ts_bigint_rem(TsBigInt *a, TsBigInt *b) {
  if (is_inline(a) && is_inline(b)) {
    int64_t y = inline_value(b);
    if (y == 0) tsi_throw_named("RangeError", "Division by zero");
    return make_inline(inline_value(a) % y);
  }
  TsBigInt ta, tb;
  a = unpack(a, &ta);
  b = unpack(b, &tb);
  if (b->sign == 0) tsi_throw_named("RangeError", "Division by zero");
  TsBigInt *r;
  mag_divmod(a->limbs, a->nlimbs, b->limbs, b->nlimbs, a->sign * b->sign, a->sign, NULL, &r);
  // The remainder takes the sign of the dividend, which is what `%` does for
  // numbers here too and is not what a modulus would do.
  return r;
}

TsBigInt *ts_bigint_pow(TsBigInt *a, TsBigInt *b) {
  TsBigInt tb;
  b = unpack(b, &tb);
  if (b->sign < 0) tsi_throw_named("RangeError", "Exponent must be positive");
  if (b->nlimbs > 1) trap("bigint exponent is too large");
  uint32_t e = b->nlimbs ? b->limbs[0] : 0;
  TsBigInt *acc = from_u32(1);
  TsBigInt ta;
  a = unpack(a, &ta);
  TsBigInt *base = copy_of(a);
  base->sign = a->sign;
  // Square and multiply, so a large exponent is a walk over its bits rather
  // than over its value.
  while (e) {
    if (e & 1u) {
      TsBigInt *next = ts_bigint_mul(acc, base);
      ts_bigint_drop(acc);
      acc = next;
    }
    e >>= 1;
    if (e) {
      TsBigInt *sq = ts_bigint_mul(base, base);
      ts_bigint_drop(base);
      base = sq;
    }
  }
  ts_bigint_drop(base);
  return acc;
}

// ---------------------------------------------------------------- to text

TsString *ts_bigint_to_str(TsBigInt *b) {
  if (is_inline(b)) {
    char digits[24];
    int len = snprintf(digits, sizeof digits, "%lld", (long long)inline_value(b));
    char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
    memcpy(out, digits, (size_t)len + 1);
    return tsi_str_known(out, len, len);
  }
  if (b->sign == 0) return ts_str_new_lit("0");
  // Nine digits at a time, which is the most that fits a `uint32_t` divisor
  // without the intermediate overflowing a `uint64_t`.
  int32_t n = b->nlimbs;
  uint32_t *work = tsi_xalloc_k((size_t)n * sizeof(uint32_t), TS_K_MISC);
  memcpy(work, b->limbs, (size_t)n * sizeof(uint32_t));
  // Ten limbs of 32 bits is about 96 decimal digits, and a limb is at most
  // ten, so this is a safe bound with room for the sign and the terminator.
  int64_t cap = (int64_t)b->nlimbs * 10 + 3;
  char *buf = tsi_bump_k((size_t)cap, TS_K_STR_DATA);
  char *end = buf + cap;
  char *o = end;
  *--o = 0;
  while (n > 0) {
    uint64_t rem = 0;
    for (int32_t i = n - 1; i >= 0; i--) {
      uint64_t cur = rem << 32 | work[i];
      work[i] = (uint32_t)(cur / 1000000000u);
      rem = cur % 1000000000u;
    }
    while (n > 0 && work[n - 1] == 0) n--;
    for (int k = 0; k < 9; k++) {
      // The most significant group stops at its first digit; every other one
      // is padded, or 1000000001 would print as 11.
      if (n == 0 && rem == 0 && k > 0) break;
      *--o = (char)('0' + rem % 10);
      rem /= 10;
    }
  }
  while (*o == '0' && o[1] != 0) o++;
  if (b->sign < 0) *--o = '-';
  tsi_stat_release((size_t)b->nlimbs * sizeof(uint32_t));
  free(work);
  // The digits were written from the end of a buffer sized for the worst
  // case, and a flat string frees exactly `len + 1` bytes at exactly the
  // pointer it holds. Handing over the middle of a larger block would free
  // the wrong address and the wrong size, which is a crash rather than a
  // leak.
  int64_t len = (int64_t)(end - o) - 1;
  char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  memcpy(out, o, (size_t)len);
  out[len] = 0;
  tsi_bump_free(buf, (size_t)cap);
  return tsi_str_known(out, len, len);
}

// The same value in a radix a program named, which is `toString`'s argument.
//
// Ten goes to the pass above, which divides by a billion and writes nine
// digits a turn; every other radix divides by the largest power of it that
// fits a `uint32_t` and writes that many. So the loop is one division per limb
// per group in both, and the only thing the radix decides is how big a group
// is.
TsString *ts_bigint_to_radix(TsBigInt *b, double radix) {
  int r = (int)radix;
  if (radix != (double)r || r < 2 || r > 36) {
    tsi_throw_named("RangeError", "toString() radix argument must be between 2 and 36");
  }
  if (r == 10) return ts_bigint_to_str(b);
  TsBigInt tmp;
  b = unpack(b, &tmp);
  if (b->sign == 0) return ts_str_new_lit("0");
  // The largest power of the radix below 2^32, and how many digits it is.
  uint32_t group = 1;
  int per = 0;
  while ((uint64_t)group * (uint64_t)r < 4294967296u) {
    group *= (uint32_t)r;
    per++;
  }
  int32_t n = b->nlimbs;
  uint32_t *work = tsi_xalloc_k((size_t)n * sizeof(uint32_t), TS_K_MISC);
  memcpy(work, b->limbs, (size_t)n * sizeof(uint32_t));
  // Base two is the widest: 32 characters a limb, plus the sign and the
  // terminator.
  int64_t cap = (int64_t)b->nlimbs * 32 + 3;
  char *buf = tsi_bump_k((size_t)cap, TS_K_STR_DATA);
  char *end = buf + cap;
  char *o = end;
  *--o = 0;
  while (n > 0) {
    uint64_t rem = 0;
    for (int32_t i = n - 1; i >= 0; i--) {
      uint64_t cur = rem << 32 | work[i];
      work[i] = (uint32_t)(cur / group);
      rem = cur % group;
    }
    while (n > 0 && work[n - 1] == 0) n--;
    for (int k = 0; k < per; k++) {
      if (n == 0 && rem == 0 && k > 0) break;
      uint64_t digit = rem % (uint64_t)r;
      *--o = (char)(digit < 10 ? '0' + digit : 'a' + digit - 10);
      rem /= (uint64_t)r;
    }
  }
  while (*o == '0' && o[1] != 0) o++;
  if (b->sign < 0) *--o = '-';
  tsi_stat_release((size_t)b->nlimbs * sizeof(uint32_t));
  free(work);
  int64_t len = (int64_t)(end - o) - 1;
  char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  memcpy(out, o, (size_t)len);
  out[len] = 0;
  tsi_bump_free(buf, (size_t)cap);
  return tsi_str_known(out, len, len);
}

double ts_bigint_to_f64(TsBigInt *b) {
  if (is_inline(b)) return (double)inline_value(b);
  uint64_t word;
  if (mag_u64(b->limbs, b->nlimbs, &word)) {
    double value = (double)word;
    return b->sign < 0 ? -value : value;
  }
  if (b->nlimbs > 32) return b->sign < 0 ? -HUGE_VAL : HUGE_VAL;
  int bits = b->nlimbs * 32 - __builtin_clz(b->limbs[b->nlimbs - 1]);
  int discarded = bits - 53;
  int index = discarded / 32;
  int offset = discarded % 32;
  uint64_t significand = (uint64_t)b->limbs[index] >> offset;
  significand |= (uint64_t)b->limbs[index + 1] << (32 - offset);
  if (offset && index + 2 < b->nlimbs)
    significand |= (uint64_t)b->limbs[index + 2] << (64 - offset);

  // Round once, after retaining every discarded limb in the sticky bit.
  int guard_index = (discarded - 1) / 32;
  uint32_t guard = UINT32_C(1) << ((discarded - 1) % 32);
  if (b->limbs[guard_index] & guard) {
    uint32_t sticky = b->limbs[guard_index] & (guard - 1);
    for (int i = 0; i < guard_index && !sticky; i++) sticky |= b->limbs[i];
    if (sticky || (significand & 1)) significand++;
  }
  if (significand == (UINT64_C(1) << 53)) {
    significand >>= 1;
    bits++;
  }
  uint64_t result = ((uint64_t)(b->sign < 0) << 63)
      | ((uint64_t)(bits + 1022) << 52)
      | (significand & ((UINT64_C(1) << 52) - 1));
  double value;
  memcpy(&value, &result, sizeof value);
  return value;
}

static uint64_t low_u64(TsBigInt *b) {
  if (is_inline(b)) return (uint64_t)inline_value(b);
  uint64_t u = 0;
  if (b->nlimbs > 0) u |= b->limbs[0];
  if (b->nlimbs > 1) u |= (uint64_t)b->limbs[1] << 32;
  return b->sign < 0 ? 0u - u : u;
}

int64_t ts_bigint_to_i64_wrap(TsBigInt *b) {
  return (int64_t)low_u64(b);
}

int64_t ts_bigint_word(TsBigInt *b, int64_t index) {
  if (index == 0) return (int64_t)low_u64(b);
  if (is_inline(b)) return inline_value(b) < 0 ? -1 : 0;
  int64_t at = index * 2;
  uint64_t word = 0;
  if (at < b->nlimbs) word = b->limbs[at];
  if (at + 1 < b->nlimbs) word |= (uint64_t)b->limbs[at + 1] << 32;
  if (b->sign >= 0) return (int64_t)word;
  uint32_t lower = 0;
  for (int64_t i = 0; i < at && i < b->nlimbs; i++) lower |= b->limbs[i];
  return (int64_t)(~word + (lower == 0));
}

// ------------------------------------------------------------- bitwise
//
// Both sides are read as two's complement of unbounded width, so `-1n` is all
// ones and `-1n & 5n` is `5n`. For a negative value, complementing the
// magnitude and adding one carries only through its initial zero limbs.

static uint32_t twos_limb(const TsBigInt *a, int32_t i, uint64_t *carry) {
  uint32_t limb = i < a->nlimbs ? a->limbs[i] : 0;
  uint64_t value = (uint64_t)(limb ^ (a->sign < 0 ? UINT32_MAX : 0)) + *carry;
  *carry = value >> 32;
  return (uint32_t)value;
}

typedef enum { OP_AND, OP_OR, OP_XOR } BitOp;

static TsBigInt *bitwise(TsBigInt *a, TsBigInt *b, BitOp op) {
  int32_t n = (a->nlimbs > b->nlimbs ? a->nlimbs : b->nlimbs) + 1;
  int an = a->sign < 0, bn = b->sign < 0;
  int negative = op == OP_AND ? (an && bn) : op == OP_OR ? (an || bn) : (an != bn);
  if (op == OP_AND) {
    if (!an) n = a->nlimbs;
    if (!bn && b->nlimbs < n) n = b->nlimbs;
  }
  uint32_t small[4];
  TsBigInt *r = n > 4 ? make(n) : NULL;
  uint32_t *out = r ? r->limbs : small;
  uint64_t acarry = (uint64_t)an, bcarry = (uint64_t)bn, carry = (uint64_t)negative;
  for (int32_t i = 0; i < n; i++) {
    uint32_t x = twos_limb(a, i, &acarry), y = twos_limb(b, i, &bcarry);
    uint32_t bits = op == OP_AND ? (x & y) : op == OP_OR ? (x | y) : (x ^ y);
    uint64_t value = (uint64_t)(bits ^ (negative ? UINT32_MAX : 0)) + carry;
    out[i] = (uint32_t)value;
    carry = value >> 32;
  }
  if (!r) {
    unsigned __int128 mag = 0;
    for (int32_t i = n - 1; i >= 0; i--) mag = (mag << 32) | small[i];
    return from_u128(mag, negative ? -1 : 1);
  }
  trim(r);
  return from_mag(r, negative ? -1 : 1);
}

// Two words are two's complement of unbounded width already, their top two
// bits agreeing, and a bitwise operation on two such keeps that, so the
// answer is a word again.
static TsBigInt *bitwise_any(TsBigInt *a, TsBigInt *b, BitOp op) {
  if (is_inline(a) && is_inline(b)) {
    int64_t x = inline_value(a), y = inline_value(b);
    return make_inline(op == OP_AND ? (x & y) : op == OP_OR ? (x | y) : (x ^ y));
  }
  TsBigInt ta, tb;
  return bitwise(unpack(a, &ta), unpack(b, &tb), op);
}

TsBigInt *ts_bigint_and(TsBigInt *a, TsBigInt *b) { return bitwise_any(a, b, OP_AND); }
TsBigInt *ts_bigint_or(TsBigInt *a, TsBigInt *b) { return bitwise_any(a, b, OP_OR); }
TsBigInt *ts_bigint_xor(TsBigInt *a, TsBigInt *b) { return bitwise_any(a, b, OP_XOR); }

TsBigInt *ts_bigint_not(TsBigInt *a) {
  if (is_inline(a)) return make_inline(~inline_value(a));
  // `~x` is `-x - 1` for every integer, which needs none of the machinery
  // above.
  TsBigInt *one = from_u32(1);
  TsBigInt *neg = ts_bigint_neg(a);
  TsBigInt *r = ts_bigint_sub(neg, one);
  ts_bigint_drop(one);
  ts_bigint_drop(neg);
  return r;
}

// Bound allocations made by left shifts. Right shifts never grow the value.
#define TS_SHIFT_MAX 1000000000

static int64_t shift_count(TsBigInt *a, TsBigInt *b, bool left) {
  if (is_inline(b)) {
    int64_t n = inline_value(b);
    if (left ? n <= TS_SHIFT_MAX : n >= -TS_SHIFT_MAX) return n;
  } else {
    uint64_t magnitude = b->nlimbs ? b->limbs[0] : 0;
    if (b->nlimbs == 2) magnitude |= (uint64_t)b->limbs[1] << 32;
    if (b->nlimbs > 2) magnitude = UINT64_MAX;
    if (left != (b->sign >= 0) || magnitude <= TS_SHIFT_MAX) {
      int64_t n = magnitude > INT64_MAX ? INT64_MAX : (int64_t)magnitude;
      return b->sign < 0 ? -n : n;
    }
  }
  if (is_inline(a) ? inline_value(a) == 0 : a->sign == 0) return 0;
  tsi_throw_named("RangeError", "Maximum BigInt size exceeded");
}

static TsBigInt *shl_bits(TsBigInt *a, int64_t bits) {
  if (a->sign == 0) return make(0);
  int32_t limbs = (int32_t)(bits / 32), rest = (int32_t)(bits % 32);
  int32_t n = a->nlimbs + limbs + 1;
  TsBigInt *r = make(n);
  memset(r->limbs, 0, (size_t)n * sizeof(uint32_t));
  for (int32_t i = 0; i < a->nlimbs; i++) {
    uint64_t v = (uint64_t)a->limbs[i] << rest;
    r->limbs[i + limbs] |= (uint32_t)v;
    r->limbs[i + limbs + 1] |= (uint32_t)(v >> 32);
  }
  trim(r);
  return from_mag(r, a->sign);
}

// A negative right shift floors: discarded nonzero bits round its magnitude up.
static TsBigInt *shr_bits(TsBigInt *a, int64_t bits) {
  if (bits / 32 >= a->nlimbs) return make_inline(a->sign < 0 ? -1 : 0);
  int32_t limbs = (int32_t)(bits / 32), rest = (int32_t)(bits % 32);
  int32_t n = a->nlimbs - limbs;
  uint64_t carry = 0;
  if (a->sign < 0) {
    uint32_t discarded = rest ? a->limbs[limbs] & ((1u << rest) - 1) : 0;
    for (int32_t i = 0; i < limbs; i++) discarded |= a->limbs[i];
    carry = discarded != 0;
  }
  int extra = carry && rest == 0;
  for (int32_t i = limbs; extra && i < a->nlimbs; i++) extra = a->limbs[i] == UINT32_MAX;
  uint32_t small[3];
  TsBigInt *r = n <= 2 ? NULL : make(n + extra);
  uint32_t *out = r ? r->limbs : small;
  for (int32_t i = 0; i < n; i++) {
    uint64_t v = a->limbs[i + limbs] >> rest;
    if (rest && i + limbs + 1 < a->nlimbs) {
      v |= (uint64_t)a->limbs[i + limbs + 1] << (32 - rest);
    }
    uint64_t rounded = (uint64_t)(uint32_t)v + carry;
    out[i] = (uint32_t)rounded;
    carry = rounded >> 32;
  }
  if (extra) out[n] = (uint32_t)carry;
  if (!r) {
    unsigned __int128 value = 0;
    for (int32_t i = n + extra - 1; i >= 0; i--) value = (value << 32) | out[i];
    return from_i128(a->sign < 0 ? -(__int128)value : (__int128)value);
  }
  trim(r);
  return from_mag(r, a->sign);
}

// A negative count reverses the direction, which is what the specification
// says for both operators rather than an error.
// A word shifted left by under sixty-four bits fits the 128-bit answer,
// which decides whether it is still a word; right by any count is the
// arithmetic shift, which on a word rounds toward minus infinity as the
// specification asks.
static TsBigInt *shift_word(int64_t v, int64_t n) {
  if (n < 0) return make_inline(v >> (-n < 63 ? -n : 63));
  if (n >= 64) return NULL;
  // Shifted as the unsigned bits, which C allows and a negative value's own
  // shift is not; the answer is under 2^126 either way and reads back as
  // the value it is.
  unsigned __int128 bits = (unsigned __int128)(__int128)v << n;
  return from_i128((__int128)bits);
}

static TsBigInt *shift(TsBigInt *a, TsBigInt *b, bool left) {
  int64_t n = shift_count(a, b, left);
  if (!left) n = -n;
  if (is_inline(a)) {
    TsBigInt *r = shift_word(inline_value(a), n);
    if (r) return r;
  }
  TsBigInt ta;
  a = unpack(a, &ta);
  return n >= 0 ? shl_bits(a, n) : shr_bits(a, -n);
}

TsBigInt *ts_bigint_shl(TsBigInt *a, TsBigInt *b) { return shift(a, b, true); }

TsBigInt *ts_bigint_shr(TsBigInt *a, TsBigInt *b) { return shift(a, b, false); }

// ------------------------------------------------------- fixed width
//
// The only place a `bigint` has a width at all, and what a `BigInt64Array`
// store and a `DataView.setBigInt64` both need.

static TsBigInt *low_bits(TsBigInt *a, int64_t bits) {
  TsBigInt tmp;
  a = unpack(a, &tmp);
  int32_t n = (int32_t)((bits + 31) / 32);
  TsBigInt *r = make(n);
  uint64_t carry = a->sign < 0;
  for (int32_t i = 0; i < n; i++) r->limbs[i] = twos_limb(a, i, &carry);
  int32_t rest = (int32_t)(bits % 32);
  if (rest && n > 0) r->limbs[n - 1] &= (1u << rest) - 1;
  trim(r);
  return from_mag(r, 1);
}

static int64_t bits_arg(double bits) {
  if (!(bits >= 0) || bits != (double)(int64_t)bits || bits > TS_SHIFT_MAX) {
    tsi_throw_named("RangeError", "Invalid value: not (convertible to) a safe integer");
  }
  return (int64_t)bits;
}

TsBigInt *ts_bigint_as_uint_n(double bits, TsBigInt *a) {
  int64_t n = bits_arg(bits);
  if (n == 0) return make_inline(0);
  if (n <= 64) {
    uint64_t u = low_u64(a);
    if (n < 64) u &= ((uint64_t)1 << n) - 1;
    return from_i128((__int128)u);
  }
  return low_bits(a, n);
}

TsBigInt *ts_bigint_as_int_n(double bits, TsBigInt *a) {
  int64_t n = bits_arg(bits);
  if (n == 0) return make_inline(0);
  if (n <= 64) {
    uint64_t u = low_u64(a);
    if (n < 64) u &= ((uint64_t)1 << n) - 1;
    __int128 v = (__int128)u;
    if (u & ((uint64_t)1 << (n - 1))) v -= (__int128)1 << n;
    return from_i128(v);
  }
  TsBigInt *u = low_bits(a, n);
  // Set means negative, and the value is what it is less two to the width.
  int32_t top = (int32_t)((n - 1) / 32);
  int32_t bit = (int32_t)((n - 1) % 32);
  TsBigInt tu;
  TsBigInt *ub = unpack(u, &tu);
  if (top >= ub->nlimbs || !(ub->limbs[top] >> bit & 1u)) return u;
  TsBigInt *one = from_u32(1);
  TsBigInt *scale = shl_bits(one, n);
  TsBigInt *r = ts_bigint_sub(u, scale);
  ts_bigint_drop(one);
  ts_bigint_drop(scale);
  ts_bigint_drop(u);
  return r;
}

// What `console.log` writes, which is the digits and an `n`. `String(10n)` is
// `"10"` and `console.log(10n)` is `10n`, so the two conversions are not the
// same one and this is the one the inspector uses.
TsString *ts_bigint_inspect(TsBigInt *b) {
  TsString *digits = ts_bigint_to_str(b);
  const char *d = ts_str_flatten(digits);
  int64_t n = digits->len;
  char *out = tsi_bump_k((size_t)n + 2, TS_K_STR_DATA);
  memcpy(out, d, (size_t)n);
  out[n] = 'n';
  out[n + 1] = 0;
  ts_str_drop(digits);
  return tsi_str_known(out, n + 1, n + 1);
}

// A literal, parsed once and kept.
//
// The slot makes literal and folded values parse once rather than on every
// evaluation. The value is persistent, so counting it is a pair of no-ops.
TsBigInt *ts_bigint_literal(TsBigInt **slot, TsString *digits) {
  TsBigInt *v = *slot;
  if (v) return v;
  v = ts_bigint_parse(digits);
  if (!is_inline(v)) v->rc = TS_RC_PERSISTENT;
  *slot = v;
  return v;
}
