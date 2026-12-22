// Typed arrays.
//
// A typed array is a `TsArray` with `elem_size` set from the width and no
// element operations, so allocation and release are the ordinary ones and only
// the methods live here.
//
// Two of them need to know more than `elem_size` says. `fill` has to convert
// its argument the way a store converts one, and `indexOf` has to read an
// element back as a `number`, and neither `Int8Array` and `Uint8Array` nor the
// three four-byte widths differ in size. That is what the `TsPrim` argument
// carries, and it is a constant at every call site because the width is the
// receiver's type.
#include "arraybuffer.h"
#include "bigint.h"
#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

// The index a method's start or end argument names, clamped the way
// `Array.prototype.slice` clamps: negative counts back from the end, and
// anything past either edge is that edge. In elements, not in bytes.
static int64_t elem_bound(double v, int64_t len) {
  if (!(v == v)) return 0;  // NaN
  double at = v < 0 ? (double)len + v : v;
  if (at < 0) return 0;
  if (at > (double)len) return len;
  return (int64_t)at;
}

// Two to the sixty-fourth, exactly, as the modulus below.
#define TS_TWO64 18446744073709551616.0

int64_t ts_f64_wrap_i64(double x) {
  // The whole of the common case: a value the hardware conversion is exact
  // for. Everything below is what `fptosi` has no defined answer to.
  // Said to be likely, because this is inlined into loops and the `fmod`
  // below is a call: unweighted, the register allocator kept a loop's double
  // accumulator in memory for every turn in case the call happened.
  if (__builtin_expect(x >= -9223372036854775808.0 && x < 9223372036854775808.0, 1)) return (int64_t)x;
  // NaN and both infinities are zero, and this is also what keeps the
  // conversion below from meeting one.
  if (!isfinite(x)) return 0;
  // A double this large is already an integer, so `fmod` against a power of
  // two is exact and the reduction loses nothing. Without it the emitted
  // `fptosi` is poison and the machine answers with its own saturation, which
  // reads back as 0 where node answers 2048.
  double m = fmod(x, TS_TWO64);
  if (m < 0) m += TS_TWO64;
  return (int64_t)(uint64_t)m;
}

// `ToUint8Clamp`: round half to even, then clamp to 0 and 255.
//
// The rounding is `rint` under the default environment, which rounds to
// nearest even and is what the specification asks for, so 2.5 stores 2 while
// 3.5 stores 4. NaN takes the zero through the comparison rather than a case.
static uint8_t clamp_byte(double v) {
  double r = rint(v);
  if (!(r > 0)) return 0;
  if (r > 255) return 255;
  return (uint8_t)r;
}

// One element written the way a store writes it, at the type rather than
// through a truncated word, so the byte order is the machine's own and nothing
// here has to know which that is.
void tsi_prim_store(char *at, TsPrim p, double v) {
  switch (p) {
    case TS_P_I8:
    case TS_P_U8:
    case TS_P_U8B: {
      uint8_t x = (uint8_t)ts_f64_wrap_i64(v);
      memcpy(at, &x, sizeof x);
      return;
    }
    case TS_P_U8C: {
      uint8_t x = clamp_byte(v);
      memcpy(at, &x, sizeof x);
      return;
    }
    case TS_P_I16:
    case TS_P_U16: {
      uint16_t x = (uint16_t)ts_f64_wrap_i64(v);
      memcpy(at, &x, sizeof x);
      return;
    }
    case TS_P_I32:
    case TS_P_U32: {
      uint32_t x = (uint32_t)ts_f64_wrap_i64(v);
      memcpy(at, &x, sizeof x);
      return;
    }
    case TS_P_F16: {
      uint16_t x = tsi_f16_store(v);
      memcpy(at, &x, sizeof x);
      return;
    }
    case TS_P_F32: {
      float x = (float)v;
      memcpy(at, &x, sizeof x);
      return;
    }
    case TS_P_F64: {
      memcpy(at, &v, sizeof v);
      return;
    }
    // The `bigint` pair, which no `number` reaches: a program that could name
    // one is refused by `Prim::built` before it gets here.
    case TS_P_I64:
    case TS_P_U64: {
      int64_t x = ts_f64_wrap_i64(v);
      memcpy(at, &x, sizeof x);
      return;
    }
  }
}

// One element read back as the `number` an index would have answered, which is
// where signedness lives: the same byte is 255 through a `Uint8Array` and -1
// through an `Int8Array`.
double tsi_prim_load(const char *at, TsPrim p) {
  switch (p) {
    case TS_P_I8: {
      int8_t x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case TS_P_U8:
    case TS_P_U8C:
    case TS_P_U8B: {
      uint8_t x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case TS_P_I16: {
      int16_t x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case TS_P_U16: {
      uint16_t x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case TS_P_I32: {
      int32_t x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case TS_P_U32: {
      uint32_t x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case TS_P_F16: {
      uint16_t x;
      memcpy(&x, at, sizeof x);
      return tsi_f16_load(x);
    }
    case TS_P_F32: {
      float x;
      memcpy(&x, at, sizeof x);
      // Written out because `-Wdouble-promotion` is on, and it is on because
      // a promotion nobody asked for is how a `float` computation silently
      // becomes a `double` one. Here it is the conversion the load is for.
      return (double)x;
    }
    case TS_P_F64: {
      double x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case TS_P_I64: {
      int64_t x;
      memcpy(&x, at, sizeof x);
      return (double)x;
    }
    case TS_P_U64: {
      uint64_t x;
      memcpy(&x, at, sizeof x);
      return (double)x;
    }
  }
  return 0;
}

TsArray *ts_bytes_fill(TsArray *a, double v, double from, double to, int64_t width) {
  int64_t s = elem_bound(from, a->len);
  int64_t e = elem_bound(to, a->len);
  TsPrim p = (TsPrim)width;
  if (e > s) {
    int64_t sz = a->elem_size;
    // One element converted once, then repeated. `memset` where the element is
    // a byte, which is the width the encoders and the socket paths fill and
    // the only one where the pattern is the value.
    tsi_prim_store(a->data + s * sz, p, v);
    if (sz == 1) {
      memset(a->data + s, a->data[s], (size_t)(e - s));
    } else {
      for (int64_t i = s + 1; i < e; i++)
        memcpy(a->data + i * sz, a->data + s * sz, (size_t)sz);
    }
  }
  ts_array_dup(a);
  return a;
}

void ts_bytes_set(TsArray *a, TsArray *src, double at) {
  int64_t off = elem_bound(at, a->len);
  int64_t n = src->len;
  if (off + n > a->len) n = a->len - off;
  // `memmove` rather than `memcpy`: the source and the target are the same
  // width here, so once two views can share one buffer they can overlap, and
  // an overlapping `memcpy` is undefined rather than merely wrong.
  if (n > 0) memmove(a->data + off * a->elem_size, src->data, (size_t)(n * a->elem_size));
}

// `set` where the two sides are not the same width, and where the source is a
// `number[]`, which is eight-byte doubles and so `TS_P_F64` by another name.
// The same-width case above is a `memmove`; this one converts each element the
// way a store at the target's width converts, which is what node does.
void ts_bytes_set_wide(TsArray *a, TsArray *src, double at, int32_t dst,
                       int32_t from) {
  int64_t off = elem_bound(at, a->len);
  int64_t n = src ? src->len : 0;
  if (off + n > a->len) n = a->len - off;
  TsPrim d = (TsPrim)dst;
  TsPrim f = (TsPrim)from;
  for (int64_t i = 0; i < n; i++) {
    double v = tsi_prim_load(src->data + i * src->elem_size, f);
    tsi_prim_store(a->data + (off + i) * a->elem_size, d, v);
  }
}

TsArray *ts_bytes_slice(TsArray *a, double from, double to) {
  int64_t s = elem_bound(from, a->len);
  int64_t e = elem_bound(to, a->len);
  int64_t n = e > s ? e - s : 0;
  TsArray *out = ts_array_new(a->elem_size, n, NULL);
  if (n > 0) memcpy(out->data, a->data + s * a->elem_size, (size_t)(n * a->elem_size));
  return out;
}

int64_t ts_bytes_index_of(TsArray *a, double v, double from, int64_t width) {
  int64_t s = elem_bound(from, a->len);
  TsPrim p = (TsPrim)width;
  int64_t sz = a->elem_size;
  // Strict equality, so `NaN` is in no array however many of them it holds,
  // and `-0` matches `0`. `includes` is the other answer to the same question
  // and is why it is not written as this one plus a comparison.
  if (v != v) return -1;
  // A byte is the width every encoder and socket path searches, and `memchr`
  // is what it deserves. A value outside a byte is in no byte array, and
  // without this test `memchr` would find its truncation instead.
  if (sz == 1 && p != TS_P_I8) {
    if (v != (double)(int64_t)v || (int64_t)v < 0 || (int64_t)v > 255) return -1;
    if (s >= a->len) return -1;
    const void *hit = memchr(a->data + s, (int)(int64_t)v, (size_t)(a->len - s));
    return hit ? (int64_t)((const char *)hit - a->data) : -1;
  }
  for (int64_t i = s; i < a->len; i++)
    if (tsi_prim_load(a->data + i * sz, p) == v) return i;
  return -1;
}

int32_t ts_bytes_includes(TsArray *a, double v, double from, int64_t width) {
  // SameValueZero, which differs from `indexOf`'s strict equality in exactly
  // one place: a `Float64Array` holding a `NaN` includes one and does not
  // index one. Node answers `true` and `-1` for the same pair.
  if (v != v) {
    int64_t s = elem_bound(from, a->len);
    TsPrim p = (TsPrim)width;
    for (int64_t i = s; i < a->len; i++) {
      double x = tsi_prim_load(a->data + i * a->elem_size, p);
      if (x != x) return 1;
    }
    return 0;
  }
  return ts_bytes_index_of(a, v, from, width) >= 0;
}

// ------------------------------------------------------------- the rest
//
// Everything below moves elements rather than converting them, which is why
// most of it needs `elem_size` and not the width. The two that do need the
// width are the ones that read an element back as a `number`: sorting compares
// them and joining spells them.

// One element's worth of bytes, which is the widest any of them is. A swap and
// a rotate both need somewhere to put an element while its slot is written.
typedef union TsElemBuf {
  char bytes[8];
  double align;
} TsElemBuf;

TsArray *ts_bytes_copy_within(TsArray *a, double target, double start, double end) {
  int64_t t = elem_bound(target, a->len);
  int64_t s = elem_bound(start, a->len);
  int64_t e = elem_bound(end, a->len);
  int64_t n = e - s;
  if (n > a->len - t) n = a->len - t;
  // The ranges are allowed to overlap and usually do, which is the whole
  // reason this exists rather than a `set` of a `slice`.
  if (n > 0) {
    int64_t sz = a->elem_size;
    memmove(a->data + t * sz, a->data + s * sz, (size_t)(n * sz));
  }
  ts_array_dup(a);
  return a;
}

static void reverse_in_place(TsArray *a) {
  int64_t sz = a->elem_size;
  TsElemBuf tmp;
  for (int64_t i = 0, j = a->len - 1; i < j; i++, j--) {
    memcpy(tmp.bytes, a->data + i * sz, (size_t)sz);
    memcpy(a->data + i * sz, a->data + j * sz, (size_t)sz);
    memcpy(a->data + j * sz, tmp.bytes, (size_t)sz);
  }
}

TsArray *ts_bytes_reverse(TsArray *a) {
  reverse_in_place(a);
  ts_array_dup(a);
  return a;
}

// A copy of the array with the same payload, which `toReversed` and `toSorted`
// both start from and `slice` cannot be reused for: it takes a range and these
// take none.
static TsArray *copy_of(TsArray *a) {
  TsArray *out = ts_array_new(a->elem_size, a->len, NULL);
  if (a->len > 0) memcpy(out->data, a->data, (size_t)(a->len * a->elem_size));
  return out;
}

TsArray *ts_bytes_to_reversed(TsArray *a) {
  TsArray *out = copy_of(a);
  reverse_in_place(out);
  return out;
}

// The default order for a typed array is numeric, which is the one place its
// `sort` differs from an ordinary array's: `[10, 9].sort()` is `[10, 9]` and
// `new Int32Array([10, 9]).sort()` is `[9, 10]`.
//
// NaN sorts last and -0 sorts before +0, neither of which falls out of `<`.
int tsi_cmp_num(const void *x, const void *y) {
  double a, b;
  memcpy(&a, x, sizeof a);
  memcpy(&b, y, sizeof b);
  return tsi_num_order(a, b);
}

// Where a merge stops paying and an insertion sort is faster, which is the
// usual place for it: below this the run fits in a handful of cache lines and
// the comparisons are already predicted.
#define TS_SORT_RUN 32

// The same merge with an order the caller supplies, which is what a comparator
// the program wrote is.
//
// One copy of the loop rather than one per caller: `ord` is an indirect call
// per comparison, which is what a comparator costs anywhere, and the numeric
// sort above keeps the comparison inlined at every step because that is what
// it is for. `runtime/parallel.c` uses this as the leaf of its own sort, with
// an `ord` that reads two elements out of an array and calls the lifted
// comparator with them.
//
// Stable, which the specification requires of both `Array.prototype.sort` and
// `%TypedArray%.prototype.sort`: a merge takes the left run's element where
// the two compare equal, and an insertion sort moves nothing past an equal.
void tsi_sort_f64_by(double *a, double *tmp, int64_t n, TsOrder ord, void *ctx) {
  if (n < 2) return;
  for (int64_t lo = 0; lo < n; lo += TS_SORT_RUN) {
    int64_t hi = lo + TS_SORT_RUN < n ? lo + TS_SORT_RUN : n;
    for (int64_t i = lo + 1; i < hi; i++) {
      double v = a[i];
      int64_t j = i;
      while (j > lo && ord(ctx, a[j - 1], v) > 0) {
        a[j] = a[j - 1];
        j--;
      }
      a[j] = v;
    }
  }
  double *src = a;
  double *dst = tmp;
  for (int64_t w = TS_SORT_RUN; w < n; w *= 2) {
    for (int64_t lo = 0; lo < n; lo += 2 * w) {
      int64_t mid = lo + w < n ? lo + w : n;
      int64_t hi = lo + 2 * w < n ? lo + 2 * w : n;
      int64_t i = lo, j = mid, k = lo;
      while (i < mid && j < hi) {
        dst[k++] = ord(ctx, src[i], src[j]) <= 0 ? src[i++] : src[j++];
      }
      while (i < mid) dst[k++] = src[i++];
      while (j < hi) dst[k++] = src[j++];
    }
    double *t = src;
    src = dst;
    dst = t;
  }
  // An odd number of passes leaves the answer in the scratch.
  if (src != a) memcpy(a, src, (size_t)n * sizeof(double));
}

// The order a closure the program wrote gives, for the two typed-array sorts
// that take one. Only the sign of the answer is read, which is what the
// specification says: a `NaN` is treated as zero.
static int closure_order(void *ctx, double a, double b) {
  TsClosureRef *c = ctx;
  double r = ((double (*)(void *, double, double, int64_t))c->code)(c->env, a, b, 2);
  return r < 0 ? -1 : (r > 0 ? 1 : 0);
}

void tsi_sort_f64(double *a, double *tmp, int64_t n) {
  if (n < 2) return;
  for (int64_t lo = 0; lo < n; lo += TS_SORT_RUN) {
    int64_t hi = lo + TS_SORT_RUN < n ? lo + TS_SORT_RUN : n;
    for (int64_t i = lo + 1; i < hi; i++) {
      double v = a[i];
      int64_t j = i;
      while (j > lo && tsi_num_order(a[j - 1], v) > 0) {
        a[j] = a[j - 1];
        j--;
      }
      a[j] = v;
    }
  }
  double *src = a;
  double *dst = tmp;
  for (int64_t w = TS_SORT_RUN; w < n; w *= 2) {
    for (int64_t lo = 0; lo < n; lo += 2 * w) {
      int64_t mid = lo + w < n ? lo + w : n;
      int64_t hi = lo + 2 * w < n ? lo + 2 * w : n;
      int64_t i = lo, j = mid, k = lo;
      while (i < mid && j < hi) {
        dst[k++] = tsi_num_order(src[i], src[j]) <= 0 ? src[i++] : src[j++];
      }
      while (i < mid) dst[k++] = src[i++];
      while (j < hi) dst[k++] = src[j++];
    }
    double *t = src;
    src = dst;
    dst = t;
  }
  // An odd number of passes leaves the answer in the scratch.
  if (src != a) memcpy(a, src, (size_t)n * sizeof(double));
}

// Every width round-trips exactly through a double: the widest integer here is
// a `Uint32Array`'s and the widest float is already one. So the elements are
// lifted, sorted as numbers, and written back through the same conversion a
// store uses, rather than a comparator per width.
static void sort_in_place(TsArray *a, TsPrim p, void *closure) {
  if (a->len < 2) return;
  size_t bytes = (size_t)a->len * sizeof(double);
  double *tmp = tsi_xalloc_uninit_k(bytes, TS_K_MISC);
  double *scratch = tsi_xalloc_uninit_k(bytes, TS_K_MISC);
  int64_t sz = a->elem_size;
  for (int64_t i = 0; i < a->len; i++) tmp[i] = tsi_prim_load(a->data + i * sz, p);
  if (closure) tsi_sort_f64_by(tmp, scratch, a->len, closure_order, closure);
  else tsi_sort_f64(tmp, scratch, a->len);
  for (int64_t i = 0; i < a->len; i++) tsi_prim_store(a->data + i * sz, p, tmp[i]);
  tsi_stat_release(bytes);
  free(scratch);
  tsi_stat_release(bytes);
  free(tmp);
}

// `closure` null is the numeric order, which is what a typed array's own
// `sort` answers with no comparator and is the one place it differs from an
// ordinary array's: `[10, 9].sort()` is `[10, 9]` and
// `new Int32Array([10, 9]).sort()` is `[9, 10]`.
TsArray *ts_bytes_sort(TsArray *a, int64_t width, void *closure) {
  sort_in_place(a, (TsPrim)width, closure);
  ts_array_dup(a);
  return a;
}

TsArray *ts_bytes_to_sorted(TsArray *a, int64_t width, void *closure) {
  TsArray *out = copy_of(a);
  sort_in_place(out, (TsPrim)width, closure);
  return out;
}

int64_t ts_bytes_last_index_of(TsArray *a, double v, double from, int64_t width) {
  // Strict equality again, so a `NaN` is in no array. The default start is the
  // last element rather than the first, and a negative one counts back from
  // the end the way `indexOf`'s does.
  if (v != v) return -1;
  int64_t s = from >= (double)a->len ? a->len - 1 : elem_bound(from, a->len);
  TsPrim p = (TsPrim)width;
  int64_t sz = a->elem_size;
  for (int64_t i = s; i >= 0; i--)
    if (tsi_prim_load(a->data + i * sz, p) == v) return i;
  return -1;
}

static inline char *put_u8(char *o, uint8_t v) {
  if (v >= 100) {
    uint8_t h = (uint8_t)(v / 100);
    uint8_t r = (uint8_t)(v - h * 100);
    uint8_t t = (uint8_t)(r / 10);
    o[0] = (char)('0' + h);
    o[1] = (char)('0' + t);
    o[2] = (char)('0' + (r - t * 10));
    return o + 3;
  }
  if (v >= 10) {
    uint8_t t = (uint8_t)(v / 10);
    o[0] = (char)('0' + t);
    o[1] = (char)('0' + (v - t * 10));
    return o + 2;
  }
  o[0] = (char)('0' + v);
  return o + 1;
}

static inline char *put_i64(char *o, int64_t v) {
  uint64_t u;
  if (v < 0) {
    *o++ = '-';
    u = (uint64_t)(-(v + 1)) + 1u;
  } else {
    u = (uint64_t)v;
  }
  char tmp[24];
  size_t n = 0;
  do {
    tmp[n++] = (char)('0' + (u % 10u));
    u /= 10u;
  } while (u != 0);
  while (n > 0) *o++ = tmp[--n];
  return o;
}

TsString *ts_bytes_join(TsArray *a, TsString *sep, int64_t width) {
  if (a->len == 0) return ts_str_new_lit("");
  TsPrim p = (TsPrim)width;
  const char *sd = ts_str_flatten(sep);
  const int64_t slen = sep->len;
  const int64_t gaps = a->len - 1;
  if (p == TS_P_U8 || p == TS_P_U8C || p == TS_P_U8B) {
    if (a->len > (INT64_MAX - 1) / (3 + slen + 1)) trap("joined string is too long");
    char *data;
    TsString *s = tsi_str_grow(a->len * (3 + slen) + 1, &data);
    char *o = data;
    const uint8_t *src = (const uint8_t *)a->data;
    if (slen == 1) {
      const char sc = sd[0];
      o = put_u8(o, src[0]);
      for (int64_t i = 1; i < a->len; i++) {
        *o++ = sc;
        o = put_u8(o, src[i]);
      }
    } else {
      for (int64_t i = 0; i < a->len; i++) {
        if (i) o = tsi_copy_small(o, sd, (size_t)slen);
        o = put_u8(o, src[i]);
      }
    }
    *o = 0;
    s->len = o - data;
    s->u16len = s->len - gaps * (slen - sep->u16len);
    return s;
  }
  if (p == TS_P_I8 || p == TS_P_I16 || p == TS_P_U16 || p == TS_P_I32 || p == TS_P_U32) {
    const int64_t max_digits = (p == TS_P_I8) ? 4 : (p == TS_P_I16 || p == TS_P_U16) ? 6 : 11;
    if (a->len > (INT64_MAX - 1) / (max_digits + slen + 1)) trap("joined string is too long");
    char *data;
    TsString *s = tsi_str_grow(a->len * (max_digits + slen) + 1, &data);
    char *o = data;
    const char *src = a->data;
    const int64_t sz = a->elem_size;
    for (int64_t i = 0; i < a->len; i++) {
      if (i) {
        if (slen == 1) *o++ = sd[0];
        else o = tsi_copy_small(o, sd, (size_t)slen);
      }
      int64_t v;
      switch (p) {
        case TS_P_I8:  v = ((const int8_t *)src)[i]; break;
        case TS_P_I16: { int16_t x; memcpy(&x, src + i * sz, sizeof x); v = x; break; }
        case TS_P_U16: { uint16_t x; memcpy(&x, src + i * sz, sizeof x); v = x; break; }
        case TS_P_I32: { int32_t x; memcpy(&x, src + i * sz, sizeof x); v = x; break; }
        default:       { uint32_t x; memcpy(&x, src + i * sz, sizeof x); v = (int64_t)x; break; }
      }
      o = put_i64(o, v);
    }
    *o = 0;
    s->len = o - data;
    s->u16len = s->len - gaps * (slen - sep->u16len);
    return s;
  }
  if (a->len > (INT64_MAX - 1) / (TS_NUM_BUF + slen + 1)) {
    trap("joined string is too long");
  }
  char *data;
  TsString *s = tsi_str_grow(a->len * (TS_NUM_BUF + slen) + 1, &data);
  char *o = data;
  int64_t sz = a->elem_size;
  for (int64_t i = 0; i < a->len; i++) {
    if (i) o = tsi_copy_small(o, sd, (size_t)slen);
    // No holes and no `undefined`, which is the whole difference from an
    // ordinary array's join: every element spells as a number.
    o += tsi_num_to_buf(tsi_prim_load(a->data + i * sz, p), o);
  }
  *o = 0;
  s->len = o - data;
  // Every number is ASCII, so the two lengths can only differ by a separator
  // that is not.
  s->u16len = s->len - gaps * (slen - sep->u16len);
  return s;
}

TsArray *ts_bytes_with(TsArray *a, double index, double value, int64_t width) {
  double at = index < 0 ? (double)a->len + index : index;
  // The one method here that refuses rather than clamps. `with` has to answer
  // an array of the same length, so an index outside it has no answer at all,
  // where `fill` and `slice` both have the empty range.
  if (!(at >= 0) || at >= (double)a->len || at != (double)(int64_t)at) {
    tsi_throw_named("RangeError", "Invalid index");
  }
  TsArray *out = copy_of(a);
  tsi_prim_store(out->data + (int64_t)at * out->elem_size, (TsPrim)width, value);
  return out;
}

// What `filter` needs and an ordinary array does not.
//
// An array grows a slot at a time through `ts_array_push_slot`, which writes
// at the element representation rather than at the payload width and so writes
// eight bytes into a `Float32Array`'s four. A typed array is filled to its
// length instead and cut back to what was kept, which is one pass over the
// elements either way and runs the callback exactly once each.
void ts_bytes_truncate(TsArray *a, int64_t len) {
  if (len >= 0 && len <= a->len) a->len = len;
}

// ------------------------------------------------------- base64 and hex
//
// The ES2026 pairs, which are bytes to text and back and so are not the pair
// `btoa` and `atob` are: those take a string whose code units are octets, and
// `runtime/encoding.c` has them under the Infra standard's forgiving-base64.
// What is shared is the idea and not the code, because neither the input, the
// output, the alphabet nor the error is the same one.

static const char HEX[] = "0123456789abcdef";

// The value of a hex digit and one more, so that zero is "not one of them" and
// the table can be a constant rather than something a constructor fills. A
// table rather than three range tests: the decode asks it twice a byte, and
// both `Buffer.from(s, "hex")` and `Uint8Array.fromHex` ask through here, so
// there is one alphabet rather than two copies of it.
#define H(c, v) [c] = (v) + 1
static const unsigned char HEX_ORD1[256] = {
    H('0', 0),  H('1', 1),  H('2', 2),  H('3', 3),  H('4', 4),  H('5', 5),
    H('6', 6),  H('7', 7),  H('8', 8),  H('9', 9),  H('a', 10), H('b', 11),
    H('c', 12), H('d', 13), H('e', 14), H('f', 15), H('A', 10), H('B', 11),
    H('C', 12), H('D', 13), H('E', 14), H('F', 15),
};
#undef H

int tsi_hex_ord(unsigned char c) { return (int)HEX_ORD1[c] - 1; }

// Over a pointer and a length rather than over an array, so that a `Buffer`'s
// `toString` can name a range of one without copying it out first.
TsString *tsi_hex_of(const char *d, int64_t len) {
  if (len > INT64_MAX / 2) trap("hex string is too long");
  int64_t n = len * 2;
  char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  // Both digits as one sixteen-bit store rather than two byte stores, which is
  // where a third of this went. Little-endian, so the high nibble is the low
  // half of the pair.
  for (int64_t i = 0; i < len; i++) {
    unsigned char c = (unsigned char)d[i];
    uint16_t pair = (uint16_t)((unsigned char)HEX[c >> 4] |
                               (uint16_t)(unsigned char)HEX[c & 15] << 8);
    memcpy(out + i * 2, &pair, 2);
  }
  out[n] = 0;
  return tsi_str_known(out, n, n);
}

TsString *ts_bytes_to_hex(TsArray *a) { return tsi_hex_of(a->data, a->len); }

TsArray *ts_bytes_from_hex(TsString *s) {
  const char *d = ts_str_flatten(s);
  // No whitespace is skipped here, which is where hex differs from base64: an
  // odd length or any character outside the alphabet is a `SyntaxError`.
  if (s->len % 2 != 0) tsi_throw_named("SyntaxError", "String should have an even number of characters");
  TsArray *out = ts_array_new(1, s->len / 2, NULL);
  for (int64_t i = 0; i < s->len; i += 2) {
    int hi = tsi_hex_ord((unsigned char)d[i]);
    int lo = tsi_hex_ord((unsigned char)d[i + 1]);
    if (hi < 0 || lo < 0) {
      ts_array_drop(out);
      tsi_throw_named("SyntaxError", "String contains an invalid character");
    }
    out->data[i / 2] = (char)(hi << 4 | lo);
  }
  return out;
}

static const char B64_STD[] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
static const char B64_URL[] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

// The same split as `tsi_hex_of`, and for the same caller.
TsString *tsi_base64_of(const char *d, int64_t len, int32_t url,
                        int32_t omit_padding) {
  const char *tbl = url ? B64_URL : B64_STD;
  if (len > (INT64_MAX - 4) / 4 * 3) trap("encoded string is too long");
  int64_t whole = len / 3, rest = len % 3;
  // The padded length, and then what the last group gives back when the
  // padding is left off. `base64url` still pads unless it is asked not to,
  // which is the pair of options behaving independently.
  int64_t n = whole * 4 + (rest ? 4 : 0);
  if (omit_padding && rest) n -= 3 - rest;
  char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  char *o = out;
  int64_t i = 0;
  while (i < len) {
    uint32_t v = 0;
    int have = 0;
    for (; have < 3 && i < len; have++, i++) {
      v |= (uint32_t)(unsigned char)d[i] << (16 - 8 * have);
    }
    *o++ = tbl[v >> 18 & 63];
    *o++ = tbl[v >> 12 & 63];
    if (have > 1) {
      *o++ = tbl[v >> 6 & 63];
    } else if (!omit_padding) {
      *o++ = '=';
    }
    if (have > 2) {
      *o++ = tbl[v & 63];
    } else if (!omit_padding) {
      *o++ = '=';
    }
  }
  *o = 0;
  return tsi_str_known(out, n, n);
}

TsString *ts_bytes_to_base64(TsArray *a, int32_t url, int32_t omit_padding) {
  return tsi_base64_of(a->data, a->len, url, omit_padding);
}

static int b64_index(unsigned char c, int url) {
  if (c >= 'A' && c <= 'Z') return c - 'A';
  if (c >= 'a' && c <= 'z') return c - 'a' + 26;
  if (c >= '0' && c <= '9') return c - '0' + 52;
  if (c == (url ? '-' : '+')) return 62;
  if (c == (url ? '_' : '/')) return 63;
  return -1;
}

// ASCII whitespace, which this skips and `fromHex` does not.
static int b64_ws(unsigned char c) {
  return c == 0x09 || c == 0x0A || c == 0x0C || c == 0x0D || c == 0x20;
}

// `chunk` is `lastChunkHandling`: 0 loose, 1 strict, 2 stop-before-partial.
TsArray *ts_bytes_from_base64(TsString *s, int32_t url, int32_t chunk) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  TsArray *out = ts_array_new(1, n / 4 * 3 + 3, NULL);
  int64_t written = 0;
  uint32_t acc = 0;
  int have = 0;
  int64_t i = 0;
  int padded = 0;
  for (; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    if (b64_ws(c)) continue;
    if (c == '=') {
      padded = 1;
      break;
    }
    int v = b64_index(c, url);
    if (v < 0) {
      ts_array_drop(out);
      tsi_throw_named("SyntaxError", "Invalid character");
    }
    acc = acc << 6 | (uint32_t)v;
    if (++have == 4) {
      out->data[written++] = (char)(acc >> 16 & 0xFF);
      out->data[written++] = (char)(acc >> 8 & 0xFF);
      out->data[written++] = (char)(acc & 0xFF);
      acc = 0;
      have = 0;
    }
  }
  if (padded) {
    // The padding has to complete the group it is in and nothing but
    // whitespace may follow it, which is what separates `AQID+g==` from
    // `AQID=`.
    int want = have == 2 ? 2 : have == 3 ? 1 : -1;
    int seen = 0;
    for (; i < n; i++) {
      unsigned char c = (unsigned char)d[i];
      if (b64_ws(c)) continue;
      if (c != '=') want = -1;
      seen++;
    }
    if (want < 0 || seen != want) {
      ts_array_drop(out);
      tsi_throw_named("SyntaxError", "Invalid character");
    }
  }
  // A single trailing character carries no whole byte, so it is an error under
  // `loose` and `strict` alike. Under `stop-before-partial` it is the partial
  // chunk the caller asked to be left alone, which is the whole point of that
  // mode: `fromBase64("AQIDA", { lastChunkHandling: "stop-before-partial" })`
  // answers the three bytes before it rather than throwing.
  if (have == 1 && chunk != 2) {
    ts_array_drop(out);
    tsi_throw_named("SyntaxError", "Invalid character");
  }
  if (have > 1) {
    // A group of two characters carries one byte and a group of three carries
    // two, and the bits past those are required to be zero under `strict`.
    int bits = have * 6 - (have == 2 ? 4 : 2);
    uint32_t value = acc >> (have == 2 ? 4 : 2);
    if (chunk == 1 && !padded) {
      ts_array_drop(out);
      tsi_throw_named("SyntaxError", "Missing padding");
    }
    if (chunk == 1 && (acc & (uint32_t)((1u << (have == 2 ? 4 : 2)) - 1)) != 0) {
      ts_array_drop(out);
      tsi_throw_named("SyntaxError", "Extra bits");
    }
    if (chunk != 2 || padded) {
      for (int k = bits / 8 - 1; k >= 0; k--)
        out->data[written++] = (char)(value >> (8 * k) & 0xFF);
    }
  } else if (chunk == 1 && padded) {
    ts_array_drop(out);
    tsi_throw_named("SyntaxError", "Invalid character");
  }
  ts_bytes_truncate(out, written);
  return out;
}

// --------------------------------------------------- decoding into a receiver
//
// `setFromBase64` and `setFromHex` are the two ES2026 members that write into
// an array the caller already has rather than answering a new one. That makes
// them bounded, and bounded is the whole of the difference: where `fromBase64`
// sizes its output to the input, these stop once the receiver is full and
// report how far they got.
//
// The order of the capacity test against the validity test is observable and
// is not the same for the two, which is the specification's doing and is
// measured against node rather than assumed. `fromHex` checks capacity at the
// top of each pair, so `setFromHex("010203zz")` into three bytes answers
// `{ read: 6, written: 3 }` and never looks at the `zz`. `fromBase64` checks
// it only once a four-character chunk completes, so `setFromBase64("AQID!!!!")`
// into three bytes fills them and *then* throws on the `!`.
//
// The fields in layout order, which is alphabetical and here is also node's
// enumeration order. `abi-check` holds this against the compiler's layout.
typedef struct {
  double read;
  double written;
} TsRecTranscoded;

static TsRecTranscoded *transcoded(int64_t read, int64_t written) {
  TsRecTranscoded *r = ts_alloc((int64_t)sizeof(TsRecTranscoded));
  r->read = (double)read;
  r->written = (double)written;
  return r;
}

void *ts_bytes_set_from_hex(TsArray *dst, TsString *s) {
  const char *d = ts_str_flatten(s);
  // The length is checked before anything is written, which is why an odd
  // string leaves the receiver untouched where an invalid pair does not.
  if (s->len % 2 != 0)
    tsi_throw_named("SyntaxError", "String should have an even number of characters");
  int64_t written = 0, i = 0;
  for (; i + 1 < s->len && written < dst->len; i += 2) {
    int hi = tsi_hex_ord((unsigned char)d[i]);
    int lo = tsi_hex_ord((unsigned char)d[i + 1]);
    if (hi < 0 || lo < 0)
      tsi_throw_named("SyntaxError", "String contains an invalid character");
    dst->data[written++] = (char)(hi << 4 | lo);
  }
  return transcoded(i, written);
}

void *ts_bytes_set_from_base64(TsArray *dst, TsString *s, int32_t url,
                               int32_t chunk) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len, written = 0, read = 0, i = 0;
  uint32_t acc = 0;
  int have = 0, padded = 0, full = 0;
  for (; i < n && !full; i++) {
    unsigned char c = (unsigned char)d[i];
    if (b64_ws(c)) continue;
    if (c == '=') {
      padded = 1;
      break;
    }
    int v = b64_index(c, url);
    if (v < 0) tsi_throw_named("SyntaxError", "Invalid character");
    acc = acc << 6 | (uint32_t)v;
    if (++have == 4) {
      // The capacity test lives here rather than at the top of the loop, so a
      // chunk that cannot fit stops the walk without the characters after it
      // ever being validated.
      if (written + 3 > dst->len) {
        full = 1;
        break;
      }
      dst->data[written++] = (char)(acc >> 16 & 0xFF);
      dst->data[written++] = (char)(acc >> 8 & 0xFF);
      dst->data[written++] = (char)(acc & 0xFF);
      acc = 0;
      have = 0;
      read = i + 1;
    }
  }
  if (full) return transcoded(read, written);
  if (padded) {
    int want = have == 2 ? 2 : have == 3 ? 1 : -1;
    int seen = 0;
    for (; i < n; i++) {
      unsigned char c = (unsigned char)d[i];
      if (b64_ws(c)) continue;
      if (c != '=') want = -1;
      seen++;
    }
    if (want < 0 || seen != want)
      tsi_throw_named("SyntaxError", "Invalid character");
  }
  // The same rule the unbounded half follows: a lone trailing character is the
  // partial chunk `stop-before-partial` exists to leave.
  if (have == 1 && chunk != 2) tsi_throw_named("SyntaxError", "Invalid character");
  if (have > 1) {
    int bits = have * 6 - (have == 2 ? 4 : 2);
    uint32_t value = acc >> (have == 2 ? 4 : 2);
    if (chunk == 1 && !padded) tsi_throw_named("SyntaxError", "Missing padding");
    if (chunk == 1 && (acc & (uint32_t)((1u << (have == 2 ? 4 : 2)) - 1)) != 0)
      tsi_throw_named("SyntaxError", "Extra bits");
    if ((chunk != 2 || padded) && written + bits / 8 <= dst->len) {
      for (int k = bits / 8 - 1; k >= 0; k--)
        dst->data[written++] = (char)(value >> (8 * k) & 0xFF);
      read = n;
    }
  } else if (chunk == 1 && padded) {
    tsi_throw_named("SyntaxError", "Invalid character");
  } else if (have == 0 && !padded) {
    read = n;
  }
  return transcoded(read, written);
}

// --------------------------------------------------- the bigint widths
//
// `BigInt64Array` and `BigUint64Array` take and answer a `bigint`, so the
// members that read or write an element need a second form: the value arrives
// as a counted pointer rather than a double, and eight bytes of payload do not
// fit one exactly.
//
// Signedness is the width's, exactly as it is for every narrower pair: the
// same eight bytes are -1 through one and 18446744073709551615 through the
// other, and that decides the order a sort puts them in and the digits a join
// writes.

TsArray *ts_bytes_new(int64_t elem_size, double length) {
  double n = isnan(length) ? 0 : trunc(length);
  if (!(n >= 0) || n > 9007199254740991.0 ||
      n > (double)(SIZE_MAX / (uint64_t)elem_size)) {
    tsi_throw_named("RangeError", "Invalid typed array length");
  }
  return ts_array_new(elem_size, (int64_t)n, NULL);
}

TsArray *ts_bytes_from_typed(TsArray *src, int64_t elem_size, int32_t width,
                            int32_t source_width) {
  tsi_view_validate(src);
  TsArray *out = ts_bytes_new(elem_size, (double)src->len);
  TsPrim target = (TsPrim)width;
  TsPrim source = (TsPrim)source_width;
  int target_big = target == TS_P_I64 || target == TS_P_U64;
  int source_big = source == TS_P_I64 || source == TS_P_U64;
  if (target_big != source_big) {
    ts_array_drop(out);
    tsi_throw_named("TypeError", "Cannot mix BigInt and Number typed arrays");
  }
  // Same-type copies retain NaN payloads; signed BigInt conversion preserves bits.
  if (target == source || target_big) {
    if (src->len > 0) memcpy(out->data, src->data, (size_t)(src->len * elem_size));
  } else {
    for (int64_t i = 0; i < src->len; i++) {
      double value = tsi_prim_load(src->data + i * src->elem_size, source);
      tsi_prim_store(out->data + i * elem_size, target, value);
    }
  }
  return out;
}

// A typed array holding what a `number[]` holds, converted the way a store at
// this width converts. `new Int32Array([1, 2, 3])` and `Int32Array.from(xs)`
// are the same operation; `of` is the same again with the values written out
// at the call, which the compiler has already packed into an array.
// The values of a `number[]`, converted at this width.
//
// `src_int` is which representation the source payload is in, and it has to be
// passed rather than assumed: representation selection stores a `number` as an
// `i64` where nothing needs the fraction, and reading one of those as a double
// gives a denormal that truncates to zero. `new Uint8Array([1, 2, 255])` was
// three zeros for exactly that reason, which is a wrong answer with nothing to
// say it was one, and `--strict-f64` was the only mode it worked in.
TsArray *ts_bytes_from_array(TsArray *src, int64_t elem_size, int32_t width,
                             int32_t src_int) {
  TsPrim p = (TsPrim)width;
  int64_t n = src ? src->len : 0;
  TsArray *out = ts_array_new(elem_size, n, NULL);
  const char *from = src ? src->data : NULL;
  for (int64_t i = 0; i < n; i++) {
    if (p == TS_P_I64 || p == TS_P_U64) {
      TsBigInt *value;
      memcpy(&value, from + i * src->elem_size, sizeof value);
      int64_t bits = ts_bigint_to_i64_wrap(value);
      memcpy(out->data + i * out->elem_size, &bits, sizeof bits);
      continue;
    }
    double v;
    if (src_int) {
      int64_t whole;
      memcpy(&whole, from + i * 8, sizeof whole);
      v = (double)whole;
    } else {
      memcpy(&v, from + i * 8, sizeof v);
    }
    tsi_prim_store(out->data + i * out->elem_size, p, v);
  }
  return out;
}

static int big_signed(TsPrim p) { return p == TS_P_I64; }

// The payload a `bigint` stores as, and whether it is that value exactly.
//
// `indexOf` has to answer -1 for a value no element could hold rather than
// for its wrapped low bits, so the round trip is the test: node answers -1 for
// `2n ** 64n` in a `BigInt64Array` and not the index of a zero.
static int64_t big_bits(TsBigInt *v, TsPrim p, int *exact) {
  int64_t bits = ts_bigint_to_i64_wrap(v);
  TsBigInt *back = big_signed(p) ? ts_bigint_from_i64(bits) : ts_bigint_from_u64(bits);
  *exact = ts_bigint_cmp(back, v) == 0;
  ts_bigint_drop(back);
  return bits;
}

static int64_t elem_i64(const TsArray *a, int64_t i) {
  int64_t v;
  memcpy(&v, a->data + i * 8, sizeof v);
  return v;
}

TsArray *ts_bytes_fill_big(TsArray *a, TsBigInt *v, double from, double to, int64_t width) {
  int64_t s = elem_bound(from, a->len);
  int64_t e = elem_bound(to, a->len);
  int exact;
  int64_t bits = big_bits(v, (TsPrim)width, &exact);
  // A value that does not fit wraps, which is what a store does too: there is
  // no refusal here at any width.
  (void)exact;
  for (int64_t i = s; i < e; i++) memcpy(a->data + i * 8, &bits, sizeof bits);
  ts_array_dup(a);
  return a;
}

int64_t ts_bytes_index_of_big(TsArray *a, TsBigInt *v, double from, int64_t width) {
  int64_t s = elem_bound(from, a->len);
  int exact;
  int64_t bits = big_bits(v, (TsPrim)width, &exact);
  if (!exact) return -1;
  for (int64_t i = s; i < a->len; i++)
    if (elem_i64(a, i) == bits) return i;
  return -1;
}

int64_t ts_bytes_last_index_of_big(TsArray *a, TsBigInt *v, double from, int64_t width) {
  int exact;
  int64_t bits = big_bits(v, (TsPrim)width, &exact);
  if (!exact) return -1;
  int64_t s = from >= (double)a->len ? a->len - 1 : elem_bound(from, a->len);
  for (int64_t i = s; i >= 0; i--)
    if (elem_i64(a, i) == bits) return i;
  return -1;
}

int32_t ts_bytes_includes_big(TsArray *a, TsBigInt *v, double from, int64_t width) {
  // No `NaN` to separate the two questions, an integer having none, so this is
  // the one width where `includes` really is `indexOf` and a comparison.
  return ts_bytes_index_of_big(a, v, from, width) >= 0;
}

TsArray *ts_bytes_with_big(TsArray *a, double index, TsBigInt *v, int64_t width) {
  double at = index < 0 ? (double)a->len + index : index;
  if (!(at >= 0) || at >= (double)a->len || at != (double)(int64_t)at) {
    tsi_throw_named("RangeError", "Invalid index");
  }
  int exact;
  int64_t bits = big_bits(v, (TsPrim)width, &exact);
  (void)exact;
  TsArray *out = copy_of(a);
  memcpy(out->data + (int64_t)at * 8, &bits, sizeof bits);
  return out;
}

static int cmp_i64(const void *x, const void *y) {
  int64_t a, b;
  memcpy(&a, x, sizeof a);
  memcpy(&b, y, sizeof b);
  return a < b ? -1 : a > b ? 1 : 0;
}

static int cmp_u64(const void *x, const void *y) {
  uint64_t a, b;
  memcpy(&a, x, sizeof a);
  memcpy(&b, y, sizeof b);
  return a < b ? -1 : a > b ? 1 : 0;
}

static void sort_big(TsArray *a, TsPrim p) {
  if (a->len < 2) return;
  qsort(a->data, (size_t)a->len, 8, big_signed(p) ? cmp_i64 : cmp_u64);
}

TsArray *ts_bytes_sort_big(TsArray *a, int64_t width) {
  sort_big(a, (TsPrim)width);
  ts_array_dup(a);
  return a;
}

TsArray *ts_bytes_to_sorted_big(TsArray *a, int64_t width) {
  TsArray *out = copy_of(a);
  sort_big(out, (TsPrim)width);
  return out;
}

TsString *ts_bytes_join_big(TsArray *a, TsString *sep, int64_t width) {
  if (a->len == 0) return ts_str_new_lit("");
  TsPrim p = (TsPrim)width;
  const char *sd = ts_str_flatten(sep);
  int64_t gaps = a->len - 1;
  // Twenty digits and a sign is the widest a sixty-four bit value writes.
  const int64_t widest = 21;
  if (a->len > (INT64_MAX - 1) / (widest + sep->len + 1)) {
    trap("joined string is too long");
  }
  char *data;
  TsString *s = tsi_str_grow(a->len * (widest + sep->len) + 1, &data);
  char *o = data;
  for (int64_t i = 0; i < a->len; i++) {
    if (i) o = tsi_copy_small(o, sd, (size_t)sep->len);
    int64_t raw = elem_i64(a, i);
    TsBigInt *v = big_signed(p) ? ts_bigint_from_i64(raw) : ts_bigint_from_u64(raw);
    TsString *d = ts_bigint_to_str(v);
    o = tsi_copy_small(o, ts_str_flatten(d), (size_t)d->len);
    ts_str_drop(d);
    ts_bigint_drop(v);
  }
  *o = 0;
  s->len = o - data;
  s->u16len = s->len - gaps * (sep->len - sep->u16len);
  return s;
}
