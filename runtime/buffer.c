// Node's `Buffer`. `buffer.h` has why it is a type of its own.
#include "buffer.h"

#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

TsString *ts_bytes_to_base64(TsArray *a, int32_t url, int32_t omit_padding);
// The two encoders over a pointer and a length, so that a range of a `Buffer`
// is named rather than copied out.
TsString *tsi_base64_of(const char *d, int64_t len, int32_t url, int32_t omit);
TsString *tsi_hex_of(const char *d, int64_t len);
void ts_bytes_truncate(TsArray *a, int64_t len);
TsString *ts_bytes_to_hex(TsArray *a);
TsArray *ts_bytes_slice(TsArray *a, double from, double to);
TsArray *ts_encode_utf8(TsString *s);
void *ts_decoder_new(TsString *label, int32_t fatal, int32_t ignore_bom);
TsString *ts_decoder_decode(void *c, TsArray *bytes, int32_t stream);
void ts_coder_drop(void *p);

enum { ENC_UTF8, ENC_UTF16LE, ENC_LATIN1, ENC_ASCII, ENC_BASE64, ENC_BASE64URL, ENC_HEX };

// Node's seven, with every spelling it accepts. The comparison is
// case-insensitive there, which is why this is a loop rather than a table
// lookup.
static int enc_id(const char *d, int64_t n) {
  static const struct {
    const char *name;
    int id;
  } names[] = {
      {"utf8", ENC_UTF8},           {"utf-8", ENC_UTF8},
      {"utf16le", ENC_UTF16LE},     {"utf-16le", ENC_UTF16LE},
      {"ucs2", ENC_UTF16LE},        {"ucs-2", ENC_UTF16LE},
      {"latin1", ENC_LATIN1},       {"binary", ENC_LATIN1},
      {"ascii", ENC_ASCII},         {"base64", ENC_BASE64},
      {"base64url", ENC_BASE64URL}, {"hex", ENC_HEX},
  };
  for (size_t i = 0; i < sizeof names / sizeof names[0]; i++) {
    const char *p = names[i].name;
    if ((int64_t)strlen(p) != n) continue;
    int64_t k = 0;
    for (; k < n; k++) {
      char c = d[k];
      if (c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
      if (c != p[k]) break;
    }
    if (k == n) return names[i].id;
  }
  return -1;
}

static int enc_of(TsString *name) {
  // No name at all is node's default, which an encoding held in a value that
  // turned out to be missing is.
  if (!name) return ENC_UTF8;
  int id = enc_id(ts_str_flatten(name), name->len);
  if (id < 0) tsi_throw_named("TypeError", "Unknown encoding");
  return id;
}

int32_t ts_buf_is_encoding(TsString *name) {
  return enc_id(ts_str_flatten(name), name->len) >= 0;
}

// ------------------------------------------------------------ from a string

// The code units a string holds, which is what every encoding but UTF-8 counts
// in. A string here is UTF-8 bytes, so this walks it once.
static int64_t units_of(const char *d, int64_t n, uint16_t *out) {
  int64_t u = 0;
  for (int64_t i = 0; i < n;) {
    unsigned char c = (unsigned char)d[i];
    uint32_t cp;
    int adv;
    if (c < 0x80) {
      cp = c;
      adv = 1;
    } else if ((c & 0xE0) == 0xC0 && i + 1 < n) {
      cp = (uint32_t)(c & 0x1F) << 6 | ((unsigned char)d[i + 1] & 0x3F);
      adv = 2;
    } else if ((c & 0xF0) == 0xE0 && i + 2 < n) {
      cp = (uint32_t)(c & 0x0F) << 12 | (uint32_t)((unsigned char)d[i + 1] & 0x3F) << 6
           | ((unsigned char)d[i + 2] & 0x3F);
      adv = 3;
    } else if ((c & 0xF8) == 0xF0 && i + 3 < n) {
      cp = (uint32_t)(c & 0x07) << 18 | (uint32_t)((unsigned char)d[i + 1] & 0x3F) << 12
           | (uint32_t)((unsigned char)d[i + 2] & 0x3F) << 6 | ((unsigned char)d[i + 3] & 0x3F);
      adv = 4;
    } else {
      cp = 0xFFFD;
      adv = 1;
    }
    i += adv;
    // Past the basic plane is a surrogate pair, which is two code units and is
    // what `latin1` takes the low byte of twice.
    if (cp > 0xFFFF) {
      if (out) {
        out[u] = (uint16_t)(0xD800 + ((cp - 0x10000) >> 10));
        out[u + 1] = (uint16_t)(0xDC00 + ((cp - 0x10000) & 0x3FF));
      }
      u += 2;
    } else {
      if (out) out[u] = (uint16_t)cp;
      u++;
    }
  }
  return u;
}

// The length of the one sequence at `d`, as `units_of` reads it: a lead byte
// whose continuation runs past the end is one byte of its own.
static int64_t utf8_len_at(const char *d, int64_t left) {
  unsigned char c = (unsigned char)d[0];
  if ((c & 0xE0) == 0xC0 && left >= 2) return 2;
  if ((c & 0xF0) == 0xE0 && left >= 3) return 3;
  if ((c & 0xF8) == 0xF0 && left >= 4) return 4;
  return 1;
}

static uint16_t *units_alloc(TsString *s, int64_t *count) {
  const char *d = ts_str_flatten(s);
  int64_t u = units_of(d, s->len, NULL);
  *count = u;
  uint16_t *out = tsi_xalloc_k((size_t)(u > 0 ? u : 1) * sizeof(uint16_t), TS_K_MISC);
  units_of(d, s->len, out);
  return out;
}

static int b64_ord(unsigned char c) {
  if (c >= 'A' && c <= 'Z') return c - 'A';
  if (c >= 'a' && c <= 'z') return c - 'a' + 26;
  if (c >= '0' && c <= '9') return c - '0' + 52;
  if (c == '+' || c == '-') return 62;
  if (c == '/' || c == '_') return 63;
  return -1;
}

// One alphabet for both spellings of the decode, in `bytes.c` beside the
// encoder's table.
int tsi_hex_ord(unsigned char c);

// Node's decode, which is not the Infra standard's and not ES2026's: anything
// outside the alphabet is skipped rather than refused, and both alphabets are
// read at once.
static TsArray *from_base64(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  TsArray *out = ts_array_new(1, n / 4 * 3 + 3, NULL);
  int64_t written = 0;
  uint32_t acc = 0;
  int have = 0;
  for (int64_t i = 0; i < n; i++) {
    int v = b64_ord((unsigned char)d[i]);
    if (v < 0) continue;
    acc = acc << 6 | (uint32_t)v;
    if (++have == 4) {
      out->data[written++] = (char)(acc >> 16 & 0xFF);
      out->data[written++] = (char)(acc >> 8 & 0xFF);
      out->data[written++] = (char)(acc & 0xFF);
      acc = 0;
      have = 0;
    }
  }
  if (have == 2) {
    out->data[written++] = (char)(acc >> 4 & 0xFF);
  } else if (have == 3) {
    out->data[written++] = (char)(acc >> 10 & 0xFF);
    out->data[written++] = (char)(acc >> 2 & 0xFF);
  }
  ts_bytes_truncate(out, written);
  return out;
}

// Node stops at the first pair that is not hex and keeps what it had, where
// `Uint8Array.fromHex` throws. Both are the specification each follows.
static TsArray *from_hex(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len / 2;
  TsArray *out = ts_array_new(1, n, NULL);
  int64_t written = 0;
  for (int64_t i = 0; i + 1 < s->len; i += 2) {
    int hi = tsi_hex_ord((unsigned char)d[i]);
    int lo = tsi_hex_ord((unsigned char)d[i + 1]);
    if (hi < 0 || lo < 0) break;
    out->data[written++] = (char)(hi << 4 | lo);
  }
  ts_bytes_truncate(out, written);
  return out;
}

TsArray *ts_buf_from_str(TsString *s, TsString *enc) {
  int id = enc_of(enc);
  if (id == ENC_UTF8) return ts_encode_utf8(s);
  if (id == ENC_BASE64 || id == ENC_BASE64URL) return from_base64(s);
  if (id == ENC_HEX) return from_hex(s);
  // Every code unit of an ASCII string is one of its bytes, which is what
  // `latin1` and `ascii` both take: the head of every HTTP message node
  // writes goes this way.
  if (id != ENC_UTF16LE && s->u16len == s->len) {
    TsArray *out = ts_array_new(1, s->len, NULL);
    if (s->len) memcpy(out->data, ts_str_flatten(s), (size_t)s->len);
    return out;
  }

  int64_t count;
  uint16_t *u = units_alloc(s, &count);
  // `latin1` and `ascii` both take the low byte of each code unit on the way
  // in; only the way out differs. `utf16le` takes both bytes.
  int64_t width = id == ENC_UTF16LE ? 2 : 1;
  TsArray *out = ts_array_new(1, count * width, NULL);
  for (int64_t i = 0; i < count; i++) {
    if (width == 2) {
      out->data[i * 2] = (char)(u[i] & 0xFF);
      out->data[i * 2 + 1] = (char)(u[i] >> 8);
    } else {
      out->data[i] = (char)(u[i] & 0xFF);
    }
  }
  tsi_stat_release((size_t)(count > 0 ? count : 1) * sizeof(uint16_t));
  free(u);
  return out;
}

int64_t ts_buf_byte_length(TsString *s, TsString *enc) {
  int id = enc_of(enc);
  if (id == ENC_UTF8) return s->len;
  if (id == ENC_HEX) return s->u16len / 2;
  // Node counts what a decode would produce, which for base64 is three bytes
  // per four characters less whatever the padding stands for.
  if (id == ENC_BASE64 || id == ENC_BASE64URL) {
    TsArray *b = from_base64(s);
    int64_t n = b->len;
    ts_array_drop(b);
    return n;
  }
  return id == ENC_UTF16LE ? s->u16len * 2 : s->u16len;
}

// -------------------------------------------------------------- to a string

// A code point into UTF-8, which is what every decode here builds.
static char *put_utf8(char *o, uint32_t cp) {
  if (cp < 0x80) {
    *o++ = (char)cp;
  } else if (cp < 0x800) {
    *o++ = (char)(0xC0 | cp >> 6);
    *o++ = (char)(0x80 | (cp & 0x3F));
  } else if (cp < 0x10000) {
    *o++ = (char)(0xE0 | cp >> 12);
    *o++ = (char)(0x80 | (cp >> 6 & 0x3F));
    *o++ = (char)(0x80 | (cp & 0x3F));
  } else {
    *o++ = (char)(0xF0 | cp >> 18);
    *o++ = (char)(0x80 | (cp >> 12 & 0x3F));
    *o++ = (char)(0x80 | (cp >> 6 & 0x3F));
    *o++ = (char)(0x80 | (cp & 0x3F));
  }
  return o;
}

// One byte a code point, which is the whole of `latin1`. `ascii` is the same
// with the high bit taken off first, and node takes it off on the way out and
// not on the way in.
// Sized exactly before it is written, and kept in the string's own block where
// it fits: a header name or value is one allocation rather than three.
static TsString *byte_decode(const char *d, int64_t n, int mask) {
  int64_t len = n;
  if (!mask) {
    int64_t i = 0;
    uint64_t hi = 0;
    for (; i + 8 <= n; i += 8) {
      uint64_t w;
      memcpy(&w, d + i, 8);
      hi |= w & 0x8080808080808080ULL;
    }
    for (; i < n; i++) hi |= (unsigned char)d[i] & 0x80u;
    if (!hi) {
      char *buf;
      TsString *s;
      if (n < TS_NUM_BUF) {
        s = tsi_str_inline(&buf);
        s->len = n;
        s->u16len = n;
        s->hash = 0;
      } else {
        buf = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
        s = tsi_str_known(buf, n, n);
      }
      if (n > 0) memcpy(buf, d, (size_t)n);
      buf[n] = 0;
      return s;
    }
    for (i = 0; i < n; i++) len += (unsigned char)d[i] >= 0x80;
  }
  char *buf;
  TsString *s;
  if (len < TS_NUM_BUF) {
    s = tsi_str_inline(&buf);
    s->len = len;
    s->u16len = n;
    s->hash = 0;
  } else {
    buf = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
    s = tsi_str_known(buf, len, n);
  }
  char *o = buf;
  for (int64_t i = 0; i < n; i++) {
    uint32_t c = (unsigned char)d[i];
    if (mask) c &= 0x7F;
    o = put_utf8(o, c);
  }
  *o = 0;
  return s;
}

// UTF-16 little-endian, with a surrogate pair joined into one code point and a
// lone surrogate left as itself, which is what node writes.
static TsString *utf16_decode(const char *d, int64_t n) {
  int64_t units = n / 2;
  char *buf = tsi_bump_k((size_t)units * 4 + 1, TS_K_STR_DATA);
  char *o = buf;
  int64_t u16 = 0;
  for (int64_t i = 0; i < units; i++) {
    uint32_t c = (uint32_t)(unsigned char)d[i * 2] | (uint32_t)(unsigned char)d[i * 2 + 1] << 8;
    if (c >= 0xD800 && c < 0xDC00 && i + 1 < units) {
      uint32_t lo =
          (uint32_t)(unsigned char)d[i * 2 + 2] | (uint32_t)(unsigned char)d[i * 2 + 3] << 8;
      if (lo >= 0xDC00 && lo < 0xE000) {
        o = put_utf8(o, 0x10000 + ((c - 0xD800) << 10) + (lo - 0xDC00));
        u16 += 2;
        i++;
        continue;
      }
    }
    o = put_utf8(o, c);
    u16++;
  }
  *o = 0;
  return tsi_str_from_buf(buf, (size_t)units * 4 + 1, (int64_t)(o - buf), u16);
}

static TsString *utf8_decode_at(const char *d, int64_t n) {
  // Valid UTF-8 is a string's own bytes, and `tsi_utf8_measure` answers the
  // UTF-16 length in the pass that decides validity, so the whole decode is
  // one measure and one copy. That is what a `Buffer` round trip is nearly all
  // of: the forgiving path below allocates a label, a decoder and the string,
  // and drops two of them again, for every call.
  int64_t u16 = tsi_utf8_measure(d, (size_t)n);
  if (u16 >= 0) {
    char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
    if (n > 0) memcpy(out, d, (size_t)n);
    out[n] = 0;
    return tsi_str_known(out, n, u16);
  }
  // The Encoding Standard's forgiving decode, which replaces an invalid
  // sequence rather than refusing it. `ignoreBOM` is set because node keeps a
  // byte order mark where `TextDecoder` strips one.
  TsArray *a = ts_array_new(1, n, NULL);
  if (n > 0) memcpy(a->data, d, (size_t)n);
  TsString *label = ts_str_new_lit("utf-8");
  void *c = ts_decoder_new(label, 0, 1);
  TsString *out = ts_decoder_decode(c, a, 0);
  ts_coder_drop(c);
  ts_str_drop(label);
  ts_array_drop(a);
  return out;
}

// The range `toString` was given, clamped the way node clamps it: a NaN or a
// negative is zero and past the end is the end. Not the way `slice` clamps
// one, which counts a negative from the end -- this used to go through
// `ts_bytes_slice` and did exactly that, so `b.toString("utf8", -3)` answered
// the last three bytes where node answers the whole buffer.
//
// Reading the range here rather than slicing it out is also what keeps
// `b.toString()` from copying every byte to look at them once.
static int64_t buf_bound(double v, int64_t len) {
  if (!(v >= 0)) return 0;
  if (v > (double)len) return len;
  return (int64_t)v;
}

TsString *tsi_latin1_str(const uint8_t *p, size_t n) {
  return byte_decode((const char *)p, (int64_t)n, 0);
}

TsString *ts_buf_to_str(TsArray *a, TsString *enc, double start, double end) {
  int id = enc_of(enc);
  int64_t s = buf_bound(start, a->len);
  int64_t e = buf_bound(end, a->len);
  const char *d = a->data + s * a->elem_size;
  int64_t n = e > s ? (e - s) * a->elem_size : 0;
  switch (id) {
    case ENC_LATIN1:
      return byte_decode(d, n, 0);
    case ENC_ASCII:
      return byte_decode(d, n, 1);
    case ENC_UTF16LE:
      return utf16_decode(d, n);
    case ENC_HEX:
      return tsi_hex_of(d, n);
    case ENC_BASE64:
      return tsi_base64_of(d, n, 0, 0);
    case ENC_BASE64URL:
      // Node writes `base64url` without padding, where the ES2026 method pads
      // unless it is asked not to.
      return tsi_base64_of(d, n, 1, 1);
    default:
      return utf8_decode_at(d, n);
  }
}

// ------------------------------------------------------------------- making

static int64_t length_arg(double v) {
  if (!(v >= 0) || v > 9007199254740991.0 || v != (double)(int64_t)v) {
    tsi_throw_named("RangeError", "Invalid buffer length");
  }
  return (int64_t)v;
}

// `buffer.isUtf8` and `buffer.isAscii`, which node answers about the bytes
// rather than about what they were decoded as.
//
// The first is `tsi_utf8_measure`, which is what every decode here already
// asks and answers -1 for a sequence that is not valid; a second scan would be
// a second opinion about what UTF-8 is. The second is one comparison a byte,
// because ASCII is the high bit and nothing else.
int32_t ts_buf_is_utf8(TsArray *a) {
  if (!a || a->len == 0) return 1;
  return tsi_utf8_measure(a->data, (size_t)a->len) >= 0;
}

int32_t ts_buf_is_ascii(TsArray *a) {
  if (!a) return 1;
  for (int64_t i = 0; i < a->len; i++) {
    if ((unsigned char)a->data[i] > 0x7f) return 0;
  }
  return 1;
}

TsArray *ts_buf_alloc(double len, double fill) {
  TsArray *a = ts_array_new(1, length_arg(len), NULL);
  int b = (int)((int64_t)fill & 0xFF);
  if (b && a->len > 0) memset(a->data, b, (size_t)a->len);
  return a;
}

// The same allocation. Node's is uninitialised because it comes off a pool;
// here every payload arrives zeroed from the allocator, so the two answer the
// same bytes and the name is the only difference.
TsArray *ts_buf_alloc_unsafe(double len) { return ts_buf_alloc(len, 0); }

TsArray *ts_buf_concat(TsArray *list, double total, int32_t given) {
  int64_t sum = 0;
  for (int64_t i = 0; i < list->len; i++) {
    TsArray *p = ts_load_ptr(list->data + i * list->elem_size);
    sum += p->len;
  }
  int64_t n = given ? length_arg(total) : sum;
  TsArray *out = ts_array_new(1, n, NULL);
  int64_t at = 0;
  for (int64_t i = 0; i < list->len && at < n; i++) {
    TsArray *p = ts_load_ptr(list->data + i * list->elem_size);
    int64_t take = p->len;
    if (at + take > n) take = n - at;
    if (take > 0) memcpy(out->data + at, p->data, (size_t)take);
    at += take;
  }
  return out;
}

// ---------------------------------------------------------------- comparing

int64_t ts_buf_compare(TsArray *a, TsArray *b) {
  int64_t n = a->len < b->len ? a->len : b->len;
  int c = n > 0 ? memcmp(a->data, b->data, (size_t)n) : 0;
  if (c != 0) return c < 0 ? -1 : 1;
  if (a->len == b->len) return 0;
  return a->len < b->len ? -1 : 1;
}

int32_t ts_buf_equals(TsArray *a, TsArray *b) {
  return a->len == b->len && (a->len == 0 || memcmp(a->data, b->data, (size_t)a->len) == 0);
}

static int64_t bound(double v, int64_t len) {
  if (!(v == v)) return 0;
  double at = v < 0 ? 0 : v;
  if (at > (double)len) return len;
  return (int64_t)at;
}

int64_t ts_buf_copy(TsArray *a, TsArray *target, double tstart, double sstart, double send) {
  int64_t t = bound(tstart, target->len);
  int64_t s = bound(sstart, a->len);
  int64_t e = bound(send, a->len);
  int64_t n = e > s ? e - s : 0;
  if (n > target->len - t) n = target->len - t;
  if (n > 0) memmove(target->data + t, a->data + s, (size_t)n);
  return n > 0 ? n : 0;
}

// `utf16le` straight into the buffer, one pass and no copy: a source file's
// characters written into its own code-unit array is how a scanner gets O(1)
// indexing, and the general path below decoded the text twice and copied it
// once. Only whole units go in, as node writes them.
#if __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
typedef uint8_t utf16le_bytes __attribute__((vector_size(16)));
typedef uint16_t utf16le_units __attribute__((vector_size(32)));
#endif

static int64_t write_utf16le(char *out, int64_t max, TsString *s) {
  const char *d = ts_str_flatten(s);
  const int64_t n = s->len;
  int64_t o = 0;
  for (int64_t i = 0; i < n && o + 2 <= max;) {
#if __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
    // Sixteen ASCII bytes widened into sixteen units in one conversion, which
    // on a little-endian machine is their UTF-16LE spelling.
    if (i + 16 <= n && o + 32 <= max) {
      utf16le_bytes v;
      memcpy(&v, d + i, sizeof v);
      uint64_t lo, hi;
      memcpy(&lo, d + i, sizeof lo);
      memcpy(&hi, d + i + 8, sizeof hi);
      if (((lo | hi) & 0x8080808080808080ull) == 0) {
        const utf16le_units w = __builtin_convertvector(v, utf16le_units);
        memcpy(out + o, &w, sizeof w);
        o += 32;
        i += 16;
        continue;
      }
    }
#endif
    // Eight ASCII bytes into sixteen, which is most of a source file.
    if (i + 8 <= n && o + 16 <= max) {
      uint64_t w;
      memcpy(&w, d + i, sizeof w);
      if ((w & 0x8080808080808080ull) == 0) {
        for (int k = 0; k < 8; k++) {
          out[o + 2 * k] = d[i + k];
          out[o + 2 * k + 1] = 0;
        }
        o += 16;
        i += 8;
        continue;
      }
    }
    unsigned char c = (unsigned char)d[i];
    if (c < 0x80) {
      out[o] = (char)c;
      out[o + 1] = 0;
      o += 2;
      i++;
      continue;
    }
    uint16_t pair[2];
    int64_t units = units_of(d + i, utf8_len_at(d + i, n - i), pair);
    i += utf8_len_at(d + i, n - i);
    for (int64_t k = 0; k < units && o + 2 <= max; k++) {
      out[o] = (char)(pair[k] & 0xFF);
      out[o + 1] = (char)(pair[k] >> 8);
      o += 2;
    }
  }
  return o;
}

int64_t ts_buf_write(TsArray *a, TsString *s, double offset, double len, TsString *enc) {
  int64_t off = bound(offset, a->len);
  if (enc_of(enc) == ENC_UTF16LE) {
    int64_t room = a->len - off;
    if (len >= 0 && len < (double)room) room = (int64_t)len;
    return room > 0 ? write_utf16le(a->data + off, room, s) : 0;
  }
  TsArray *bytes = ts_buf_from_str(s, enc);
  int64_t room = a->len - off;
  int64_t n = bytes->len;
  // Compared as a double, because the default is an infinity standing for "as
  // much as fits" and casting one to an integer is undefined.
  if (len >= 0 && len < (double)n) n = (int64_t)len;
  if (n > room) n = room;
  if (n > 0) memcpy(a->data + off, bytes->data, (size_t)n);
  ts_array_drop(bytes);
  return n > 0 ? n : 0;
}

TsArray *ts_buf_swap(TsArray *a, int64_t width) {
  if (a->len % width != 0) {
    tsi_throw_named("RangeError", "Buffer size must be a multiple of the element size");
  }
  for (int64_t i = 0; i < a->len; i += width) {
    for (int64_t j = 0; j < width / 2; j++) {
      char t = a->data[i + j];
      a->data[i + j] = a->data[i + width - 1 - j];
      a->data[i + width - 1 - j] = t;
    }
  }
  ts_array_dup(a);
  return a;
}

// `<Buffer 01 02>`, and `... 42 more bytes` past the fifty node writes.
TsString *ts_buf_inspect(TsArray *a) {
  const int64_t cap = 50;
  int64_t shown = a->len > cap ? cap : a->len;
  int64_t extra = a->len - shown;
  char tail[40];
  int tail_len = 0;
  if (extra > 0) {
    tail_len = snprintf(tail, sizeof tail, " ... %lld more byte%s", (long long)extra,
                        extra == 1 ? "" : "s");
  }
  int64_t n = 8 + shown * 3 + tail_len + 1;
  char *buf = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  char *o = buf;
  o = tsi_copy_small(o, "<Buffer", 7);
  static const char hex[] = "0123456789abcdef";
  for (int64_t i = 0; i < shown; i++) {
    unsigned char c = (unsigned char)a->data[i];
    *o++ = ' ';
    *o++ = hex[c >> 4];
    *o++ = hex[c & 15];
  }
  if (tail_len) o = tsi_copy_small(o, tail, (size_t)tail_len);
  *o++ = '>';
  *o = 0;
  int64_t len = (int64_t)(o - buf);
  return tsi_str_known(buf, len, len);
}

// The accessors, which are a `DataView`'s with the byte order in the name
// rather than in a flag, and which answer where the next one would start
// rather than nothing.
double ts_view_get(TsArray *a, double offset, int64_t width, int32_t little);
void ts_view_set(TsArray *a, double offset, double value, int64_t width, int32_t little);
void ts_view_set_big(TsArray *a, double offset, struct TsBigInt *v, int64_t width,
                     int32_t little);

static int64_t prim_bytes(int64_t width) {
  switch (width) {
    case 0:
    case 1:
    case 2:
      return 1;
    case 3:
    case 4:
      return 2;
    case 5:
    case 6:
    case 7:
      return 4;
    default:
      return 8;
  }
}

int64_t ts_buf_write_num(TsArray *a, double offset, double value, int64_t width,
                         int32_t little) {
  ts_view_set(a, offset, value, width, little);
  return (int64_t)offset + prim_bytes(width);
}

int64_t ts_buf_write_big(TsArray *a, double offset, struct TsBigInt *v, int64_t width,
                         int32_t little) {
  ts_view_set_big(a, offset, v, width, little);
  return (int64_t)offset + 8;
}

// node's `IndexOfOffset`: where a search for `n` bytes starts in `len`, which
// counts back from the end when negative and answers -1 where nothing can
// match.
static int64_t buf_search_start(int64_t len, double offset, int64_t n, int forward) {
  // An absent or non-numeric offset searches the whole buffer, from whichever
  // end the direction starts at.
  if (offset != offset) return forward ? 0 : len;
  if (offset > 2147483647.0) offset = 2147483647.0;
  if (offset < -2147483648.0) offset = -2147483648.0;
  int64_t at = (int64_t)offset;
  if (at < 0) {
    if (at + len >= 0) return len + at;
    return forward || n == 0 ? 0 : -1;
  }
  if (at + n <= len) return at;
  if (n == 0) return len;
  return forward ? -1 : len - 1;
}

static double buf_search(TsArray *hay, const unsigned char *needle, int64_t n, double offset, int32_t last) {
  int64_t len = hay->len;
  int64_t start = buf_search_start(len, offset, n, !last);
  if (n == 0) return (double)start;
  if (len == 0 || start <= -1) return -1;
  const unsigned char *p = (const unsigned char *)hay->data;
  if (!last) {
    if (len - start < n) return -1;
    if (n == 1) {
      const void *hit = memchr(p + start, needle[0], (size_t)(len - start));
      return hit ? (double)((const unsigned char *)hit - p) : -1;
    }
    // The first byte by `memchr`, which is vectorised, and the rest compared
    // where it lands: `memmem` is a GNU extension the wasm targets lack.
    const unsigned char *at = p + start, *end = p + len - n + 1;
    while (at < end) {
      const unsigned char *hit = memchr(at, needle[0], (size_t)(end - at));
      if (!hit) return -1;
      if (memcmp(hit + 1, needle + 1, (size_t)(n - 1)) == 0) return (double)(hit - p);
      at = hit + 1;
    }
    return -1;
  }
  int64_t i = start + n > len ? len - n : start;
  for (; i >= 0; i--) {
    if (p[i] == needle[0] && memcmp(p + i, needle, (size_t)n) == 0) return (double)i;
  }
  return -1;
}

// `buf.indexOf(value, byteOffset, encoding)` and `lastIndexOf`, for each of
// the three things `value` may be: a string in an encoding, a view's bytes, or
// one byte, which is the low eight bits of the number as `>>> 0` leaves it.
double ts_buf_index_of_str(TsArray *b, TsString *s, double offset, TsString *enc, int32_t last) {
  TsArray *needle = ts_buf_from_str(s, enc);
  double at = buf_search(b, (const unsigned char *)needle->data, needle->len, offset, last);
  ts_array_drop(needle);
  return at;
}

double ts_buf_index_of_bytes(TsArray *b, TsArray *needle, double offset, int32_t last) {
  return buf_search(b, (const unsigned char *)needle->data, needle->len, offset, last);
}

double ts_buf_index_of_byte(TsArray *b, double v, double offset, int32_t last) {
  unsigned char byte = (unsigned char)((uint32_t)(int64_t)v & 0xFF);
  if (v != v) byte = 0;
  return buf_search(b, &byte, 1, offset, last);
}

// `Buffer.prototype.toJSON()`: `{ type: "Buffer", data: number[] }`.
// Fields in C struct are in alphabetical order (`data`, `type`).
typedef struct {
  TsArray *data;
  TsString *type;
} TsRecBufferJson;

TsRecBufferJson *ts_buf_to_json(TsArray *b, const TsElemOps *ops);
TsRecBufferJson *ts_buf_to_json(TsArray *b, const TsElemOps *ops) {
  (void)ops;
  int64_t n = b ? b->len : 0;
  TsArray *arr = ts_array_new(8, n, NULL);
  double *out = (double *)(void *)arr->data;
  const unsigned char *src = b ? (const unsigned char *)b->data : NULL;
  for (int64_t i = 0; i < n; i++) {
    out[i] = (double)src[i];
  }
  TsRecBufferJson *r = ts_alloc((int64_t)sizeof *r);
  r->data = arr;
  r->type = ts_str_new_lit("Buffer");
  return r;
}

double ts_buf_read_var(TsArray *a, double offset, double byte_len, int32_t is_signed, int32_t le) {
  int64_t off = (int64_t)offset;
  int64_t len = (int64_t)byte_len;
  int64_t n = a ? a->len : 0;
  if (len < 1 || len > 6) tsi_throw_named("RangeError", "The value of \"byteLength\" is out of range");
  if (off < 0 || off + len > n) tsi_throw_named("RangeError", "Attempt to access memory outside buffer bounds");
  const unsigned char *p = (const unsigned char *)a->data + off;
  uint64_t val = 0;
  if (le) {
    for (int64_t i = len - 1; i >= 0; i--) val = (val << 8) | p[i];
  } else {
    for (int64_t i = 0; i < len; i++) val = (val << 8) | p[i];
  }
  if (is_signed) {
    uint64_t sign_bit = UINT64_C(1) << (len * 8 - 1);
    if (val & sign_bit) {
      uint64_t mask = (UINT64_C(1) << (len * 8)) - 1;
      return -(double)((~val & mask) + 1);
    }
  }
  return (double)val;
}

int64_t ts_buf_write_var(TsArray *a, double value, double offset, double byte_len, int32_t is_signed, int32_t le) {
  int64_t off = (int64_t)offset;
  int64_t len = (int64_t)byte_len;
  int64_t n = a ? a->len : 0;
  if (len < 1 || len > 6) tsi_throw_named("RangeError", "The value of \"byteLength\" is out of range");
  if (off < 0 || off + len > n) tsi_throw_named("RangeError", "Attempt to access memory outside buffer bounds");
  (void)is_signed;
  int64_t iv = (int64_t)value;
  uint64_t u = (uint64_t)iv;
  unsigned char *p = (unsigned char *)a->data + off;
  if (le) {
    for (int64_t i = 0; i < len; i++) {
      p[i] = (unsigned char)(u & 0xFFu);
      u >>= 8;
    }
  } else {
    for (int64_t i = len - 1; i >= 0; i--) {
      p[i] = (unsigned char)(u & 0xFFu);
      u >>= 8;
    }
  }
  return off + len;
}

TsArray *ts_buf_copy_bytes_from(TsArray *view, double offset, double length) {
  int64_t total = view ? view->len : 0;
  int64_t elem = (view && view->elem_size > 0) ? view->elem_size : 1;
  int64_t off = (int64_t)offset;
  if (off < 0) off = 0;
  if (off >= total) return ts_array_new(1, 0, NULL);
  int64_t avail = total - off;
  int64_t count = (length < 0.0) ? avail : (int64_t)length;
  if (count < 0) count = 0;
  if (count > avail) count = avail;
  int64_t nbytes = count * elem;
  TsArray *out = ts_array_new(1, nbytes, NULL);
  if (nbytes > 0 && view && view->data) {
    memcpy(out->data, view->data + off * elem, (size_t)nbytes);
  }
  return out;
}
