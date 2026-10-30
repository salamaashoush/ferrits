// Node's `Buffer`, which is a `Uint8Array` and a surface of its own.
//
// One runtime object under two types, exactly as `Socket` and `Listener` are:
// nothing here tells a `Buffer` from a `Uint8Array` at run time, and what the
// split buys is that `readUInt32BE` does not compile on one and `toBase64`
// does not compile on the other. `console.log` is the one place the difference
// is observable, and it is emitted from the static type.
//
// The encodings are the whole of this file. Node has seven and no two of them
// are the same operation: `latin1` is a byte per code unit, `ascii` masks the
// high bit on the way out and not on the way in, `hex` stops at the first pair
// that is not hex where `Uint8Array.fromHex` throws, and `base64` skips
// anything outside the alphabet rather than refusing it.
#ifndef TS_BUFFER_H
#define TS_BUFFER_H

#include "rt.h"

struct TsBigInt;

// Whether the name is one of node's seven, under any of its spellings.
int32_t ts_buf_is_encoding(TsString *name);

TsArray *ts_buf_alloc(double len, double fill);
TsArray *ts_buf_alloc_unsafe(double len);
TsArray *ts_buf_from_str(TsString *s, TsString *enc);
TsString *ts_buf_to_str(TsArray *a, TsString *enc, double start, double end);
// Bytes as `latin1` reads them, for a caller holding bytes that are not an
// array: what nghttp2 and nghttp3 hand a header name and value as.
TsString *tsi_latin1_str(const uint8_t *p, size_t n);
int64_t ts_buf_byte_length(TsString *s, TsString *enc);
// `total` is the length to cut the result to, and `given` says whether the
// caller wrote one: without it the answer is as long as the parts.
TsArray *ts_buf_concat(TsArray *list, double total, int32_t given);

int32_t ts_buf_equals(TsArray *a, TsArray *b);
// -1, 0 or 1, which is what node answers rather than the difference.
int64_t ts_buf_compare(TsArray *a, TsArray *b);
int64_t ts_buf_copy(TsArray *a, TsArray *target, double tstart, double sstart, double send);
int64_t ts_buf_write(TsArray *a, TsString *s, double offset, double len, TsString *enc);
// In place, and the length has to divide the width or node throws.
TsArray *ts_buf_swap(TsArray *a, int64_t width);
// `<Buffer 01 02>`, which is what `console.log` writes for one and is not what
// it writes for a `Uint8Array`.
TsString *ts_buf_inspect(TsArray *a);

// A `DataView` accessor that answers where the next one would start, which is
// what node's `write*` return and what its `set*` do not.
int64_t ts_buf_write_num(TsArray *a, double offset, double value, int64_t width,
                         int32_t little);
int64_t ts_buf_write_big(TsArray *a, double offset, struct TsBigInt *v, int64_t width,
                         int32_t little);

#endif
