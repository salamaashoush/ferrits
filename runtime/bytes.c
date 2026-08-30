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
#include "collections.h"
#include "rt.h"

#include <math.h>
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
  if (x >= -9223372036854775808.0 && x < 9223372036854775808.0) return (int64_t)x;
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
    case TS_P_U8: {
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
    case TS_P_U8C: {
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
