// `node:querystring`, which is node's own query string and not the URL
// standard's.
//
// The two disagree in ways a program can see, which is why this is here beside
// `URLSearchParams` rather than being it: a repeated name becomes an array
// here and a list of pairs there, a parse answers an object with no prototype,
// and the separator and the equals sign are arguments. Express reaches for
// this one and so does most middleware written before `URL` existed.
//
// The escapes are `runtime/encoding.c`'s and are not written twice.
// `querystring.escape` is `encodeURIComponent` byte for byte, which was
// measured against node rather than assumed, so the member lowers straight to
// `ts_uri_encode`; `unescape` is that decode with node's fallback in front of
// it, which answers the input unchanged where the strict decoder would throw.
#include "buf.h"
#include "collections.h"
#include "encoding.h"
#include "rt.h"
#include "text.h"

#include <stdlib.h>
#include <string.h>

// Node's own default, which is a limit rather than an error: the thousand and
// first pair is dropped and the parse answers. A query string arrives from
// outside the program, so the bound is what stops one from deciding how much
// memory the process uses.
enum { QS_MAX_KEYS = 1000 };

// The tag bits off a pointer that carries one. Written out here as it is in
// `json.c` and `core.c` rather than shared, the encoding being three lines and
// the sharing a header that would have to name it.
static void *qs_bare(void *p) { return (void *)((uintptr_t)p & ~(uintptr_t)7); }

static int qs_slot(void *p) { return p ? tsi_unknown_slot[(uintptr_t)p & 7] : TSI_UNK_NULL; }

// The first occurrence of `needle` in `hay`, or NULL. `memmem` is a GNU
// extension the feature macros here do not promise, and a separator is one
// character in every query string anyone writes, so this is the loop rather
// than a configure test.
static const char *qs_find(const char *hay, size_t n, const char *needle, size_t k) {
  if (k == 0 || k > n) return NULL;
  for (size_t i = 0; i + k <= n; i++) {
    if (hay[i] == needle[0] && memcmp(hay + i, needle, k) == 0) return hay + i;
  }
  return NULL;
}

static int qs_hex(unsigned char c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  return -1;
}

// One token of a query string, decoded the way node decodes one: `+` is a
// space, `%XX` is the byte it spells, a malformed escape travels as the
// characters that were written, and the bytes that come out are read as UTF-8
// with each invalid subpart becoming one U+FFFD.
//
// That last step is `runtime/encoding.c`'s decoder rather than a second one:
// `%ED%A0%80` is a lone surrogate written as bytes and node answers three
// replacement characters for it, which is what the Encoding Standard's
// decoder already does.
static TsString *qs_decode(const char *d, size_t n) {
  int plain = 1;
  for (size_t i = 0; i < n; i++) {
    if (d[i] == '%' || d[i] == '+') {
      plain = 0;
      break;
    }
  }
  if (plain) {
    // Already a substring of a valid string, so the bytes are valid UTF-8 and
    // there is nothing to repair.
    char *out = tsi_bump_k(n + 1, TS_K_STR_DATA);
    memcpy(out, d, n);
    out[n] = '\0';
    return tsi_str_alloc(out, (int64_t)n);
  }
  unsigned char *bytes = malloc(n ? n : 1);
  if (!bytes) trap("out of memory decoding a query string");
  size_t k = 0;
  for (size_t i = 0; i < n;) {
    char c = d[i];
    if (c == '+') {
      bytes[k++] = ' ';
      i++;
      continue;
    }
    if (c == '%' && i + 2 < n) {
      int hi = qs_hex((unsigned char)d[i + 1]);
      int lo = qs_hex((unsigned char)d[i + 2]);
      if (hi >= 0 && lo >= 0) {
        bytes[k++] = (unsigned char)(hi << 4 | lo);
        i += 3;
        continue;
      }
    }
    bytes[k++] = (unsigned char)c;
    i++;
  }
  TsString *s = tsi_utf8_lenient(bytes, k);
  free(bytes);
  return s;
}

// `querystring.unescape`, which is `decodeURIComponent` with a fallback rather
// than a throw. Node answers `%zz` for `%zz`; the fallback is the same lenient
// decode a parse does, minus the `+`, which node's `unescape` leaves alone.
TsString *ts_qs_unescape(TsString *s) {
  const char *d = tsi_bytes(s);
  size_t n = (size_t)s->len;
  int any = 0;
  for (size_t i = 0; i < n; i++) {
    if (d[i] == '%') {
      any = 1;
      break;
    }
  }
  if (!any) {
    ts_str_dup(s);
    return s;
  }
  unsigned char *bytes = malloc(n);
  size_t k = 0;
  if (!bytes) trap("out of memory decoding a query string");
  for (size_t i = 0; i < n;) {
    if (d[i] == '%' && i + 2 < n) {
      int hi = qs_hex((unsigned char)d[i + 1]);
      int lo = qs_hex((unsigned char)d[i + 2]);
      if (hi >= 0 && lo >= 0) {
        bytes[k++] = (unsigned char)(hi << 4 | lo);
        i += 3;
        continue;
      }
    }
    bytes[k++] = (unsigned char)d[i++];
  }
  TsString *out = tsi_utf8_lenient(bytes, k);
  free(bytes);
  return out;
}

// The one place a value in the answer is built. A name seen once holds its
// string; a name seen again holds an array of every string it has had, which
// is the shape node gives it and the reason the member answers an `unknown`
// rather than a `Record<string>`.
static void qs_add(TsMap *m, TsString *key, TsString *value) {
  uint64_t *slot = ts_map_slot(m, 0, key);
  if (!slot) {
    // `ts_map_insert` takes its own reference to the key, so the caller's is
    // still the caller's and is dropped where it was made.
    slot = ts_map_insert(m, 0, key);
    void *tagged = tsi_unknown(value, TSI_UNK_STR);
    memcpy(slot, &tagged, 8);
    return;
  }
  void *held;
  memcpy(&held, slot, 8);
  void *bare = qs_bare(held);
  if (qs_slot(held) == TSI_UNK_ARR) {
    TsArray *a = bare;
    void **cell = ts_array_push_slot(a);
    void *tagged = tsi_unknown(value, TSI_UNK_STR);
    memcpy(cell, &tagged, 8);
    return;
  }
  // The second sighting, which turns the string already there into the first
  // element of an array. The reference the table held moves into the array
  // rather than being taken again and given back.
  TsArray *a = ts_array_new(8, 0, tsi_unknown_ops);
  void **first = ts_array_push_slot(a);
  memcpy(first, &held, 8);
  void **second = ts_array_push_slot(a);
  void *tagged = tsi_unknown(value, TSI_UNK_STR);
  memcpy(second, &tagged, 8);
  void *arr = tsi_unknown(a, TSI_UNK_ARR);
  memcpy(slot, &arr, 8);
}

TsMap *ts_qs_parse(TsString *s, TsString *sep, TsString *eq) {
  if (!tsi_unknown_ready()) {
    trap("the `unknown` encoding was never handed over: `ts_qs_parse` needs "
         "`Flag::UNKNOWN` in `crates/tsllvm/src/rt/querystring.rs`");
  }
  TsMap *m = ts_map_new(1, NULL, tsi_unknown_ops);
  // Node prints one of these as `[Object: null prototype] { ... }`, and a
  // program can see the difference, so the table carries the bit rather than
  // the printing guessing from the type.
  tsi_map_null_proto(m);
  const char *d = tsi_bytes(s);
  size_t n = (size_t)s->len;
  const char *sd = sep ? tsi_bytes(sep) : "&";
  size_t sn = sep ? (size_t)sep->len : 1;
  const char *ed = eq ? tsi_bytes(eq) : "=";
  size_t en = eq ? (size_t)eq->len : 1;
  // An empty separator makes the whole string one pair, which is what node
  // does rather than looping forever over a zero-width match.
  if (sn == 0) sn = n ? n + 1 : 1;
  int keys = 0;
  size_t i = 0;
  while (i <= n) {
    const char *start = d + i;
    size_t left = n - i;
    const char *at = qs_find(start, left, sd, sn);
    size_t span = at ? (size_t)(at - start) : left;
    const char *split = qs_find(start, span, ed, en);
    size_t klen = split ? (size_t)(split - start) : span;
    // An empty piece is not a pair, which is what makes `a=1&&b=2` two rather
    // than three; `=v` is one, its name being the empty string.
    if (klen > 0 || split) {
      if (keys == QS_MAX_KEYS) break;
      keys++;
      TsString *key = qs_decode(start, klen);
      TsString *val =
          split ? qs_decode(split + en, span - klen - en) : ts_str_new_lit("");
      qs_add(m, key, val);
      ts_str_drop(key);
    }
    if (!at) break;
    i += span + sn;
  }
  return m;
}

// ---------------------------------------------------------------- the writer
//
// `stringify` over an object written at the call is a sequence of appends the
// compiler emits, one per field, exactly as `JSON.stringify` is: the shape is
// known there and walking a value at run time would need a layout the runtime
// does not have. A `Record` goes through the one call at the bottom instead,
// its names being known only while it runs.

typedef struct TsQsW {
  TsBuf b;
  char sep[16], eq[16];
  size_t sep_n, eq_n;
  int fresh;
} TsQsW;

static void qs_escape_into(TsBuf *b, const char *d, size_t n) {
  static const char HEX[] = "0123456789ABCDEF";
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    if (tsi_uri_keeps(c, 1)) {
      char one = (char)c;
      tsi_buf_put(b, &one, 1);
      continue;
    }
    char esc[3] = {'%', HEX[c >> 4], HEX[c & 15]};
    tsi_buf_put(b, esc, 3);
  }
}

static void qs_key(TsQsW *w, TsString *k) {
  if (!w->fresh) tsi_buf_put(&w->b, w->sep, w->sep_n);
  w->fresh = 0;
  qs_escape_into(&w->b, tsi_bytes(k), (size_t)k->len);
  tsi_buf_put(&w->b, w->eq, w->eq_n);
}

// The separator and the equals sign are clamped to what a writer holds inline.
// Node takes any string for either; nobody writes one longer than this, and a
// bound is what keeps the writer a value rather than an allocation.
static void qs_sep_of(char *dst, size_t *dn, TsString *s, const char *fallback) {
  if (!s) {
    *dn = strlen(fallback);
    memcpy(dst, fallback, *dn);
    return;
  }
  size_t n = (size_t)s->len;
  if (n > 16) n = 16;
  memcpy(dst, tsi_bytes(s), n);
  *dn = n;
}

void *ts_qs_begin(TsString *sep, TsString *eq) {
  TsQsW *w = calloc(1, sizeof *w);
  if (!w) trap("out of memory building a query string");
  w->fresh = 1;
  qs_sep_of(w->sep, &w->sep_n, sep, "&");
  qs_sep_of(w->eq, &w->eq_n, eq, "=");
  return w;
}

// A null value is the name and the equals sign and nothing after them, which
// is what node writes for `undefined` and is what an absent optional string
// already is here.
void ts_qs_str(TsQsW *w, TsString *k, TsString *v) {
  qs_key(w, k);
  if (v) qs_escape_into(&w->b, tsi_bytes(v), (size_t)v->len);
}

void ts_qs_num(TsQsW *w, TsString *k, double v) {
  qs_key(w, k);
  char buf[32];
  int64_t n = tsi_num_to_buf(v, buf);
  // A number always escapes to itself, digits and `-` and `.` all being in the
  // unescaped set, so this skips the escaper rather than proving it again.
  tsi_buf_put(&w->b, buf, (size_t)n);
}

void ts_qs_bool(TsQsW *w, TsString *k, int32_t v) {
  qs_key(w, k);
  tsi_buf_put(&w->b, v ? "true" : "false", v ? 4u : 5u);
}

// An empty array writes nothing at all, not even its name, which is the one
// place node leaves a key out of the answer.
void ts_qs_arr_str(TsQsW *w, TsString *k, TsArray *a) {
  for (int64_t i = 0; i < a->len; i++) {
    TsString *v;
    memcpy(&v, a->data + i * 8, 8);
    ts_qs_str(w, k, v);
  }
}

// Two, because a `number[]` is held as doubles or as integers depending on
// what the program does with it, and the caller is the only side that knows
// which. The same split `ts_json_arr_f64` and `ts_json_arr_i64` are.
void ts_qs_arr_f64(TsQsW *w, TsString *k, TsArray *a) {
  for (int64_t i = 0; i < a->len; i++) {
    double v;
    memcpy(&v, a->data + i * 8, sizeof v);
    ts_qs_num(w, k, v);
  }
}

void ts_qs_arr_i64(TsQsW *w, TsString *k, TsArray *a) {
  for (int64_t i = 0; i < a->len; i++) {
    int64_t v;
    memcpy(&v, a->data + i * 8, sizeof v);
    ts_qs_num(w, k, (double)v);
  }
}

// What node writes for a value it has no spelling for: the name, the equals
// sign and nothing after it. `undefined`, `null`, an object and a symbol all
// come out this way.
void ts_qs_empty(TsQsW *w, TsString *k) { qs_key(w, k); }

TsString *ts_qs_end(void *p) {
  TsQsW *w = p;
  size_t n = w->b.len;
  char *out = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(out, w->b.data ? w->b.data : "", n);
  out[n] = '\0';
  free(w->b.data);
  free(w);
  // Every byte a writer put there is either an escape or a character the
  // unescaped set keeps, and both are ASCII, so the two lengths are one.
  return tsi_str_known(out, (int64_t)n, (int64_t)n);
}

// One tagged value, which is the only thing a `Record` can be holding: what
// `parse` answered, or a document a program built out of one.
static void qs_unknown(TsQsW *w, TsString *k, void *held) {
  if (!held) {
    ts_qs_empty(w, k);
    return;
  }
  void *bare = qs_bare(held);
  int slot = qs_slot(held);
  switch (slot) {
    case TSI_UNK_STR:
      ts_qs_str(w, k, bare);
      break;
    case TSI_UNK_NUM: {
      double v;
      memcpy(&v, bare, sizeof v);
      ts_qs_num(w, k, v);
      break;
    }
    case TSI_UNK_BOOL:
      ts_qs_bool(w, k, held == tsi_unknown_true);
      break;
    case TSI_UNK_ARR: {
      tsi_unknown_array_check(bare);
      TsArray *a = bare;
      for (int64_t i = 0; i < a->len; i++) {
        void *e;
        memcpy(&e, a->data + i * 8, 8);
        // Node flattens one level and no more: an array inside an array is a
        // value it has no spelling for, so it writes the name and stops.
        int is = qs_slot(e);
        if (is == TSI_UNK_ARR || is == TSI_UNK_REC || is == TSI_UNK_NULL) {
          ts_qs_empty(w, k);
          continue;
        }
        qs_unknown(w, k, e);
      }
      break;
    }
    default:
      ts_qs_empty(w, k);
      break;
  }
}

// A `Record<string>`, whose values need no tag read: every one of them is a
// string and the table says so.
TsString *ts_qs_stringify_str(TsMap *m, TsString *sep, TsString *eq) {
  TsQsW *w = ts_qs_begin(sep, eq);
  int64_t slots = tsi_map_slots(m);
  for (int64_t i = 0; i < slots; i++) {
    TsString *key;
    void *val;
    if (!tsi_map_at(m, i, &key, &val)) continue;
    ts_qs_str(w, key, val);
  }
  return ts_qs_end(w);
}

TsString *ts_qs_stringify(TsMap *m, TsString *sep, TsString *eq) {
  TsQsW *w = ts_qs_begin(sep, eq);
  int64_t slots = tsi_map_slots(m);
  for (int64_t i = 0; i < slots; i++) {
    TsString *key;
    void *val;
    if (!tsi_map_at(m, i, &key, &val)) continue;
    qs_unknown(w, key, val);
  }
  return ts_qs_end(w);
}
