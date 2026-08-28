// Typed arrays.
//
// A typed array is a `TsArray` with a one-byte element and no element
// operations, so allocation and release are the ordinary ones and only the
// methods live here. Everything is a `memset`, a `memcpy` or a `memchr`,
// which is why none of it is in the compiler.
#include "collections.h"
#include "rt.h"

#include <string.h>

// The index a method's start or end argument names, clamped the way
// `Array.prototype.slice` clamps: negative counts back from the end, and
// anything past either edge is that edge.
static int64_t byte_bound(double v, int64_t len) {
  if (!(v == v)) return 0;  // NaN
  double at = v < 0 ? (double)len + v : v;
  if (at < 0) return 0;
  if (at > (double)len) return len;
  return (int64_t)at;
}

TsArray *ts_bytes_fill(TsArray *a, double v, double from, double to) {
  int64_t s = byte_bound(from, a->len);
  int64_t e = byte_bound(to, a->len);
  // The store truncates, which is `ToUint8`, so 300 fills with 44.
  if (e > s) memset(a->data + s, (int)((int64_t)v & 0xFF), (size_t)(e - s));
  ts_array_dup(a);
  return a;
}

void ts_bytes_set(TsArray *a, TsArray *src, double at) {
  int64_t off = byte_bound(at, a->len);
  int64_t n = src->len;
  if (off + n > a->len) n = a->len - off;
  if (n > 0) memcpy(a->data + off, src->data, (size_t)n);
}

TsArray *ts_bytes_slice(TsArray *a, double from, double to) {
  int64_t s = byte_bound(from, a->len);
  int64_t e = byte_bound(to, a->len);
  int64_t n = e > s ? e - s : 0;
  TsArray *out = ts_array_new(1, n, NULL);
  if (n > 0) memcpy(out->data, a->data + s, (size_t)n);
  return out;
}

int64_t ts_bytes_index_of(TsArray *a, double v, double from) {
  int64_t s = byte_bound(from, a->len);
  // A value outside a byte is in no byte array, and `memchr` would find its
  // truncation instead.
  if (v != (double)(int64_t)v || (int64_t)v < 0 || (int64_t)v > 255) return -1;
  if (s >= a->len) return -1;
  const void *hit = memchr(a->data + s, (int)(int64_t)v, (size_t)(a->len - s));
  return hit ? (int64_t)((const char *)hit - a->data) : -1;
}

int32_t ts_bytes_includes(TsArray *a, double v, double from) {
  return ts_bytes_index_of(a, v, from) >= 0;
}
