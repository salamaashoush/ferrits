// `JSON.stringify`, as a writer the compiler drives.
//
// The compiler knows the layout of what it was handed, so what a `stringify`
// lowers to is a flat sequence of appends: the field names are constants, the
// order is the layout's, and nothing here asks a value what it is. There is no
// document built first and no dispatch per value.
//
// What this file owns instead is the punctuation. A separator, an indent and a
// colon are all decided by where the writer is rather than by what is being
// written, which is why every value call starts by paying whatever it owes.
#include "date.h"
#include "json.h"
#include "order.h"

#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <locale.h>
#include <setjmp.h>
#include <math.h>
#include "buf.h"

#include <stdlib.h>
#include <string.h>

typedef struct Json {
  TsBuf b;
  // The standard's `space`, already clamped: ten characters at most, and
  // empty for the compact form.
  char indent[11];
  int32_t indent_n;
  int32_t depth;
  // Whether the container being written has had anything in it yet, which is
  // what tells a comma from the first element and `[]` from a list.
  int32_t fresh;
  // A name was just written, so the value after it pays no separator.
  int32_t pending;
  // Whether the buffer is the one the loop keeps rather than this call's own.
  int32_t shared;
  // Whether every string that has gone in was ASCII. Everything this file
  // writes itself is, and a string's bytes are the only way anything else
  // gets in, so the answer decides whether the document's UTF-16 length is
  // its byte length or has to be scanned for.
  int32_t ascii;
  // What a separator can cost at this depth, kept rather than computed. Every
  // call reserves room for one, and working it out was a multiply on a path
  // that is otherwise two loads and a compare.
  size_t sep_cost;
  // The objects being written, outermost first, kept only for a type that can
  // hold itself: that is the one kind of value that can also hold itself in
  // fact, and node answers that with a `TypeError` naming the way round.
  struct JsonHop *path;
  int32_t path_n;
  int32_t path_cap;
  // How the next object on the path is reached: the name just written, or the
  // index where it is an element.
  TsString *hop_key;
  int64_t hop_index;
  // The document that was being written when this one began, which is one a
  // `toJSON` or a replacer started of its own.
  struct Json *outer;
} Json;

// The document being written on this thread, or none. A replacer's body is
// the program's and is handed no writer, and a list or an object it answers
// with is made plain on its way out by code that tracks the path it is on the
// way the writer's own walk does: this is how that code finds the path.
TSI_PER_THREAD(Json *, json_active_of, NULL);
#define json_active (*TSI_HERE(json_active_of))

void *ts_json_active(void) { return json_active; }

typedef struct JsonHop {
  const void *at;
  TsString *ctor;
  TsString *key;
  int64_t index;
} JsonHop;

// One buffer for the whole loop, borrowed by whichever `stringify` is running.
//
// A document is built and then copied once into the string that is its answer,
// so the buffer it was built in is scratch and there is no reason to allocate
// a new one per call: after the first few calls it is already the size the
// next document needs, and the growth stops happening at all. That is the same
// argument the HTTP server's write buffer makes, and it is worth as much here:
// a handler answering JSON does this once per request.
//
// `stringify` inside a `stringify` argument is what the flag is for. The
// nested one gets a buffer of its own rather than scribbling on the outer
// one's, which is rare enough to cost nothing and wrong enough to matter.
//
// Per thread, as a worker's loop is: two workers writing JSON at once wrote
// into one buffer.
TSI_PER_THREAD(TsBuf, shared_buf_of, {0});
TSI_PER_THREAD(int, shared_busy_of, 0);
#define shared_buf (*TSI_HERE(shared_buf_of))
#define shared_busy (*TSI_HERE(shared_busy_of))

static void json_thread_finish(void) {
  free(shared_buf.data);
  shared_buf = (TsBuf){0};
}

// Room for `need` more bytes, and the cursor to write them through.
//
// Every entry point below reserves once for its own worst case and then writes
// through a local pointer, storing the length back at the end. What it had
// before was a `put` per piece, each of which reloaded the buffer, the length
// and the capacity through a pointer the compiler could not keep in a
// register: four memory operations to write one byte. That, and not the
// walk and not the counting, was where `stringify` spent its time.
static void close_at(Json *j, char c);

// The buffer is `runtime/buf.h`'s, which `inspect.c` uses too: one growable
// run of bytes that keeps its capacity between uses. The retention is what
// the note above is about, and it now belongs to the buffer rather than to
// this file.
static inline char *reserve(Json *j, size_t need) {
  return tsi_buf_tip(&j->b, need);
}

static inline size_t sep_room(const Json *j) { return j->sep_cost; }

static inline void depth_moved(Json *j) {
  j->sep_cost = 2 + (size_t)j->indent_n * (size_t)j->depth;
}

// The comma, the newline and the indent, written through the caller's cursor.
// Every value and every name owes these unless it is the first thing in its
// container or a name has already paid.
static inline char *sep_at(Json *j, char *p) {
  if (j->pending) {
    j->pending = 0;
    return p;
  }
  if (!j->fresh) *p++ = ',';
  j->fresh = 0;
  // Indentation is what a container puts before the things inside it, so the
  // outermost value gets none: a document does not start with a newline.
  if (!j->indent_n || j->depth == 0) return p;
  *p++ = '\n';
  for (int32_t i = 0; i < j->depth; i++) {
    memcpy(p, j->indent, (size_t)j->indent_n);
    p += j->indent_n;
  }
  return p;
}

void *ts_json_begin(double space, TsString *text) {
  // From the arena, zeroed: there is one of these per `stringify`, which a
  // handler answering JSON makes once a request.
  Json *j = ts_alloc((int64_t)sizeof *j);
  j->fresh = 1;
  j->ascii = 1;
  j->outer = json_active;
  json_active = j;
  if (!shared_busy) {
    shared_busy = 1;
    j->shared = 1;
    j->b = shared_buf;
    j->b.len = 0;
  }
  if (text) {
    // The first ten characters, which for a multi-byte one is the standard's
    // count in code units and this one's in bytes. Nobody indents with an
    // astral character and the clamp is what stops it mattering.
    size_t n = (size_t)text->len;
    if (n > 10) n = 10;
    memcpy(j->indent, tsi_cstr(text), n);
    j->indent_n = (int32_t)n;
  } else if (space >= 1) {
    int32_t n = space > 10 ? 10 : (int32_t)space;
    memset(j->indent, ' ', (size_t)n);
    j->indent_n = n;
  }
  depth_moved(j);
  return j;
}

// What each byte becomes, or nothing where it travels as itself. The set is
// the quote, the backslash and everything below a space; a byte at or above
// one is passed through, so UTF-8 goes whole and DEL is not escaped, which is
// what both engines print.
static const char ESCAPES[32][8] = {
    "\\u0000", "\\u0001", "\\u0002", "\\u0003", "\\u0004", "\\u0005", "\\u0006", "\\u0007",
    "\\b",     "\\t",     "\\n",     "\\u000b", "\\f",     "\\r",     "\\u000e", "\\u000f",
    "\\u0010", "\\u0011", "\\u0012", "\\u0013", "\\u0014", "\\u0015", "\\u0016", "\\u0017",
    "\\u0018", "\\u0019", "\\u001a", "\\u001b", "\\u001c", "\\u001d", "\\u001e", "\\u001f",
};
static const unsigned char ESCAPE_LEN[32] = {
    6, 6, 6, 6, 6, 6, 6, 6, 2, 2, 2, 6, 2, 2, 6, 6,
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
};

// Sixteen bytes of a string, asked the three questions that end one.
//
// A JSON string stops at a quote, has to be decoded at a backslash, and is
// malformed at anything below a space. Asking those a byte at a time was half
// of every parse of a document made of text, which is what a feed or a set of
// records is. The compiler's vector types are SSE2 on x86-64 and NEON on
// aarch64, both baseline, so this is one compare each on either platform and
// needs neither an intrinsic header nor a runtime check for what the machine
// has.
typedef unsigned char v16 __attribute__((vector_size(16)));
#define V16(c) \
  ((v16){(c), (c), (c), (c), (c), (c), (c), (c), (c), (c), (c), (c), (c), (c), (c), (c)})

// The offset of the first byte that ends the run, or 16.
static inline int json_stop16(v16 x) {
  // A byte at or above 0x80 is not below 0x20 unsigned, so the third test
  // leaves the whole of UTF-8 alone and nothing has to be decoded to scan.
  v16 hit = (x == V16('"')) | (x == V16('\\')) | (x < V16(0x20));
  uint64_t a, b;
  memcpy(&a, &hit, 8);
  memcpy(&b, (const char *)&hit + 8, 8);
  if (a) return __builtin_ctzll(tsi_le64(a)) >> 3;
  if (b) return 8 + (__builtin_ctzll(tsi_le64(b)) >> 3);
  return 16;
}

// Eight bytes at a time, and the whole of the trick is that the answer is
// almost always no. The three tests are the standard word tricks: a byte below
// 0x20 anywhere, a byte equal to the quote, and one equal to the backslash,
// where `x ^ mask` turns the last two into the first's zero test.
#define ONES 0x0101010101010101ull
#define HIGHS 0x8080808080808080ull
static inline uint64_t has_zero(uint64_t x) { return (x - ONES) & ~x & HIGHS; }
static inline uint64_t needs_escape_word(uint64_t w) {
  return ((w - (ONES * 0x20)) & ~w & HIGHS) | has_zero(w ^ (ONES * '"')) |
         has_zero(w ^ (ONES * '\\'));
}

static inline int needs_escape_byte(unsigned char c) {
  return c < 0x20 || c == '"' || c == '\\';
}

// How many bytes at the front of `p` travel as themselves.
//
// Testing and copying used to be one loop, so a plain value was copied eight
// bytes at a time and then its tail again. Answering first and copying once is
// a single `tsi_copy_small` for the short value a document is made of.
//
// Sixteen bytes at a time where there are sixteen: the question is the reader's
// exactly, so it is `json_stop16` and not a second opinion about which bytes a
// JSON string may hold.
static inline size_t plain_run(const char *p, size_t n, int wide) {
  // A lone surrogate, which a string here holds as WTF-8 and a document has to
  // spell `\udXXX`: the one thing in a string that is not ASCII that does not
  // travel as itself. Only such a string is looked through for one.
  if (wide) {
    const unsigned char *at = memchr(p, 0xED, n);
    while (at && !(at + 1 < (const unsigned char *)p + n && at[1] >= 0xA0)) {
      at = memchr(at + 1, 0xED, (size_t)((const unsigned char *)p + n - (at + 1)));
    }
    if (at) n = (size_t)((const char *)at - p);
  }
  size_t i = 0;
  while (i + 16 <= n) {
    v16 x;
    memcpy(&x, p + i, sizeof x);
    int k = json_stop16(x);
    if (k < 16) return i + (size_t)k;
    i += 16;
  }
  while (i + 8 <= n) {
    uint64_t w;
    memcpy(&w, p + i, 8);
    if (needs_escape_word(w)) break;
    i += 8;
  }
  while (i < n && !needs_escape_byte((unsigned char)p[i])) i++;
  return i;
}

// The bytes that have to be escaped, which is the path a string with any in it
// takes and no other. It is out of line and unhurried on purpose: a document
// where this runs often is a document of escapes.
static void write_escaped_slow(Json *j, const char *p, size_t n, size_t at) {
  size_t run = 0;
  for (size_t i = at; i < n; i++) {
    unsigned char c = (unsigned char)p[i];
    int lone = c == 0xED && i + 2 < n && (unsigned char)p[i + 1] >= 0xA0;
    if (!needs_escape_byte(c) && !lone) {
      run++;
      continue;
    }
    char *o = reserve(j, run + 8);
    memcpy(o, p + i - run, run);
    o += run;
    run = 0;
    if (lone) {
      unsigned unit = 0xD000u | (((unsigned)p[i + 1] & 0x3F) << 6) | ((unsigned)p[i + 2] & 0x3F);
      o += snprintf(o, 8, "\\u%04x", unit);
      i += 2;
    } else if (c < 0x20) {
      memcpy(o, ESCAPES[c], 8);
      o += ESCAPE_LEN[c];
    } else {
      *o++ = '\\';
      *o++ = (char)c;
    }
    j->b.len = (size_t)(o - j->b.data);
  }
  char *o = reserve(j, run + 1);
  memcpy(o, p + n - run, run);
  o += run;
  *o++ = '"';
  j->b.len = (size_t)(o - j->b.data);
}

static void write_bytes(Json *j, const char *p, size_t n, int wide) {
  char *o = reserve(j, sep_room(j) + n + 2);
  o = sep_at(j, o);
  *o++ = '"';
  size_t plain = plain_run(p, n, wide);
  o = tsi_copy_small(o, p, plain);
  j->b.len = (size_t)(o - j->b.data);
  if (plain == n) {
    o = reserve(j, 1);
    *o++ = '"';
    j->b.len = (size_t)(o - j->b.data);
    return;
  }
  write_escaped_slow(j, p, n, plain);
}

// The JSON grammar's digit, which is ASCII and not the locale's.
static int raw_digit(char c) { return c >= '0' && c <= '9'; }

// Whether these bytes are one primitive JSON value with nothing around them.
//
// Not the reader, because the reader answers an `unknown` and building one
// needs the encoding the emitter hands over, which a program calling this need
// never have done. What is being checked is smaller anyway: an object and an
// array are refused by the member's own rule, so what is left is `null`, the
// two booleans, a number and a string.
static int raw_primitive(const char *p, int64_t n) {
  if (n <= 0) return 0;
  int64_t i = 0;
  if (n == 4 && memcmp(p, "null", 4) == 0) return 1;
  if (n == 4 && memcmp(p, "true", 4) == 0) return 1;
  if (n == 5 && memcmp(p, "false", 5) == 0) return 1;
  if (p[0] == '"') {
    i = 1;
    while (i < n && p[i] != '"') {
      unsigned char c = (unsigned char)p[i];
      if (c < 0x20) return 0;
      if (c == '\\') {
        if (i + 1 >= n) return 0;
        char e = p[i + 1];
        if (e == 'u') {
          if (i + 5 >= n) return 0;
          for (int k = 2; k < 6; k++) {
            char h = p[i + k];
            int ok = (h >= '0' && h <= '9') || (h >= 'a' && h <= 'f')
                     || (h >= 'A' && h <= 'F');
            if (!ok) return 0;
          }
          i += 6;
          continue;
        }
        if (!strchr("\"\\/bfnrt", e)) return 0;
        i += 2;
        continue;
      }
      i++;
    }
    return i == n - 1 && p[i] == '"';
  }
  // A number, in the grammar the standard gives: an optional sign, an integer
  // part with no leading zero, and an optional fraction and exponent.
  if (p[i] == '-') i++;
  if (i >= n || !raw_digit(p[i])) return 0;
  if (p[i] == '0') {
    i++;
  } else {
    while (i < n && raw_digit(p[i])) i++;
  }
  if (i < n && p[i] == '.') {
    i++;
    if (i >= n || !raw_digit(p[i])) return 0;
    while (i < n && raw_digit(p[i])) i++;
  }
  if (i < n && (p[i] == 'e' || p[i] == 'E')) {
    i++;
    if (i < n && (p[i] == '+' || p[i] == '-')) i++;
    if (i >= n || !raw_digit(p[i])) return 0;
    while (i < n && raw_digit(p[i])) i++;
  }
  return i == n;
}

// `JSON.rawJSON(text)`, whose whole job is the check: what comes back is the
// string itself, the brand being `Ty::RawJson` and nothing at run time.
//
// The specification takes only a primitive JSON value here, so an object or an
// array is a `SyntaxError` and so is anything with leading or trailing
// whitespace. That is not a narrowing of what the reader accepts, it is the
// member's own rule, and a program that writes `JSON.rawJSON("{}")` is told
// rather than handed a document that round-trips wrongly.
TsString *ts_json_raw_new(TsString *s) {
  int64_t n = s ? s->len : 0;
  const char *p = s ? tsi_bytes(s) : "";
  if (!raw_primitive(p, n)) {
    tsi_throw_named("SyntaxError", "Invalid value in JSON.rawJSON");
  }
  ts_str_dup(s);
  return s;
}

// The text as it stands, which is what makes a raw value raw: no quoting, no
// escaping and no reading of it as a number.
void ts_json_raw(void *w, TsString *s) {
  Json *j = w;
  if (!s) return;
  size_t n = (size_t)s->len;
  char *o = reserve(j, sep_room(j) + n);
  o = sep_at(j, o);
  memcpy(o, tsi_bytes(s), n);
  j->b.len = (size_t)(o - j->b.data) + n;
  j->ascii &= s->u16len == s->len;
}

// `JSON.stringify` of a `Date`, which node reaches through
// `Date.prototype.toJSON`: the instant as its ISO string, and `null` for one
// that is not an instant at all. `toJSON` answers null where `toISOString`
// throws, which is the one place the two differ and the reason the test is
// here rather than in `ts_date_iso`.
//
// Written at the type the way a `Buffer`'s form is, rather than by reaching a
// member: this is where the document's shape is decided.
void ts_json_date(void *w, void *p) {
  if (!p || isnan(ts_date_time(p))) {
    ts_json_null(w);
    return;
  }
  TsString *iso = ts_date_iso(p);
  ts_json_str(w, iso);
  ts_str_drop(iso);
}

void ts_json_str(void *w, TsString *s) {
  Json *j = w;
  if (!s) {
    char *o = reserve(j, sep_room(j) + 2);
    o = sep_at(j, o);
    *o++ = '"';
    *o++ = '"';
    j->b.len = (size_t)(o - j->b.data);
    return;
  }
  j->ascii &= s->u16len == s->len;
  write_bytes(j, tsi_bytes(s), (size_t)s->len, s->u16len != s->len);
}

// A number is what `String(n)` answers, which is written down once in
// `tsi_num_to_buf` and goes straight into the document here rather than
// through a string that would be allocated, copied out of and dropped. What
// JSON adds is that anything not finite is `null`.
void ts_json_num(void *w, double v) {
  Json *j = w;
  char *o = reserve(j, sep_room(j) + 40);
  o = sep_at(j, o);
  if (!isfinite(v)) {
    memcpy(o, "null", 4);
    o += 4;
  } else {
    o += tsi_num_to_buf(v, o);
  }
  j->b.len = (size_t)(o - j->b.data);
}

void ts_json_bool(void *w, int32_t v) {
  Json *j = w;
  char *o = reserve(j, sep_room(j) + 5);
  o = sep_at(j, o);
  if (v) {
    memcpy(o, "true", 4);
    o += 4;
  } else {
    memcpy(o, "false", 5);
    o += 5;
  }
  j->b.len = (size_t)(o - j->b.data);
}

// `JSON.stringify` of a value with no document, `undefined`, a function or a
// symbol inside an `unknown`, where the call is held as a `string`. node
// answers `undefined`, which a string is not, and `Response.json` throws.
_Noreturn void ts_json_absent(void);
_Noreturn void ts_json_absent(void) {
  tsi_throw_named("TypeError",
                  "Value is not JSON serializable: `JSON.stringify` answers `undefined` for it, "
                  "and this call is held as a string");
}

void ts_json_null(void *w) {
  Json *j = w;
  char *o = reserve(j, sep_room(j) + 4);
  o = sep_at(j, o);
  memcpy(o, "null", 4);
  j->b.len = (size_t)(o - j->b.data) + 4;
}

// A name, which arrives already quoted and already escaped.
//
// Every name a layout has is a constant the compiler wrote, so quoting and
// escaping it is work done once at compile time rather than once per value.
// What was here before ran the escape scan over `"id"` and `"name"` on every
// object of every document, which on a list of two hundred rows is two hundred
// scans of the same four bytes.
void ts_json_key(void *w, TsString *k) {
  Json *j = w;
  j->hop_key = k;
  size_t n = k ? (size_t)k->len : 0;
  char *o = reserve(j, sep_room(j) + n + 2);
  o = sep_at(j, o);
  if (n) {
    o = tsi_copy_small(o, tsi_bytes(k), n);
    j->ascii &= k->u16len == k->len;
  }
  *o++ = ':';
  if (j->indent_n) *o++ = ' ';
  j->b.len = (size_t)(o - j->b.data);
  j->pending = 1;
}

// A name and its value in one call, which is what a layout's field is.
//
// The compiler knows both at once, so splitting them into two calls was two
// separators computed, two reservations and two stores of the length for one
// property. These three cover what a field usually holds; anything else, and
// anything optional, still goes through `ts_json_key` and a value of its own.
static inline char *key_at(Json *j, char *o, TsString *k) {
  o = sep_at(j, o);
  size_t n = k ? (size_t)k->len : 0;
  if (n) {
    o = tsi_copy_small(o, tsi_bytes(k), n);
    j->ascii &= k->u16len == k->len;
  }
  *o++ = ':';
  if (j->indent_n) *o++ = ' ';
  return o;
}

void ts_json_field_num(void *w, TsString *k, double v) {
  Json *j = w;
  char *o = reserve(j, sep_room(j) + (size_t)(k ? k->len : 0) + 42);
  o = key_at(j, o, k);
  if (!isfinite(v)) {
    memcpy(o, "null", 4);
    o += 4;
  } else {
    o += tsi_num_to_buf(v, o);
  }
  j->b.len = (size_t)(o - j->b.data);
}

void ts_json_field_bool(void *w, TsString *k, int32_t v) {
  Json *j = w;
  char *o = reserve(j, sep_room(j) + (size_t)(k ? k->len : 0) + 7);
  o = key_at(j, o, k);
  if (v) {
    memcpy(o, "true", 4);
    o += 4;
  } else {
    memcpy(o, "false", 5);
    o += 5;
  }
  j->b.len = (size_t)(o - j->b.data);
}

void ts_json_field_str(void *w, TsString *k, TsString *v) {
  Json *j = w;
  size_t n = v ? (size_t)v->len : 0;
  if (v) j->ascii &= v->u16len == v->len;
  char *o = reserve(j, sep_room(j) + (size_t)(k ? k->len : 0) + n + 4);
  o = key_at(j, o, k);
  *o++ = '"';
  if (n) {
    const char *p = tsi_bytes(v);
    size_t plain = plain_run(p, n, v->u16len != v->len);
    o = tsi_copy_small(o, p, plain);
    j->b.len = (size_t)(o - j->b.data);
    if (plain != n) {
      write_escaped_slow(j, p, n, plain);
      return;
    }
    o = reserve(j, 1);
  }
  *o++ = '"';
  j->b.len = (size_t)(o - j->b.data);
}

// A property's name with its punctuation already in front of it.
//
// In the compact form nothing about a separator depends on the run. Whether a
// comma is owed is which field this is in the layout, and the layout is what
// the compiler is walking, so `,"name":` goes over as one literal that this
// copies: no `fresh` to consult, no `pending` to clear and no indent to lay
// out. The indented form has to work the depth out per value and keeps the
// calls above, so the call site picks between two strategies.
//
// The prefix is always a string literal the compiler wrote, which is flat by
// construction, so its bytes are where the pointer says without flattening.
static inline char *lit_at(char *o, TsString *pre) {
  return tsi_copy_small(o, pre->data, (size_t)pre->len);
}

void ts_json_lit_num(void *w, TsString *pre, double v) {
  Json *j = w;
  char *o = reserve(j, (size_t)pre->len + TS_NUM_BUF + 8);
  o = lit_at(o, pre);
  if (!isfinite(v)) {
    memcpy(o, "null", 4);
    o += 4;
  } else {
    o += tsi_num_to_buf(v, o);
  }
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = 0;
}

void ts_json_lit_bool(void *w, TsString *pre, int32_t v) {
  Json *j = w;
  char *o = reserve(j, (size_t)pre->len + 8);
  o = lit_at(o, pre);
  if (v) {
    memcpy(o, "true", 4);
    o += 4;
  } else {
    memcpy(o, "false", 5);
    o += 5;
  }
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = 0;
}

void ts_json_lit_str(void *w, TsString *pre, TsString *v) {
  Json *j = w;
  size_t n = v ? (size_t)v->len : 0;
  char *o = reserve(j, (size_t)pre->len + n + 4);
  o = lit_at(o, pre);
  *o++ = '"';
  if (n) {
    j->ascii &= v->u16len == v->len;
    const char *p = tsi_bytes(v);
    size_t plain = plain_run(p, n, v->u16len != v->len);
    o = tsi_copy_small(o, p, plain);
    j->b.len = (size_t)(o - j->b.data);
    if (plain != n) {
      write_escaped_slow(j, p, n, plain);
      j->fresh = 0;
      return;
    }
    o = reserve(j, 1);
  }
  *o++ = '"';
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = 0;
}

// The name on its own, for a field whose value is not a scalar: an array, a
// nested object, or an optional that has to be tested first.
// A property name that is only known at run time, which is what a record's
// keys are.
//
// `ts_json_key` takes a name the compiler already quoted, because a layout's
// field names are constants and quoting them again per document would be work
// with one answer. A record has no such constant, so this is the same write
// with the quoting and escaping done here.
void ts_json_key_str(void *w, TsString *k) {
  Json *j = w;
  j->hop_key = k;
  ts_json_str(w, k);
  char *o = reserve(j, 2);
  *o++ = ':';
  if (j->indent_n) *o++ = ' ';
  j->b.len = (size_t)(o - j->b.data);
  j->pending = 1;
}

void ts_json_lit_key(void *w, TsString *pre) {
  Json *j = w;
  j->hop_key = pre;
  char *o = reserve(j, (size_t)pre->len);
  o = lit_at(o, pre);
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = 0;
  j->pending = 1;
}

// A whole array of scalars in one call.
//
// The compiler knows the element type, so a list of numbers or of strings is
// one call rather than an open, a call per element and a close. On a document
// whose rows carry a handful of tags that is most of the calls it makes, and
// the reservation happens once for the lot rather than once per element.
void ts_json_arr_f64(void *w, TsArray *a) {
  Json *j = w;
  int64_t n = a ? a->len : 0;
  char *o = reserve(j, sep_room(j) + 2 + (size_t)n * 42);
  o = sep_at(j, o);
  *o++ = '[';
  j->depth++;
  depth_moved(j);
  for (int64_t i = 0; i < n; i++) {
    if (i) *o++ = ',';
    if (j->indent_n) {
      *o++ = '\n';
      for (int32_t d = 0; d < j->depth; d++) {
        memcpy(o, j->indent, (size_t)j->indent_n);
        o += j->indent_n;
      }
    }
    double v;
    memcpy(&v, a->data + i * 8, sizeof v);
    if (!isfinite(v)) {
      memcpy(o, "null", 4);
      o += 4;
    } else {
      o += tsi_num_to_buf(v, o);
    }
  }
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = n == 0;
  close_at(j, ']');
}

void ts_json_arr_i64(void *w, TsArray *a) {
  Json *j = w;
  int64_t n = a ? a->len : 0;
  char *o = reserve(j, sep_room(j) + 2 + (size_t)n * 42);
  o = sep_at(j, o);
  *o++ = '[';
  j->depth++;
  depth_moved(j);
  for (int64_t i = 0; i < n; i++) {
    if (i) *o++ = ',';
    if (j->indent_n) {
      *o++ = '\n';
      for (int32_t d = 0; d < j->depth; d++) {
        memcpy(o, j->indent, (size_t)j->indent_n);
        o += j->indent_n;
      }
    }
    int64_t v;
    memcpy(&v, a->data + i * 8, sizeof v);
    if (v < 0) {
      *o++ = '-';
      o += tsi_uint_to_buf((uint64_t)-v, o);
    } else {
      o += tsi_uint_to_buf((uint64_t)v, o);
    }
  }
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = n == 0;
  close_at(j, ']');
}

// A whole array of strings in one call, the way the numeric ones already go.
//
// This dispatched into `ts_json_str` per element, so every tag in every row
// paid its own reservation, its own separator decision and its own store of
// the length. On the benchmark document that array was a quarter of the run.
void ts_json_arr_str(void *w, TsArray *a) {
  Json *j = w;
  int64_t n = a ? a->len : 0;
  size_t bytes = 0;
  for (int64_t i = 0; i < n; i++) {
    TsString *s = ts_load_ptr(a->data + i * TS_PTR);
    if (s) bytes += (size_t)s->len;
  }
  // What one element can owe: its separator at the depth inside this array,
  // its two quotes and its comma.
  size_t per = (size_t)j->indent_n * (size_t)(j->depth + 1) + 4;
  char *o = reserve(j, sep_room(j) + 2 + (size_t)n * per + bytes);
  o = sep_at(j, o);
  *o++ = '[';
  j->depth++;
  depth_moved(j);
  // Whether there is an indent is fixed for the whole array, so it is tested
  // here rather than once per element.
  int32_t wide = j->indent_n;
  for (int64_t i = 0; i < n; i++) {
    TsString *s = ts_load_ptr(a->data + i * TS_PTR);
    if (i) *o++ = ',';
    if (wide) {
      *o++ = '\n';
      for (int32_t d = 0; d < j->depth; d++) {
        memcpy(o, j->indent, (size_t)wide);
        o += wide;
      }
    }
    *o++ = '"';
    size_t m = s ? (size_t)s->len : 0;
    if (m) {
      j->ascii &= s->u16len == s->len;
      const char *p = tsi_bytes(s);
      size_t plain = plain_run(p, m, s->u16len != s->len);
      o = tsi_copy_small(o, p, plain);
      if (plain != m) {
        // The slow writer reserves for itself and closes the quote, so the
        // cursor and what is left to reserve both have to be taken again.
        j->b.len = (size_t)(o - j->b.data);
        write_escaped_slow(j, p, m, plain);
        o = reserve(j, (size_t)(n - i) * per + bytes + 1);
        continue;
      }
    }
    *o++ = '"';
  }
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = n == 0;
  close_at(j, ']');
}

// The name a typed array's element has, which is its index as decimal and the
// one name the compiler cannot have written down. That is what makes
// `JSON.stringify(bytes)` an object rather than an array, which surprises
// people and is what both engines do.
void ts_json_index(void *w, double i) {
  Json *j = w;
  char name[40];
  int64_t n = tsi_num_to_buf(i, name);
  char *o = reserve(j, sep_room(j) + (size_t)n + 4);
  o = sep_at(j, o);
  *o++ = '"';
  memcpy(o, name, (size_t)n);
  o += n;
  *o++ = '"';
  *o++ = ':';
  if (j->indent_n) *o++ = ' ';
  j->b.len = (size_t)(o - j->b.data);
  j->pending = 1;
}

static void open_at(Json *j, char c) {
  char *o = reserve(j, sep_room(j) + 1);
  o = sep_at(j, o);
  *o++ = c;
  j->b.len = (size_t)(o - j->b.data);
  j->depth++;
  depth_moved(j);
  j->fresh = 1;
}

// An empty container is two characters with nothing between them, whatever the
// indentation is: the newline is owed by a first element that never came.
static void close_at(Json *j, char c) {
  j->depth--;
  depth_moved(j);
  char *o = reserve(j, sep_room(j) + 1);
  if (!j->fresh && j->indent_n) {
    *o++ = '\n';
    for (int32_t i = 0; i < j->depth; i++) {
      memcpy(o, j->indent, (size_t)j->indent_n);
      o += j->indent_n;
    }
  }
  *o++ = c;
  j->b.len = (size_t)(o - j->b.data);
  j->fresh = 0;
}

void ts_json_obj_open(void *w) { open_at(w, '{'); }
void ts_json_obj_close(void *w) { close_at(w, '}'); }
void ts_json_arr_open(void *w) { open_at(w, '['); }
void ts_json_arr_close(void *w) { close_at(w, ']'); }

// The writer let go, its buffer handed back to the loop where it was the
// loop's: what ending a document does, and what stopping half way through one
// has to do as well.
static void json_writer_free(Json *j) {
  if (json_active == j) json_active = j->outer;
  if (j->shared) {
    // Hand the buffer back to the loop with whatever capacity it reached.
    if (!shared_buf.data && j->b.data) tsi_thread_finisher(json_thread_finish);
    shared_buf = j->b;
    shared_busy = 0;
  } else {
    free(j->b.data);
  }
  free(j->path);
  ts_free(j, (int64_t)sizeof *j);
}

TsString *ts_json_end(void *w) {
  Json *j = w;
  char *b = tsi_bump_k(j->b.len + 1, TS_K_STR_DATA);
  memcpy(b, j->b.data, j->b.len);
  b[j->b.len] = '\0';
  // A document of ASCII has a UTF-16 length equal to its byte length, and
  // `tsi_str_alloc` would prove that by reading all twenty-seven kilobytes of
  // it again. Only a string that went in carrying non-ASCII can make it false.
  TsString *out = j->ascii ? tsi_str_known(b, (int64_t)j->b.len, (int64_t)j->b.len)
                           : tsi_str_alloc(b, (int64_t)j->b.len);
  json_writer_free(j);
  return out;
}

// What a `Date` is to a replacer: what its `toJSON` answers, which is the ISO
// string, or `null` for an instant that is not one.
void *ts_json_date_unknown(void *p) {
  if (!p || isnan(ts_date_time(p))) return tsi_unknown(tsi_null, TSI_UNK_NULL);
  return tsi_unknown(ts_date_iso(p), TSI_UNK_STR);
}

// ------------------------------------------------ what a writer stops on
//
// Two values have no document: one that holds itself, and a `BigInt`. Both are
// a `TypeError` in node and both leave a writer half way through one, so the
// writer goes back first.

static void json_hop(char **o, char *stop, TsString *key, int64_t index) {
  if (!key) {
    *o += snprintf(*o, (size_t)(stop - *o), "index %lld", (long long)index);
    return;
  }
  // The name as it was written, which is quoted and may carry the separator
  // in front and the colon behind: what is between the quotes is the name.
  const char *from = tsi_bytes(key);
  const char *to = from + key->len;
  const char *open = memchr(from, '"', (size_t)key->len);
  if (open) {
    from = open + 1;
    while (to > from && to[-1] != '"') to--;
    if (to > from) to--;
  }
  *o += snprintf(*o, (size_t)(stop - *o), "property '%.*s'", (int)(to - from), from);
}

[[noreturn]] static void json_circular(Json *j, int32_t start) {
  char msg[1024];
  char *o = msg;
  char *stop = msg + sizeof msg;
  TsString *ctor = j->path[start].ctor;
  o += snprintf(o, (size_t)(stop - o),
                "Converting circular structure to JSON\n    --> starting at object with constructor '%.*s'",
                (int)ctor->len, tsi_bytes(ctor));
  // V8 shows the first two hops and the last, and says so where it left any out.
  int32_t at = start + 1;
  for (; at < j->path_n && at - (start + 1) < 2; at++) {
    o += snprintf(o, (size_t)(stop - o), "\n    |     ");
    json_hop(&o, stop, j->path[at].key, j->path[at].index);
    o += snprintf(o, (size_t)(stop - o), " -> object with constructor '%.*s'",
                  (int)j->path[at].ctor->len, tsi_bytes(j->path[at].ctor));
  }
  if (j->path_n > at + 1) {
    o += snprintf(o, (size_t)(stop - o), "\n    |     ...");
    at = j->path_n - 1;
  }
  for (; at < j->path_n; at++) {
    o += snprintf(o, (size_t)(stop - o), "\n    |     ");
    json_hop(&o, stop, j->path[at].key, j->path[at].index);
    o += snprintf(o, (size_t)(stop - o), " -> object with constructor '%.*s'",
                  (int)j->path[at].ctor->len, tsi_bytes(j->path[at].ctor));
  }
  o += snprintf(o, (size_t)(stop - o), "\n    --- ");
  json_hop(&o, stop, j->hop_key, j->hop_index);
  snprintf(o, (size_t)(stop - o), " closes the circle");
  json_writer_free(j);
  tsi_throw_named("TypeError", msg);
}

// How deep a writer emitted for a type that holds itself goes, which is the
// machine's stack as it is for the reader of one. Past it is what V8 says of
// its own stack, and not a fault.
#if defined(__wasm__)
#define TSI_JSON_WRITE_DEPTH 2000
#else
#define TSI_JSON_WRITE_DEPTH 20000
#endif

// With no document being written there is no path to be on: a replacer
// called by the program itself, outside any `stringify`.
void ts_json_enter(void *w, void *object, TsString *ctor) {
  Json *j = w;
  if (!j) return;
  for (int32_t i = 0; i < j->path_n; i++) {
    if (j->path[i].at == object) json_circular(j, i);
  }
  if (j->path_n == TSI_JSON_WRITE_DEPTH) {
    json_writer_free(j);
    tsi_throw_named("RangeError", "Maximum call stack size exceeded");
  }
  if (j->path_n == j->path_cap) {
    int32_t cap = j->path_cap ? j->path_cap * 2 : 16;
    JsonHop *path = realloc(j->path, sizeof(JsonHop) * (size_t)cap);
    if (!path) trap("out of memory building JSON");
    j->path = path;
    j->path_cap = cap;
  }
  j->path[j->path_n++] = (JsonHop){object, ctor, j->hop_key, j->hop_index};
}

void ts_json_leave(void *w) {
  Json *j = w;
  if (j) j->path_n--;
}

void ts_json_at(void *w, int64_t index) {
  Json *j = w;
  if (!j) return;
  j->hop_key = NULL;
  j->hop_index = index;
}

[[noreturn]] void ts_json_bigint(void *w) {
  if (w) json_writer_free(w);
  tsi_throw_named("TypeError", "Do not know how to serialize a BigInt");
}

// ------------------------------------------------------------ JSON.parse
//
// The reader, which is the half the type information cannot pay for. The
// writer above walks a layout the compiler knows; a document's shape is not
// known until it has been read, so what comes back is an `unknown`: the six
// shapes `ty::unknown_members` names, held as a pointer whose low three bits
// say which. `rt.h` carries the encoding and `ts_set_unknown_layout` is where
// the tags arrive from.
//
// What it can still do is read the bytes where they lie, which is what the
// HTTP server does with a request. A string with no escape in it is a view
// over the document rather than a copy, so a body of a few kilobytes is one
// buffer however many strings come out of it.
//
// Containers are an explicit stack rather than recursion. `[[[[[...` is what a
// hostile body looks like and it is a stack overflow in a recursive descent
// parser, so reading one costs a frame in an array this owns rather than one
// on the C stack.
//
// What is still recursive is letting the document go: releasing an `unknown`
// runs the member's release, and for an array or a record that is the
// runtime's, which walks back into it. So a document nested past
// TSI_JSON_MAX_DEPTH is refused rather than read, because reading it would
// segfault several statements later at a place with nothing to do with JSON.
// Node and bun both accept a million, having a collector rather than counts;
// this is the one number in the file that is ours and not theirs, and
// `ROADMAP.md` says so. Ten thousand is four hundred times the deepest
// document anything sends and a fortieth of what the smallest stack here
// survives.

#define TSI_JSON_MAX_DEPTH 10000

typedef struct {
  // The `TsArray` or `TsMap` being filled.
  void *box;
  // Parallel source tree container when parsing for a reviver with context.
  void *src_box;
  // The property name read but not yet stored, which is the one thing a
  // half-built object holds that is not in the box.
  TsString *key;
  int32_t is_obj;
} JsonFrame;

typedef struct {
  const char *base;
  const char *p;
  const char *end;
  // The document, kept as the owner of every string borrowed out of it.
  TsString *src;
  JsonFrame *st;
  int64_t n;
  int64_t cap;
  // Where to go instead of throwing, for the caller that has to answer rather
  // than raise: `res.json()` rejects where `JSON.parse` throws, and the two are
  // the same walk over the same bytes. Null for the throwing entry, which is
  // every other caller.
  //
  // It is safe because `json_fail` releases the reader before it leaves, so
  // there is nothing half-built for the jump to strand.
  jmp_buf *bail;
  char *bail_msg;
  size_t bail_cap;
  // Nesting that far needs no allocation, which is every document anything
  // sends.
  JsonFrame small[32];
} JsonR;

static void json_release(JsonR *r) {
  for (int64_t i = 0; i < r->n; i++) {
    JsonFrame *f = &r->st[i];
    if (f->is_obj) {
      ts_map_drop(f->box);
      if (f->src_box) ts_map_drop(f->src_box);
      if (f->key) ts_str_drop(f->key);
    } else {
      ts_array_drop(f->box);
      if (f->src_box) ts_array_drop(f->src_box);
    }
  }
  r->n = 0;
  if (r->st != r->small) free(r->st);
  r->st = r->small;
}

// The UTF-16 offset of a byte offset. Every position in these messages is one:
// node's are V8's, and V8 indexes a string by code unit.
static int64_t json_u16(const JsonR *r, const char *at) {
  return u16_len_of(r->base, at - r->base);
}

// The byte a UTF-16 offset names, for slicing the window a message quotes.
static const char *json_at_u16(const JsonR *r, int64_t want) {
  const char *p = r->base;
  int64_t u = 0;
  while (p < r->end && u < want) {
    int adv = utf8_adv((unsigned char)*p);
    u += adv == 4 ? 2 : 1;
    p += adv;
  }
  return p;
}

static void json_open_release(void);

[[noreturn]] static void json_fail(JsonR *r, const char *msg) {
  json_release(r);
  json_open_release();
  if (r->bail) {
    snprintf(r->bail_msg, r->bail_cap, "%s", msg);
    longjmp(*r->bail, 1);
  }
  tsi_throw_named("SyntaxError", msg);
}

// The one refusal that is not about the document's syntax. `RangeError` is
// what V8 names every limit it has, including the call depth this one stands
// in for.
[[noreturn]] static void json_deep(JsonR *r, int limit) {
  json_release(r);
  json_open_release();
  char msg[64];
  snprintf(msg, sizeof msg, "JSON.parse: nesting deeper than %d", limit);
  tsi_throw_named("RangeError", msg);
}

// A message that names where it happened, which is most of them. The line is
// the newlines before the position and the column the code units since the
// last one, both one-based, exactly as node prints them.
//
// `what` is the whole of the sentence before the position, because one of
// node's does not end in "in JSON": the one about what follows a document
// already says "after JSON" and reads wrongly with a second one appended.
[[noreturn]] static void json_at(JsonR *r, const char *at, const char *what) {
  int64_t pos = json_u16(r, at);
  int64_t line = 1;
  const char *sol = r->base;
  for (const char *q = r->base; q < at; q++) {
    if (*q == '\n') {
      line++;
      sol = q + 1;
    }
  }
  int64_t col = pos - json_u16(r, sol) + 1;
  char buf[192];
  snprintf(buf, sizeof buf, "%s at position %lld (line %lld column %lld)", what,
           (long long)pos, (long long)line, (long long)col);
  json_fail(r, buf);
}

// The other family, which quotes the document instead of pointing into it.
//
// Twenty code units or fewer and the whole of it is shown; past that it is ten
// either side of the offending character, with an ellipsis on each side that
// was cut. `undefined`, `Infinity` and `NaN` are the three V8 names outright,
// because `JSON.parse(String(x))` on one of them is the mistake this message
// exists for.
[[noreturn]] static void json_token(JsonR *r, const char *at) {
  int64_t len = r->src->u16len;
  int64_t pos = json_u16(r, at);
  const char *from = r->base;
  const char *to = r->end;
  int lead = 0, trail = 0;
  if (len > 20) {
    lead = pos >= 10;
    trail = pos + 10 < len;
    from = json_at_u16(r, pos - 10 < 0 ? 0 : pos - 10);
    to = json_at_u16(r, pos + 10);
  }
  int64_t span = to - from;
  if (span > 96) span = 96;

  char buf[256];
  int64_t whole = r->end - r->base;
  if (whole == 9 && memcmp(r->base, "undefined", 9) == 0) {
    snprintf(buf, sizeof buf, "\"undefined\" is not valid JSON");
  } else if (whole == 8 && memcmp(r->base, "Infinity", 8) == 0) {
    snprintf(buf, sizeof buf, "\"Infinity\" is not valid JSON");
  } else if (whole == 3 && memcmp(r->base, "NaN", 3) == 0) {
    snprintf(buf, sizeof buf, "\"NaN\" is not valid JSON");
  } else {
    int adv = at < r->end ? utf8_adv((unsigned char)*at) : 1;
    if (at + adv > r->end) adv = (int)(r->end - at);
    snprintf(buf, sizeof buf, "Unexpected token '%.*s', %s\"%.*s\"%s is not valid JSON", adv,
             at, lead ? "..." : "", (int)span, from, trail ? "..." : "");
  }
  json_fail(r, buf);
}

static inline int json_ws(char c) {
  return c == ' ' || c == '\t' || c == '\n' || c == '\r';
}

static inline void json_skip(JsonR *r) {
  while (r->p < r->end && json_ws(*r->p)) r->p++;
}

// The exact powers of ten, which is what makes the fast path correct rather
// than close: every one of these is a double with no rounding in it, so a
// significand under 2^53 times one of them is a single rounding and therefore
// the answer `strtod` would have given.
static const double JSON_POW10[23] = {
    1e0,  1e1,  1e2,  1e3,  1e4,  1e5,  1e6,  1e7,  1e8,  1e9,  1e10, 1e11,
    1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22};

// The last resort, which nothing on a hot path reaches: `tsi_dec_to_double`
// answers every number whose significand fits in sixty-four bits, and only a
// longer one whose dropped digits decide the last bit gets here.
//
// `strtod` reads the decimal point out of the process's locale, and
// `ts_init_argv` calls `setlocale`, so under a locale that spells it with a
// comma the token has to be written the way that locale reads it. A document
// does not care what the user's locale is; `strtod` does.
static double json_strtod(const char *from, const char *to) {
  char stack[128];
  size_t n = (size_t)(to - from);
  char *buf = n + 1 <= sizeof stack ? stack : xalloc(n + 1);
  memcpy(buf, from, n);
  buf[n] = '\0';
  char point = *localeconv()->decimal_point;
  if (point != '.') {
    for (size_t i = 0; i < n; i++)
      if (buf[i] == '.') buf[i] = point;
  }
  double v = strtod(buf, NULL);
  if (buf != stack) free(buf);
  return v;
}

static double json_number(JsonR *r) {
  const char *start = r->p;
  const char *p = start;
  int neg = 0;
  if (*p == '-') {
    p++;
    if (p == r->end || *p < '0' || *p > '9') {
      r->p = p;
      json_at(r, p, "No number after minus sign in JSON");
    }
    neg = 1;
  }
  uint64_t sig = 0;
  int nd = 0;
  int64_t exp10 = 0;
  int truncated = 0;
  if (*p == '0') {
    p++;
    // A second digit after a leading zero is not a number the grammar has, and
    // node reports it at the digit rather than at the zero.
    if (p < r->end && *p >= '0' && *p <= '9') {
      r->p = p;
      json_at(r, p, "Unexpected number in JSON");
    }
  } else {
    while (p < r->end && *p >= '0' && *p <= '9') {
      if (nd < 19) {
        sig = sig * 10 + (uint64_t)(*p - '0');
        nd++;
      } else {
        exp10++;
        truncated |= *p != '0';
      }
      p++;
    }
  }
  if (p < r->end && *p == '.') {
    p++;
    if (p == r->end || *p < '0' || *p > '9') {
      r->p = p;
      json_at(r, p, "Unterminated fractional number in JSON");
    }
    while (p < r->end && *p >= '0' && *p <= '9') {
      if (nd < 19) {
        sig = sig * 10 + (uint64_t)(*p - '0');
        // A zero before the first significant digit shifts the point without
        // being a digit of the answer, which is what `0.0001` is.
        if (sig) nd++;
        exp10--;
      } else {
        truncated |= *p != '0';
      }
      p++;
    }
  }
  if (p < r->end && (*p == 'e' || *p == 'E')) {
    p++;
    int esign = 1;
    if (p < r->end && (*p == '+' || *p == '-')) {
      esign = *p == '-' ? -1 : 1;
      p++;
    }
    if (p == r->end || *p < '0' || *p > '9') {
      r->p = p;
      json_at(r, p, "Exponent part is missing a number in JSON");
    }
    int64_t e = 0;
    while (p < r->end && *p >= '0' && *p <= '9') {
      if (e < 100000) e = e * 10 + (*p - '0');
      p++;
    }
    exp10 += esign * e;
  }
  r->p = p;

  // Clinger's exact case first, which is most numbers a document holds: a
  // significand a double can hold outright times a power of ten a double can
  // hold outright is one rounding and so is the answer. It is two
  // instructions where the general case is a multiply and a table lookup.
  if (!truncated && sig < (1ull << 53)) {
    if (exp10 == 0) return neg ? -(double)sig : (double)sig;
    if (exp10 > 0 && exp10 <= 22) {
      double v = (double)sig * JSON_POW10[exp10];
      return neg ? -v : v;
    }
    if (exp10 < 0 && exp10 >= -22) {
      double v = (double)sig / JSON_POW10[-exp10];
      return neg ? -v : v;
    }
  }
  double v;
  if (tsi_dec_to_double(sig, exp10, truncated, &v)) return neg ? -v : v;
  // Two doubles are still possible, which needs an exact answer rather than a
  // near one. `strtod` is that, and it is reached by about one number in a
  // million: a significand of more than nineteen digits whose twentieth
  // decides the last bit.
  return json_strtod(start, p);
}

// A string over the document's own bytes rather than a copy of them.
//
// `data[len]` is the closing quote, which is what `tsi_cstr` needs to be able
// to read, and the owner is kept alive for as long as the view is. Reading a
// body of a few kilobytes therefore costs one buffer however many strings come
// out of it.
static TsString *json_view(JsonR *r, const char *from, int64_t n, int ascii) {
  TsString *v = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
  v->pad_ = 0;
  v->rc = 1;
  v->kind = TS_STR_VIEW;
  v->len = n;
  v->data = from;
  v->left = r->src;
  ts_str_dup(r->src);
  v->right = NULL;
  v->u16len = ascii ? n : u16_len_of(from, n);
  v->hash = 0;
  return v;
}

// One `\uXXXX`, answering the code point or -1 with `bad` set to which of the
// four stopped it. Node reports the first character that is not a hexadecimal
// digit, and the end of the string counts as one.
static int32_t json_hex4(const char *p, const char *end, int *bad) {
  int32_t v = 0;
  for (int i = 0; i < 4; i++) {
    if (p + i >= end) {
      *bad = i;
      return -1;
    }
    char c = p[i];
    int d;
    if (c >= '0' && c <= '9') d = c - '0';
    else if (c >= 'a' && c <= 'f') d = c - 'a' + 10;
    else if (c >= 'A' && c <= 'F') d = c - 'A' + 10;
    else {
      *bad = i;
      return -1;
    }
    v = v * 16 + d;
  }
  return v;
}

// The escaped case, which is out of line because most strings have none: the
// scan above proved that in one pass and this one rebuilds only the strings
// that need it.
//
// What it is not is a loop over code points. Everything between two escapes
// goes over in one piece, found by `memchr` and copied by `memcpy`, both of
// which are the C library's vector routines; a string with one escape in it
// is otherwise two `memcpy`s. Walking it a code point at a time was a tenth
// of every parse of a document that quotes anything, which is most of them.
// A mistake in an escape, with the buffer the string was being built in given
// back first: the error is thrown, and a `try` around the parse would keep the
// program running with the buffer lost.
[[noreturn]] static void json_escape_fail(JsonR *r, const char *at, const char *what, char *out,
                                          size_t cap) {
  tsi_bump_free(out, cap);
  json_at(r, at, what);
}

static TsString *json_string_escaped(JsonR *r, const char *from, const char *quote) {
  // Every escape shrinks except `\uXXXX` for an astral pair, which is twelve
  // bytes in and four out, so the source length is an upper bound.
  size_t cap = (size_t)(quote - from) + 1;
  char *out = tsi_bump_k(cap, TS_K_STR_DATA);
  char *o = out;
  int64_t u16 = 0;
  const char *p = from;
  while (p < quote) {
    if (*p != '\\') {
      const char *next = memchr(p, '\\', (size_t)(quote - p));
      const char *stop = next ? next : quote;
      size_t n = (size_t)(stop - p);
      memcpy(o, p, n);
      u16 += u16_len_of(p, (int64_t)n);
      o += n;
      p = stop;
      continue;
    }
    {
      p++;
      if (p >= quote) json_escape_fail(r, p, "Bad escaped character in JSON", out, cap);
      char e = *p++;
      char lit = 0;
      switch (e) {
        case '"': lit = '"'; break;
        case '\\': lit = '\\'; break;
        case '/': lit = '/'; break;
        case 'b': lit = '\b'; break;
        case 'f': lit = '\f'; break;
        case 'n': lit = '\n'; break;
        case 'r': lit = '\r'; break;
        case 't': lit = '\t'; break;
        case 'u': {
          int bad = 0;
          int32_t cp = json_hex4(p, quote, &bad);
          if (cp < 0) json_escape_fail(r, p + bad, "Bad Unicode escape in JSON", out, cap);
          p += 4;
          if (cp >= 0xD800 && cp <= 0xDBFF && quote - p >= 6 && p[0] == '\\' && p[1] == 'u') {
            int32_t lo = json_hex4(p + 2, quote, &bad);
            if (lo >= 0xDC00 && lo <= 0xDFFF) {
              cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
              p += 6;
            }
          }
          // A surrogate that never found its pair is kept as the code unit it
          // is, in the three bytes WTF-8 spells one with: `split("")` makes
          // the same string, `isWellFormed` answers for it, and the writer
          // above spells it back out as the escape it came in as.
          if (cp >= 0xD800 && cp <= 0xDFFF) {
            *o++ = (char)0xED;
            *o++ = (char)(0x80 | ((cp >> 6) & 0x3F));
            *o++ = (char)(0x80 | (cp & 0x3F));
            u16++;
            continue;
          }
          u16 += cp > 0xFFFF ? 2 : 1;
          o += tsi_utf8_encode((uint32_t)cp, o);
          continue;
        }
        default:
          json_escape_fail(r, p - 1, "Bad escaped character in JSON", out, cap);
      }
      *o++ = lit;
      u16++;
    }
  }
  *o = '\0';
  return tsi_str_from_buf(out, cap, o - out, u16);
}

// Object names, interned into a table that is never emptied.
//
// A document is a list of records with the same names in every one of them:
// fifty rows of seven fields is three hundred and fifty names read as three
// hundred and fifty strings, three hundred and fifty hashes and three hundred
// and fifty releases, for seven distinct pieces of text. V8 internalises them
// and this is the same move.
//
// Every entry is persistent, so retaining one is nothing, releasing one is
// nothing, and the hash it arrives with is the one the table wanted. The
// mapping is direct and the first name in a slot keeps it: a name that
// collides is read as an ordinary view, which costs that name what it always
// cost. Nothing is ever replaced, so what this holds is bounded by the table
// and is a constant rather than a leak — which is the thing `tests/leaks/`
// measures and would otherwise report.
#define TSI_KEY_SLOTS 1024
#define TSI_KEY_MAX 48
static TsString *tsi_keys[TSI_KEY_SLOTS];

// Two names, where both are short. A property name is four to eight bytes and
// `memcmp` of a length nothing can see is a call into the C library that costs
// more than the bytes do; two overlapping loads cover everything up to sixteen,
// which is nearly every name there is.
static inline int json_same(const char *a, const char *b, int64_t n) {
  if (n > 16) return memcmp(a, b, (size_t)n) == 0;
  if (n >= 8) {
    uint64_t x, y, x2, y2;
    memcpy(&x, a, 8);
    memcpy(&y, b, 8);
    memcpy(&x2, a + n - 8, 8);
    memcpy(&y2, b + n - 8, 8);
    return x == y && x2 == y2;
  }
  if (n >= 4) {
    uint32_t x, y, x2, y2;
    memcpy(&x, a, 4);
    memcpy(&y, b, 4);
    memcpy(&x2, a + n - 4, 4);
    memcpy(&y2, b + n - 4, 4);
    return x == y && x2 == y2;
  }
  for (int64_t i = 0; i < n; i++)
    if (a[i] != b[i]) return 0;
  return 1;
}

static TsString *json_intern(const char *p, int64_t n, uint32_t h) {
  TsString **slot = &tsi_keys[h & (TSI_KEY_SLOTS - 1)];
  // Every thread parses through one table, so a name is published whole
  // and a thread that lost the race to fill a slot reads the winner's.
  TsString *have = __atomic_load_n(slot, __ATOMIC_ACQUIRE);
  if (have) {
    if (have->len == n && (uint32_t)have->hash == h && json_same(have->data, p, n)) {
      return have;
    }
    return NULL;
  }
  char *bytes = tsi_xalloc_k((size_t)n + 1, TS_K_STR_DATA);
  memcpy(bytes, p, (size_t)n);
  bytes[n] = '\0';
  TsString *s = tsi_xalloc_k(sizeof(TsString), TS_K_STR_HDR);
  s->pad_ = 0;
  s->rc = TS_RC_PERSISTENT;
  s->kind = TS_STR_FLAT;
  s->len = n;
  s->data = bytes;
  s->left = NULL;
  s->right = NULL;
  s->u16len = n;
  s->hash = (int32_t)h;
  TsString *empty = NULL;
  if (!__atomic_compare_exchange_n(slot, &empty, s, false, __ATOMIC_RELEASE, __ATOMIC_ACQUIRE)) {
    free(bytes);
    free(s);
    tsi_stat_release((size_t)n + 1 + sizeof(TsString));
    return empty->len == n && (uint32_t)empty->hash == h && json_same(empty->data, p, n) ? empty : NULL;
  }
  return s;
}

// A string, from the byte after the opening quote.
//
// The scan proves three things at once: where the closing quote is, whether
// anything in between has to be decoded, and whether the bytes are ASCII. A
// string with no escape in it is then a view over the document, which is what
// makes reading a body cost one buffer rather than one per field.
//
// `key` asks for two more things, because a name is not read the way a value
// is: it is looked up in a table straight afterwards, so its hash is filled in
// here where the bytes are still in cache, and it is interned, because the
// same seven names arrive once per record.
static TsString *json_string(JsonR *r, int key) {
  const char *from = ++r->p;
  const char *p = from;
  int esc = 0;
  // Whether every byte so far had its top bit clear, which is what makes the
  // UTF-16 length the byte length and saves a second pass over the string.
  // Accumulated where the bytes already are: folding it into a scalar cost
  // four instructions for every sixteen bytes and this costs one.
  uint64_t tops = 0;
  v16 acc = V16(0);
  for (;;) {
    while (r->end - p >= 16) {
      v16 x;
      memcpy(&x, p, sizeof x);
      int k = json_stop16(x);
      // The whole word goes into the accumulator, including the bytes past the
      // one that stopped this. Those belong to whatever follows the string, so
      // a non-ASCII byte there makes this say non-ASCII when the string was
      // not, and what that costs is one exact pass over the bytes rather than
      // none. Masking the word instead was a loop per string.
      acc |= x;
      if (k < 16) {
        p += k;
        goto stopped;
      }
      p += 16;
    }
    while (p < r->end) {
      unsigned char c = (unsigned char)*p;
      if (c == '"' || c == '\\' || c < 0x20) goto stopped;
      tops |= c;
      p++;
    }
  stopped:
    if (p >= r->end) {
      r->p = r->end;
      json_at(r, r->end, "Unterminated string in JSON");
    }
    if (*p == '"') break;
    // Everything below a space is a control character, which the grammar says
    // has to be escaped, and node reports the character rather than the string.
    if (*p != '\\') {
      r->p = p;
      json_at(r, p, "Bad control character in string literal in JSON");
    }
    esc = 1;
    p++;
    if (p >= r->end) {
      r->p = r->end;
      json_at(r, r->end, "Unterminated string in JSON");
    }
    p++;
  }
  r->p = p + 1;
  if (esc) return json_string_escaped(r, from, p);

  uint64_t a0, a1;
  memcpy(&a0, &acc, 8);
  memcpy(&a1, (const char *)&acc + 8, 8);
  tops |= a0 | a1;
  int64_t n = p - from;
  int ascii = !(tops & 0x8080808080808080ull);
  if (key) {
    uint32_t h = tsi_hash_bytes(from, n);
    if (ascii && n <= TSI_KEY_MAX) {
      TsString *interned = json_intern(from, n, h);
      if (interned) return interned;
    }
    TsString *v = json_view(r, from, n, ascii);
    v->hash = (int32_t)h;
    return v;
  }
  return json_view(r, from, n, ascii);
}

// One of `true`, `false` or `null`. Node reports the byte that stopped it
// rather than the one the word started at, so `nan` is an unexpected `a`.
static int json_word(JsonR *r, const char *word, int n) {
  for (int i = 0; i < n; i++) {
    if (r->p + i >= r->end) json_fail(r, "Unexpected end of JSON input");
    if (r->p[i] != word[i]) json_token(r, r->p + i);
  }
  r->p += n;
  return 1;
}

static void json_push(JsonR *r, void *box, int is_obj) {
  if (r->n == TSI_JSON_MAX_DEPTH) {
    if (is_obj) ts_map_drop(box);
    else ts_array_drop(box);
    json_deep(r, TSI_JSON_MAX_DEPTH);
  }
  if (r->n == r->cap) {
    int64_t cap = r->cap * 2;
    JsonFrame *st = r->st == r->small ? xalloc(sizeof(JsonFrame) * (size_t)cap)
                                      : realloc(r->st, sizeof(JsonFrame) * (size_t)cap);
    if (!st) trap("out of memory");
    if (r->st == r->small) memcpy(st, r->small, sizeof(JsonFrame) * (size_t)r->n);
    r->st = st;
    r->cap = cap;
  }
  r->st[r->n].box = box;
  r->st[r->n].src_box = NULL;
  r->st[r->n].key = NULL;
  r->st[r->n].is_obj = is_obj;
  r->n++;
}

// The name of a property and the colon after it, left in the frame for the
// value that follows. Both halves of the loop below reach a name and node has
// a different message for each, which is why the wanted one comes in.
static void json_member(JsonR *r, const char *want) {
  if (r->p == r->end || *r->p != '"') json_at(r, r->p, want);
  r->st[r->n - 1].key = json_string(r, 1);
  json_skip(r);
  if (r->p == r->end || *r->p != ':') json_at(r, r->p, "Expected ':' after property name in JSON");
  r->p++;
}

// One value, from wherever the reader is to the end of it. The whole of
// `JSON.parse` but for the two ends, which is what lets a reader emitted for a
// type hand a field typed `unknown` to the same loop.
static void *json_value(JsonR *rr) {
  // The cursor is a local, and `rr->p` is only what it is across a call.
  //
  // `r` has its address taken, so every read of `rr->p` is a load and every step
  // a store, and the whitespace skip wrote the cursor back to the stack once a
  // byte. Everything below therefore moves `p` and hands it over only where
  // something else is going to read it, which is the three places that take
  // the reader rather than the cursor.
  //
  // Worth saying plainly: on the documents in `benchmarks/json/` this measured
  // as nothing, those being what `JSON.stringify` wrote and so having no
  // whitespace in them at all. It is here for the indented document, where the
  // skip is most of the parse, and it is the shape rather than the number that
  // is the argument.
  const char *p = rr->p;
  const char *const end = rr->end;
#define JSON_ENTER() (rr->p = p)
#define JSON_LEAVE() (p = rr->p)
#define JSON_SKIP()                             \
  do {                                          \
    while (p < end && json_ws(*p)) p++;          \
  } while (0)

  JSON_SKIP();
  if (p == end) {
    rr->p = p;
    json_fail(rr, "Unexpected end of JSON input");
  }

  // One loop with two halves: read a value, then put it where it belongs. A
  // container read is a push and a jump back to the first half, and a
  // container closed is a value the second half places into whatever holds
  // it, which is what recursion would have done with the C stack.
  void *value = NULL;
  int have = 0;
  for (;;) {
    if (!have) {
      JSON_SKIP();
      if (p == end) {
        rr->p = p;
        json_fail(rr, "Unexpected end of JSON input");
      }
      char c = *p;
      if (c == '{') {
        p++;
        JSON_ENTER();
        json_push(rr, ts_map_new(1, NULL, tsi_unknown_ops), 1);
        JSON_SKIP();
        if (p < end && *p == '}') {
          p++;
          value = tsi_unknown(rr->st[--rr->n].box, TSI_UNK_REC);
          have = 1;
        } else {
          JSON_ENTER();
          json_member(rr, "Expected property name or '}' in JSON");
          JSON_LEAVE();
          continue;
        }
      } else if (c == '[') {
        p++;
        JSON_ENTER();
        json_push(rr, ts_array_new(TS_PTR, 0, tsi_unknown_ops), 0);
        JSON_SKIP();
        if (p < end && *p == ']') {
          p++;
          value = tsi_unknown(rr->st[--rr->n].box, TSI_UNK_ARR);
          have = 1;
        } else {
          continue;
        }
      } else if (c == '"') {
        JSON_ENTER();
        value = tsi_unknown(json_string(rr, 0), TSI_UNK_STR);
        JSON_LEAVE();
        have = 1;
      } else if (c == '-' || (c >= '0' && c <= '9')) {
        JSON_ENTER();
        double v = json_number(rr);
        JSON_LEAVE();
        value = tsi_num_put(v, tsi_unknown_tag[TSI_UNK_NUM]);
        have = 1;
      } else if (c == 't') {
        JSON_ENTER();
        json_word(rr, "true", 4);
        JSON_LEAVE();
        value = tsi_unknown(tsi_unknown_true, TSI_UNK_BOOL);
        have = 1;
      } else if (c == 'f') {
        JSON_ENTER();
        json_word(rr, "false", 5);
        JSON_LEAVE();
        value = tsi_unknown(tsi_unknown_false, TSI_UNK_BOOL);
        have = 1;
      } else if (c == 'n') {
        JSON_ENTER();
        json_word(rr, "null", 4);
        JSON_LEAVE();
        value = tsi_unknown(tsi_null, TSI_UNK_NULL);
        have = 1;
      } else {
        rr->p = p;
        json_token(rr, p);
      }
    }

    if (rr->n == 0) break;
    JsonFrame *f = &rr->st[rr->n - 1];
    if (f->is_obj) {
      // The last of a repeated name wins, which is what node does and what
      // `ts_map_insert` already arranges: it lets go of the value that was
      // there and hands back the same slot. `__proto__` is a name like any
      // other here, which is also what `JSON.parse` does and what an object
      // literal does not.
      uint64_t *slot = ts_map_insert(f->box, 0, f->key);
      memcpy(slot, &value, sizeof value);
      ts_str_drop(f->key);
      f->key = NULL;
      JSON_SKIP();
      if (p < end && *p == ',') {
        p++;
        JSON_SKIP();
        JSON_ENTER();
        json_member(rr, "Expected double-quoted property name in JSON");
        JSON_LEAVE();
        have = 0;
        continue;
      }
      if (p == end || *p != '}') {
        rr->p = p;
        json_at(rr, p, "Expected ',' or '}' after property value in JSON");
      }
      p++;
      value = tsi_unknown(f->box, TSI_UNK_REC);
    } else {
      memcpy(ts_array_push_slot(f->box), &value, sizeof value);
      JSON_SKIP();
      if (p < end && *p == ',') {
        p++;
        have = 0;
        continue;
      }
      if (p == end || *p != ']') {
        rr->p = p;
        json_at(rr, p, "Expected ',' or ']' after array element in JSON");
      }
      p++;
      value = tsi_unknown(f->box, TSI_UNK_ARR);
    }
    rr->n--;
  }

  rr->p = p;
  return value;
#undef JSON_ENTER
#undef JSON_LEAVE
#undef JSON_SKIP
}

static void *json_parse_with(TsString *text, jmp_buf *bail, char *err,
                             size_t err_cap) {
  if (!tsi_unknown_ready()) {
    trap("the `unknown` encoding was never handed over: `ts_json_parse` needs "
         "`Flag::UNKNOWN` in `crates/ferrits/src/rt/json.rs`");
  }
  JsonR r;
  r.base = tsi_bytes(text);
  r.p = r.base;
  r.end = r.base + text->len;
  r.src = text;
  r.st = r.small;
  r.n = 0;
  r.cap = (int64_t)(sizeof r.small / sizeof r.small[0]);
  r.bail = bail;
  r.bail_msg = err;
  r.bail_cap = err_cap;

  void *value = json_value(&r);
  json_skip(&r);
  if (r.p != r.end) {
    // The stack is empty here, so the document itself is what has to go back
    // before the throw unwinds past it.
    tsi_unknown_ops->drop(value);
    json_at(&r, r.p, "Unexpected non-whitespace character after JSON");
  }
  if (r.st != r.small) free(r.st);
  return value;
}

void *ts_json_parse(TsString *text) {
  return json_parse_with(text, NULL, NULL, 0);
}

static void *json_src_slice(const char *start, const char *end) {
  int64_t len = end - start;
  char *b = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  if (len > 0) memcpy(b, start, (size_t)len);
  b[len] = '\0';
  return tsi_unknown(tsi_str_alloc(b, len), TSI_UNK_STR);
}

// Parse JSON while recording the exact source text slice of every primitive
// token into a parallel unknown tree (ES2026 `JSON.parse` reviver context).
// Returns a 2-element unknown array `[root_value, root_source_tree]`.
TsArray *ts_json_parse_sources(TsString *text) {
  if (!tsi_unknown_ready()) {
    trap("the `unknown` encoding was never handed over: `ts_json_parse_sources` needs "
         "`Flag::UNKNOWN` in `crates/ferrits-core/src/rt/json.rs`");
  }
  JsonR r;
  r.base = tsi_bytes(text);
  r.p = r.base;
  r.end = r.base + text->len;
  r.src = text;
  r.st = r.small;
  r.n = 0;
  r.cap = (int64_t)(sizeof r.small / sizeof r.small[0]);
  r.bail = NULL;
  r.bail_msg = NULL;
  r.bail_cap = 0;

  const char *p = r.p;
  const char *const end = r.end;
#define JSRC_ENTER() (r.p = p)
#define JSRC_LEAVE() (p = r.p)
#define JSRC_SKIP() do { while (p < end && json_ws(*p)) p++; } while (0)

  JSRC_SKIP();
  if (p == end) {
    r.p = p;
    json_fail(&r, "Unexpected end of JSON input");
  }

  void *value = NULL;
  void *src_val = NULL;
  int have = 0;
  for (;;) {
    if (!have) {
      JSRC_SKIP();
      if (p == end) {
        r.p = p;
        json_fail(&r, "Unexpected end of JSON input");
      }
      const char *tok_start = p;
      char c = *p;
      if (c == '{') {
        p++;
        JSRC_ENTER();
        json_push(&r, ts_map_new(1, NULL, tsi_unknown_ops), 1);
        r.st[r.n - 1].src_box = ts_map_new(1, NULL, tsi_unknown_ops);
        JSRC_SKIP();
        if (p < end && *p == '}') {
          p++;
          r.n--;
          value = tsi_unknown(r.st[r.n].box, TSI_UNK_REC);
          src_val = tsi_unknown(r.st[r.n].src_box, TSI_UNK_REC);
          have = 1;
        } else {
          JSRC_ENTER();
          json_member(&r, "Expected property name or '}' in JSON");
          JSRC_LEAVE();
          continue;
        }
      } else if (c == '[') {
        p++;
        JSRC_ENTER();
        json_push(&r, ts_array_new(TS_PTR, 0, tsi_unknown_ops), 0);
        r.st[r.n - 1].src_box = ts_array_new(TS_PTR, 0, tsi_unknown_ops);
        JSRC_SKIP();
        if (p < end && *p == ']') {
          p++;
          r.n--;
          value = tsi_unknown(r.st[r.n].box, TSI_UNK_ARR);
          src_val = tsi_unknown(r.st[r.n].src_box, TSI_UNK_ARR);
          have = 1;
        } else {
          continue;
        }
      } else if (c == '"') {
        JSRC_ENTER();
        value = tsi_unknown(json_string(&r, 0), TSI_UNK_STR);
        JSRC_LEAVE();
        src_val = json_src_slice(tok_start, p);
        have = 1;
      } else if (c == '-' || (c >= '0' && c <= '9')) {
        JSRC_ENTER();
        double v = json_number(&r);
        JSRC_LEAVE();
        value = tsi_num_put(v, tsi_unknown_tag[TSI_UNK_NUM]);
        src_val = json_src_slice(tok_start, p);
        have = 1;
      } else if (c == 't') {
        JSRC_ENTER();
        json_word(&r, "true", 4);
        JSRC_LEAVE();
        value = tsi_unknown(tsi_unknown_true, TSI_UNK_BOOL);
        src_val = json_src_slice(tok_start, p);
        have = 1;
      } else if (c == 'f') {
        JSRC_ENTER();
        json_word(&r, "false", 5);
        JSRC_LEAVE();
        value = tsi_unknown(tsi_unknown_false, TSI_UNK_BOOL);
        src_val = json_src_slice(tok_start, p);
        have = 1;
      } else if (c == 'n') {
        JSRC_ENTER();
        json_word(&r, "null", 4);
        JSRC_LEAVE();
        value = tsi_unknown(tsi_null, TSI_UNK_NULL);
        src_val = json_src_slice(tok_start, p);
        have = 1;
      } else {
        r.p = p;
        json_token(&r, p);
      }
    }

    if (r.n == 0) break;
    JsonFrame *f = &r.st[r.n - 1];
    if (f->is_obj) {
      uint64_t *slot = ts_map_insert(f->box, 0, f->key);
      memcpy(slot, &value, sizeof value);
      uint64_t *sslot = ts_map_insert(f->src_box, 0, f->key);
      memcpy(sslot, &src_val, sizeof src_val);
      ts_str_drop(f->key);
      f->key = NULL;
      JSRC_SKIP();
      if (p < end && *p == ',') {
        p++;
        JSRC_SKIP();
        JSRC_ENTER();
        json_member(&r, "Expected double-quoted property name in JSON");
        JSRC_LEAVE();
        have = 0;
        continue;
      }
      if (p == end || *p != '}') {
        r.p = p;
        json_at(&r, p, "Expected ',' or '}' after property value in JSON");
      }
      p++;
      value = tsi_unknown(f->box, TSI_UNK_REC);
      src_val = tsi_unknown(f->src_box, TSI_UNK_REC);
    } else {
      memcpy(ts_array_push_slot(f->box), &value, sizeof value);
      memcpy(ts_array_push_slot(f->src_box), &src_val, sizeof src_val);
      JSRC_SKIP();
      if (p < end && *p == ',') {
        p++;
        have = 0;
        continue;
      }
      if (p == end || *p != ']') {
        r.p = p;
        json_at(&r, p, "Expected ',' or ']' after array element in JSON");
      }
      p++;
      value = tsi_unknown(f->box, TSI_UNK_ARR);
      src_val = tsi_unknown(f->src_box, TSI_UNK_ARR);
    }
    r.n--;
  }

  r.p = p;
  JSRC_SKIP();
  if (p != end) {
    tsi_unknown_ops->drop(value);
    tsi_unknown_ops->drop(src_val);
    r.p = p;
    json_at(&r, p, "Unexpected non-whitespace character after JSON");
  }
  if (r.st != r.small) free(r.st);
#undef JSRC_ENTER
#undef JSRC_LEAVE
#undef JSRC_SKIP

  TsArray *pair = ts_array_new(TS_PTR, 2, tsi_unknown_ops);
  ts_store_ptr(pair->data + 0 * TS_PTR, value);
  ts_store_ptr(pair->data + 1 * TS_PTR, src_val);
  return pair;
}

void *ts_json_src_at(void *src, int64_t idx) {
  if (!src) return NULL;
  if (((uintptr_t)src & 7u) != tsi_unknown_tag[TSI_UNK_ARR]) return NULL;
  TsArray *a = (TsArray *)((uintptr_t)src & ~(uintptr_t)7u);
  if (!a || idx < 0 || idx >= a->len) return NULL;
  void *elem = ts_load_ptr(a->data + idx * TS_PTR);
  if (elem) tsi_unknown_ops->dup(elem);
  return elem;
}

void *ts_json_src_get(void *src, TsString *key) {
  if (!src || !key) return NULL;
  if (((uintptr_t)src & 7u) != tsi_unknown_tag[TSI_UNK_REC]) return NULL;
  TsMap *m = (TsMap *)((uintptr_t)src & ~(uintptr_t)7u);
  if (!m) return NULL;
  uint64_t *slot = ts_map_slot(m, 0, key);
  if (!slot) return NULL;
  void *val = (void *)(uintptr_t)*slot;
  if (val) tsi_unknown_ops->dup(val);
  return val;
}

TsString *ts_json_src_str(void *src) {
  if (!src) return NULL;
  if (((uintptr_t)src & 7u) != tsi_unknown_tag[TSI_UNK_STR]) return NULL;
  TsString *s = (TsString *)((uintptr_t)src & ~(uintptr_t)7u);
  if (s) ts_str_dup(s);
  return s;
}

// The same parse, answering rather than raising.
//
// `res.json()` rejects where `JSON.parse` throws, and the two are one walk over
// one document: what differs is only where the failure goes. Answers NULL and
// fills `err` with the message node's `SyntaxError` would have carried.
//
// The jump is safe because `json_fail` releases the reader before it leaves,
// which it did already: there is nothing half-built for it to strand.
void *tsi_json_try(TsString *text, char *err, size_t err_cap) {
  jmp_buf bail;
  if (setjmp(bail) != 0) return NULL;
  return json_parse_with(text, &bail, err, err_cap);
}

// ------------------------------------------------ JSON.parse at a type
//
// `JSON.parse(text) as Config` names what the document is while the program is
// being compiled, so the compiler emits the reader for `Config` and these are
// what it is written in: one call per token, each asking for the kind the type
// says comes next. Nothing is built that the type does not have. A number goes
// into the field it belongs to rather than a cell behind a tag, an object is
// the layout rather than a table, and no tag is tested on the way out because
// there was never an `unknown`. It is the writer above, read backwards.
//
// A document that is not valid JSON fails exactly as it does in
// `ts_json_parse`, the number, string and word readers being the same ones. A
// valid document that is not the type is where this and node part: node
// answers a value the annotation lied about, and a layout has nowhere to put
// one, so it stops as `x as T` does. The rest of the document is read first,
// so a malformed one is still the `SyntaxError` node reports.

[[noreturn]] void ts_unknown_cast(void);

// One to a thread and none nested: nothing the emitted reader calls runs the
// program's code, so a second parse cannot begin before this one ends.
static _Thread_local JsonR tsi_json_cursor;
static _Thread_local int64_t tsi_json_cursor_depth;

static inline char json_next(JsonR *r) {
  json_skip(r);
  if (r->p == r->end) json_fail(r, "Unexpected end of JSON input");
  return *r->p;
}

// How deep a reader emitted for a type goes. It is a function that calls
// itself where a type holds itself, so its depth is the machine's stack and
// not an array this file owns. A WebAssembly engine gives a module far less of
// one: 5,000 containers ran under wasmtime and 6,000 trapped, so the bound is
// under that and the answer past it is the `RangeError` a document too deep
// always was, rather than a trap with no name.
#if defined(__wasm__)
#define TSI_JSON_TYPED_DEPTH 4000
#else
#define TSI_JSON_TYPED_DEPTH TSI_JSON_MAX_DEPTH
#endif

static void json_enter(JsonR *r) {
  if (++tsi_json_cursor_depth > TSI_JSON_TYPED_DEPTH) json_deep(r, TSI_JSON_TYPED_DEPTH);
}

static void json_pass_string(JsonR *r) {
  ts_str_drop(json_string(r, 0));
}

static void json_pass_name(JsonR *r, const char *want) {
  json_skip(r);
  if (r->p == r->end || *r->p != '"') json_at(r, r->p, want);
  json_pass_string(r);
  json_skip(r);
  if (r->p == r->end || *r->p != ':') json_at(r, r->p, "Expected ':' after property name in JSON");
  r->p++;
}

// A value nobody asked for: a property the type does not name. Read with the
// same care as one that was, because node reports the mistake in it.
static void json_pass(JsonR *r) {
  char c = json_next(r);
  if (c == '"') {
    json_pass_string(r);
  } else if (c == '-' || (c >= '0' && c <= '9')) {
    json_number(r);
  } else if (c == 't') {
    json_word(r, "true", 4);
  } else if (c == 'f') {
    json_word(r, "false", 5);
  } else if (c == 'n') {
    json_word(r, "null", 4);
  } else if (c == '[') {
    r->p++;
    json_enter(r);
    if (json_next(r) == ']') {
      r->p++;
    } else {
      for (;;) {
        json_pass(r);
        json_skip(r);
        if (r->p < r->end && *r->p == ',') {
          r->p++;
          continue;
        }
        if (r->p == r->end || *r->p != ']') json_at(r, r->p, "Expected ',' or ']' after array element in JSON");
        r->p++;
        break;
      }
    }
    tsi_json_cursor_depth--;
  } else if (c == '{') {
    r->p++;
    json_enter(r);
    json_skip(r);
    if (r->p < r->end && *r->p == '}') {
      r->p++;
    } else {
      json_pass_name(r, "Expected property name or '}' in JSON");
      for (;;) {
        json_pass(r);
        json_skip(r);
        if (r->p < r->end && *r->p == ',') {
          r->p++;
          json_pass_name(r, "Expected double-quoted property name in JSON");
          continue;
        }
        if (r->p == r->end || *r->p != '}') json_at(r, r->p, "Expected ',' or '}' after property value in JSON");
        r->p++;
        break;
      }
    }
    tsi_json_cursor_depth--;
  } else {
    json_token(r, r->p);
  }
}

// The document is not what the type says. It is read again from the top first,
// as any value, which is what keeps a malformed one the `SyntaxError` node
// reports at the place node reports it: `[1,]` stops here on the `]` a number
// was wanted at, and that is a mistake in the document and not in the type.
[[noreturn]] static void json_other(JsonR *r) {
  r->p = r->base;
  tsi_json_cursor_depth = 0;
  json_pass(r);
  json_skip(r);
  if (r->p != r->end) json_at(r, r->p, "Unexpected non-whitespace character after JSON");
  json_open_release();
  ts_unknown_cast();
}

// What an object being read at a layout that keeps the properties its type
// does not declare has so far: the declared names it has had, in the order it
// had them, and the record `order.c` describes once it has had one that is
// not declared. One to an object the cursor is inside, since a property's
// value may be another such object.
typedef struct {
  TsMap *rest;
  // The undeclared name whose value is being read.
  TsString *key;
  int32_t seen_n;
  uint8_t seen[64];
} JsonOpen;

static _Thread_local JsonOpen *tsi_json_open;
static _Thread_local int64_t tsi_json_open_n;
static _Thread_local int64_t tsi_json_open_cap;

// A read that stops leaves records nothing was handed, which go back here,
// and one that ends has no object left to keep the room for.
static void json_open_release(void) {
  for (int64_t i = 0; i < tsi_json_open_n; i++) {
    ts_map_drop(tsi_json_open[i].rest);
    if (tsi_json_open[i].key) ts_str_drop(tsi_json_open[i].key);
  }
  free(tsi_json_open);
  tsi_json_open = NULL;
  tsi_json_open_n = 0;
  tsi_json_open_cap = 0;
}

static JsonOpen *json_open_push(void) {
  if (tsi_json_open_n == tsi_json_open_cap) {
    tsi_json_open_cap = tsi_json_open_cap ? tsi_json_open_cap * 2 : 8;
    tsi_json_open = realloc(tsi_json_open, sizeof(JsonOpen) * (size_t)tsi_json_open_cap);
    if (!tsi_json_open) trap("out of memory");
  }
  JsonOpen *f = &tsi_json_open[tsi_json_open_n++];
  f->rest = NULL;
  f->key = NULL;
  f->seen_n = 0;
  return f;
}

void *ts_json_read_begin(TsString *text) {
  JsonR *r = &tsi_json_cursor;
  json_open_release();
  if (r->st && r->st != r->small) free(r->st);
  r->base = tsi_bytes(text);
  r->p = r->base;
  r->end = r->base + text->len;
  r->src = text;
  r->st = r->small;
  r->n = 0;
  r->cap = (int64_t)(sizeof r->small / sizeof r->small[0]);
  r->bail = NULL;
  r->bail_msg = NULL;
  r->bail_cap = 0;
  tsi_json_cursor_depth = 0;
  return r;
}

// The document comes back with the cursor, which is what keeps it counted for
// as long as the cursor is reading its bytes: the cursor is a bare pointer the
// counting cannot see, and a document that was a temporary was let go before
// the first token.
void ts_json_read_end(void *h, [[maybe_unused]] TsString *text) {
  JsonR *r = h;
  json_skip(r);
  if (r->p != r->end) json_at(r, r->p, "Unexpected non-whitespace character after JSON");
  json_open_release();
}

TsString *ts_json_read_str(void *h) {
  JsonR *r = h;
  if (json_next(r) != '"') json_other(r);
  return json_string(r, 0);
}

double ts_json_read_num(void *h) {
  JsonR *r = h;
  char c = json_next(r);
  if (c != '-' && (c < '0' || c > '9')) json_other(r);
  return json_number(r);
}

int32_t ts_json_read_bool(void *h) {
  JsonR *r = h;
  char c = json_next(r);
  if (c == 't') return json_word(r, "true", 4);
  if (c != 'f') json_other(r);
  json_word(r, "false", 5);
  return 0;
}

// Whether what comes next is `null`, which is taken if it is. The one question
// a type asks rather than states: `T | null` does not say which is there.
int32_t ts_json_read_null(void *h) {
  JsonR *r = h;
  if (json_next(r) != 'n') return 0;
  return json_word(r, "null", 4);
}

// Into an array, answering whether it has a first element; and past an
// element, answering whether another follows.
int32_t ts_json_read_arr(void *h) {
  JsonR *r = h;
  if (json_next(r) != '[') json_other(r);
  r->p++;
  json_enter(r);
  if (json_next(r) != ']') return 1;
  r->p++;
  tsi_json_cursor_depth--;
  return 0;
}

int32_t ts_json_read_arr_next(void *h) {
  JsonR *r = h;
  json_skip(r);
  if (r->p < r->end && *r->p == ',') {
    r->p++;
    return 1;
  }
  if (r->p == r->end || *r->p != ']') json_at(r, r->p, "Expected ',' or ']' after array element in JSON");
  r->p++;
  tsi_json_cursor_depth--;
  return 0;
}

// The next property's name and the colon after it, or NULL where the object
// closes. `first` is whether a `{` is what comes before it or a value.
static int json_member_at(JsonR *r, int32_t first) {
  if (first) {
    if (json_next(r) != '{') json_other(r);
    r->p++;
    json_enter(r);
    json_skip(r);
    if (r->p < r->end && *r->p == '}') {
      r->p++;
      tsi_json_cursor_depth--;
      return 0;
    }
    if (r->p == r->end || *r->p != '"') json_at(r, r->p, "Expected property name or '}' in JSON");
    return 1;
  }
  json_skip(r);
  if (r->p < r->end && *r->p == ',') {
    r->p++;
    json_skip(r);
    if (r->p == r->end || *r->p != '"') json_at(r, r->p, "Expected double-quoted property name in JSON");
    return 1;
  }
  if (r->p == r->end || *r->p != '}') json_at(r, r->p, "Expected ',' or '}' after property value in JSON");
  r->p++;
  tsi_json_cursor_depth--;
  return 0;
}

static void json_colon(JsonR *r) {
  json_skip(r);
  if (r->p == r->end || *r->p != ':') json_at(r, r->p, "Expected ':' after property name in JSON");
  r->p++;
}

// A record's next name, the names being data there.
TsString *ts_json_read_name(void *h, int32_t first) {
  JsonR *r = h;
  if (!json_member_at(r, first)) return NULL;
  TsString *name = json_string(r, 1);
  json_colon(r);
  return name;
}

static inline int64_t json_name_len(const unsigned char *at) {
  return (int64_t)at[0] << 7 | at[1];
}

// A layout's next name, as its index in the names the type declares: -1 for one
// it does not, whose value is passed over here, and -2 where the object closes.
//
// `names` is every declared name with its length in the two bytes before it,
// seven bits a byte so the table is text, which is one constant the compiler
// writes rather than a table of strings to build at startup. `hint` is the index after the last one read, tried first: a
// document lists its properties in the order its writer did, and that is
// usually the order the type does, so the common name costs one comparison.
// Which of a layout's names, in the table `ts_json_read_key` reads, a
// record's key is, or -1: what reading a record into a layout that keeps its
// properties' order goes by, the record's keys being in the order it wants.
int32_t ts_json_name_index(TsString *names, TsString *key) {
  const unsigned char *table = (const unsigned char *)tsi_bytes(names);
  const unsigned char *stop = table + names->len;
  const unsigned char *at = table;
  const int64_t klen = key->len;
  const char *kbytes = tsi_bytes(key);
  const unsigned char k0 = klen > 0 ? (unsigned char)kbytes[0] : 0;
  for (int32_t i = 0; at < stop; i++) {
    const int64_t n = json_name_len(at);
    if (n == klen && (n == 0 || (at[2] == k0 && (n == 1 || memcmp(at + 3, kbytes + 1, (size_t)(n - 1)) == 0))))
      return i;
    at += 2 + n;
  }
  return -1;
}

// What a value spread into an object of a declared layout has to give,
// `{ name, ...(meta as any) }`, where what it is is only known here: nothing
// for `null`, `undefined`, a number and a boolean, as JavaScript has it,
// which is 0, and its entries for a record, which is 1.
//
// The layout has a slot for each property it declares and nowhere to keep
// another. A record holding a key the layout does not name therefore stops
// the program rather than losing the property, and so does a value of any
// other kind, whose properties are not entries this can read.
int32_t ts_spread_source(void *value, TsString *names) {
  if (!value || value == tsi_null) return 0;
  const int slot = tsi_unknown_slot[(uintptr_t)value & 7];
  if (slot == TSI_UNK_NULL || slot == TSI_UNK_NUM || slot == TSI_UNK_BOOL) return 0;
  if (slot != TSI_UNK_REC) {
    tsi_throw_named("TypeError",
                    "this value is spread into an object whose layout is declared, "
                    "and only a record's properties can be read into one");
  }
  // No table is a layout that keeps what its type does not declare, which
  // has a place for every key.
  if (!names) return 1;
  TsMap *m = (TsMap *)((uintptr_t)value & ~(uintptr_t)7);
  for (int64_t pos = ts_map_walk_next(m, 0); pos >= 0; pos = ts_map_walk_next(m, pos + 1)) {
    TsString *key = *ts_map_walk_ks(m, pos);
    if (ts_json_name_index(names, key) >= 0) continue;
    char message[192];
    snprintf(message, sizeof message,
             "the value spread here has a property '%.*s' that the object it is "
             "spread into does not declare, and has no slot for",
             (int)(key->len > 64 ? 64 : key->len), (const char *)tsi_bytes(key));
    tsi_throw_named("TypeError", message);
  }
  return 1;
}

// The name the cursor is at, as its index in the table or -1, with the cursor
// left after its closing quote. A name the table has not got is handed back as
// a string where `other` asks for it.
static int32_t json_key_index(JsonR *r, TsString *names, int32_t hint, TsString **other) {
  const char *open = r->p;
  const char *from = open + 1;
  const char *q = from;
  while (q < r->end && *q != '"' && *q != '\\' && (unsigned char)*q >= 0x20) q++;
  const unsigned char *table = (const unsigned char *)tsi_bytes(names);
  const unsigned char *stop = table + names->len;
  if (q < r->end && *q == '"') {
    int64_t n = q - from;
    const unsigned char *at = table;
    for (int32_t i = 0; at < stop; i++, at += 2 + json_name_len(at)) {
      if (i == hint) {
        if (json_name_len(at) == n && memcmp(at + 2, from, (size_t)n) == 0) {
          r->p = q + 1;
          return i;
        }
        break;
      }
    }
    at = table;
    for (int32_t i = 0; at < stop; i++, at += 2 + json_name_len(at)) {
      if (json_name_len(at) == n && memcmp(at + 2, from, (size_t)n) == 0) {
        r->p = q + 1;
        return i;
      }
    }
    if (other) {
      r->p = open;
      *other = json_string(r, 1);
    } else {
      r->p = q + 1;
    }
    return -1;
  }
  // An escape in a name, which no writer produces for a name a type
  // declares: decoded the long way and compared as the string it is.
  TsString *name = json_string(r, other != NULL);
  int32_t found = ts_json_name_index(names, name);
  if (found < 0 && other) *other = name;
  else ts_str_drop(name);
  return found;
}

int32_t ts_json_read_key(void *h, TsString *names, int32_t first, int32_t hint) {
  JsonR *r = h;
  for (;;) {
    if (!json_member_at(r, first)) return -2;
    first = 0;
    int32_t found = json_key_index(r, names, hint, NULL);
    json_colon(r);
    if (found >= 0) return found;
    json_pass(r);
  }
}

// The same step for a layout that keeps what its type does not declare: a
// name the table does not have is read with its value into the object's
// record instead of being passed over, and the answers are `ts_json_read_key`'s
// otherwise. The record is made at the first such name, with the declared
// ones the object has already had put in ahead of it, so an object that is
// exactly its type makes none.
int32_t ts_json_read_open(void *h, TsString *names, int32_t first, int32_t hint) {
  JsonR *r = h;
  if (!tsi_unknown_ready()) {
    trap("the `unknown` encoding was never handed over: `ts_json_read_open` needs "
         "`Flag::UNKNOWN` in `crates/ferrits/src/rt/json.rs`");
  }
  if (first) json_open_push();
  const uint8_t *table = (const uint8_t *)tsi_bytes(names);
  for (;;) {
    if (!json_member_at(r, first)) return -2;
    first = 0;
    TsString *name = NULL;
    int32_t found = json_key_index(r, names, hint, &name);
    JsonOpen *f = &tsi_json_open[tsi_json_open_n - 1];
    if (found >= 0) {
      json_colon(r);
      int had = 0;
      for (int32_t i = 0; i < f->seen_n; i++) had |= f->seen[i] == found;
      if (!had && f->seen_n < (int32_t)sizeof f->seen) f->seen[f->seen_n++] = (uint8_t)found;
      if (f->rest) tsi_rest_place(f->rest, table, names->len, found);
      return found;
    }
    if (!f->rest) {
      f->rest = ts_map_new(1, NULL, tsi_unknown_ops);
      for (int32_t i = 0; i < f->seen_n; i++) tsi_rest_place(f->rest, table, names->len, f->seen[i]);
    }
    // The name is the frame's while its value is read, so a value that turns
    // out not to be JSON strands neither.
    f->key = name;
    json_colon(r);
    void *value = json_value(r);
    uint64_t *slot = ts_map_insert(f->rest, 0, name);
    memcpy(slot, &value, sizeof value);
    f->key = NULL;
    ts_str_drop(name);
  }
}

// The record of the object that just closed, the caller's now, or NULL for
// one that had nothing its type does not declare.
void *ts_json_read_rest([[maybe_unused]] void *h) {
  JsonOpen *f = &tsi_json_open[--tsi_json_open_n];
  return f->rest;
}

// Which kind of value comes next, for a type that is more than one of them:
// `string | number` is decided by the token and not by a tag read afterwards.
int32_t ts_json_read_kind(void *h) {
  JsonR *r = h;
  char c = json_next(r);
  if (c == 'n') return 0;
  if (c == 't' || c == 'f') return 1;
  if (c == '-' || (c >= '0' && c <= '9')) return 2;
  if (c == '"') return 3;
  if (c == '[') return 4;
  if (c == '{') return 5;
  json_token(r, r->p);
}

// The discriminant of the object that comes next, read ahead of it: a union of
// layouts is one of them, and which is a property that may be written anywhere
// in the object. The cursor goes back to where it was, so the member's own
// reader reads the whole object, the discriminant included. It is first in
// what nearly every writer produces, so what is read twice is one property.
static int json_seek(JsonR *r, TsString *name) {
  if (json_next(r) != '{') json_other(r);
  int first = 1;
  for (;;) {
    if (!json_member_at(r, first)) return 0;
    first = 0;
    TsString *key = json_string(r, 0);
    int same = key->len == name->len && memcmp(tsi_bytes(key), tsi_bytes(name), (size_t)name->len) == 0;
    ts_str_drop(key);
    json_colon(r);
    if (same) return 1;
    json_pass(r);
  }
}

TsString *ts_json_read_tag(void *h, TsString *name) {
  JsonR *r = h;
  const char *from = (json_skip(r), r->p);
  int64_t depth = tsi_json_cursor_depth;
  TsString *tag = NULL;
  if (json_seek(r, name) && json_next(r) == '"') tag = json_string(r, 0);
  r->p = from;
  tsi_json_cursor_depth = depth;
  return tag;
}

double ts_json_read_tag_num(void *h, TsString *name) {
  JsonR *r = h;
  const char *from = (json_skip(r), r->p);
  int64_t depth = tsi_json_cursor_depth;
  double tag = (double)NAN;
  if (json_seek(r, name)) {
    char c = json_next(r);
    if (c == '-' || (c >= '0' && c <= '9')) tag = json_number(r);
  }
  r->p = from;
  tsi_json_cursor_depth = depth;
  return tag;
}

// What is left of an array whose type has no more positions, a tuple being as
// long as it says. `more` is what the last step answered.
void ts_json_read_arr_rest(void *h, int32_t more) {
  while (more) {
    json_pass(h);
    more = ts_json_read_arr_next(h);
  }
}

// A value the type says nothing about, which is what `unknown` means.
void *ts_json_read_unknown(void *h) {
  if (!tsi_unknown_ready()) {
    trap("the `unknown` encoding was never handed over: `ts_json_read_unknown` needs "
         "`Flag::UNKNOWN` in `crates/ferrits/src/rt/json.rs`");
  }
  return json_value(h);
}

// A property the type requires and the document left out.
[[noreturn]] void ts_json_read_missing(void *h) {
  json_other(h);
}

// ------------------------------------------------- JSON.stringify of one
//
// The one value the writer above cannot be emitted for. Every other type is
// walked at the call site, where the layout is known and the field names are
// constants; an `unknown` holds an array of `unknown` and a record of them, so
// the walk would have no end at compile time and has to be a loop at run time.
//
// It is the same explicit stack the reader uses and for the same reason: node
// stringifies a document a million deep, and recursion here would be a stack
// overflow on what it parsed.

enum { JSON_W_ARRAY, JSON_W_OBJECT, JSON_W_ORDERED_OBJECT };

typedef struct {
  void *box;
  TsArray *order;
  void *owned;
  void (*owned_drop)(void *);
  int64_t i;
  int32_t kind;
  // What the container's slots hold, which its own operations say: a
  // `number[]` widened into an `unknown` keeps its numbers as numbers, and
  // one `JSON.parse` built holds `unknown`s.
  int32_t any;
} JsonW;

// What a container's slots hold, by its operations: a null table is a bare
// number, which is how a runtime-built array of doubles says so.
static int32_t slots_hold(const TsElemOps *ops) { return ops ? ops->any : TSI_ANY_F64; }

// Whether a property's value has no document, which the standard leaves the
// property out for: `undefined`, and a box the program's writer says holds a
// function or a symbol when asked with no writer.
static int json_w_absent(int32_t any, void *v, uint64_t word, bool (*described)(void *w, void *v)) {
  switch (any) {
    case TSI_ANY_UNKNOWN: {
      if (!v) return 1;
      uintptr_t bits = (uintptr_t)v;
      return tsi_unknown_slot[bits & 7] == TSI_UNK_DESC && described && !described(NULL, v);
    }
    case TSI_ANY_STR:
    case TSI_ANY_ARR:
    case TSI_ANY_REC: return word == 0;
    case TSI_ANY_OPT_NUM: return word == TS_OPT_NUM_UNDEF;
    default: return 0;
  }
}

// The same question of one `unknown`, for a record whose values the compiler
// walks itself.
int32_t ts_json_unwritten(void *v, bool (*described)(void *w, void *v)) {
  return json_w_absent(TSI_ANY_UNKNOWN, v, 0, described);
}

void ts_json_unknown(void *w, void *v, bool (*described)(void *w, void *v)) {
  if (!tsi_unknown_ready()) {
    trap("the `unknown` encoding was never handed over: `ts_json_unknown` needs "
         "`Flag::UNKNOWN` in `crates/ferrits/src/rt/json.rs`");
  }
  JsonW small[32];
  JsonW *st = small;
  int64_t n = 0;
  int64_t cap = (int64_t)(sizeof small / sizeof small[0]);
  // The value to write is `v` where it is an `unknown`, and otherwise the
  // slot word `word` read out of a typed container, as `any` says.
  int32_t any = TSI_ANY_UNKNOWN;
  uint64_t word = 0;
  // The box built around an object read out of an array of them (or an owned
  // value returned by a `TsArrayView` reader), which is this walk's own to let
  // go of once the value is written or its frame is popped.
  void *held = NULL;
  void (*held_drop)(void *) = NULL;

  for (;;) {
    int slot;
    void *bare;
    if (any == TSI_ANY_UNKNOWN) {
      uintptr_t bits = (uintptr_t)v;
      bare = (void *)(bits & ~(uintptr_t)7);
      // Tag zero is `null` and the null pointer is `undefined`, and JSON
      // writes the same word for both in a value position.
      slot = bare ? tsi_unknown_slot[bits & 7] : TSI_UNK_NULL;
    } else {
      bare = (void *)(uintptr_t)word;
      switch (any) {
        case TSI_ANY_STR: slot = bare ? TSI_UNK_STR : TSI_UNK_NULL; break;
        case TSI_ANY_BOOL: slot = TSI_UNK_BOOL; break;
        case TSI_ANY_ARR: slot = bare ? TSI_UNK_ARR : TSI_UNK_NULL; break;
        case TSI_ANY_REC: slot = bare ? TSI_UNK_REC : TSI_UNK_NULL; break;
        case TSI_ANY_OPT_NUM:
          slot = word == TS_OPT_NUM_UNDEF || word == TS_OPT_NUM_NULL ? TSI_UNK_NULL : TSI_UNK_NUM;
          break;
        case TSI_ANY_F64:
        case TSI_ANY_INT: slot = TSI_UNK_NUM; break;
        default: trap("a container reached an `unknown` without saying what it holds");
      }
    }
    if (slot == TSI_UNK_NULL) {
      ts_json_null(w);
    } else if (slot == TSI_UNK_STR) {
      ts_json_str(w, bare);
    } else if (slot == TSI_UNK_NUM) {
      double d;
      if (any == TSI_ANY_UNKNOWN) {
        d = tsi_num_get(v);
      } else if (any == TSI_ANY_INT) {
        int64_t i;
        memcpy(&i, &word, sizeof i);
        d = (double)i;
      } else {
        memcpy(&d, &word, sizeof d);
      }
      ts_json_num(w, d);
    } else if (slot == TSI_UNK_BOOL) {
      ts_json_bool(w, any == TSI_ANY_UNKNOWN ? bare == tsi_unknown_true : word != 0);
    } else if (slot == TSI_UNK_DESC && described) {
      (void)described(w, v);
    } else if (slot == TSI_UNK_DESC) {
      if (held && held_drop) held_drop(held);
      for (int64_t k = 0; k < n; k++) {
        if (st[k].order) ts_array_drop(st[k].order);
        if (st[k].owned && st[k].owned_drop) st[k].owned_drop(st[k].owned);
      }
      if (st != small) free(st);
      ts_unknown_opaque();
    } else {
      int is_obj = slot == TSI_UNK_REC;
      if (is_obj) ts_json_obj_open(w);
      else ts_json_arr_open(w);
      if (n == cap) {
        int64_t grown = cap * 2;
        JsonW *next = st == small ? xalloc(sizeof(JsonW) * (size_t)grown)
                                  : realloc(st, sizeof(JsonW) * (size_t)grown);
        if (!next) trap("out of memory");
        if (st == small) memcpy(next, small, sizeof(JsonW) * (size_t)n);
        st = next;
        cap = grown;
      }
      st[n].box = bare;
      st[n].order = is_obj ? tsi_record_order(bare) : NULL;
      st[n].owned = held;
      st[n].owned_drop = held_drop;
      held = NULL;
      held_drop = NULL;
      st[n].i = 0;
      st[n].kind = st[n].order ? JSON_W_ORDERED_OBJECT : is_obj ? JSON_W_OBJECT : JSON_W_ARRAY;
      st[n].any = slots_hold(is_obj ? tsi_map_vops(bare) : ((TsArray *)bare)->eops);
      // A table converts every number it stores to a double, where an array
      // of integers keeps them as integers.
      if (is_obj && st[n].any == TSI_ANY_INT) st[n].any = TSI_ANY_F64;
      n++;
    }
    if (held) {
      if (held_drop) held_drop(held);
      held = NULL;
      held_drop = NULL;
    }

    // Whatever comes next: the following element of the container on top, or
    // the close of it and then the same question of the one under it.
    for (;;) {
      if (n == 0) {
        if (st != small) free(st);
        return;
      }
      JsonW *f = &st[n - 1];
      if (f->kind == JSON_W_OBJECT) {
        TsString *key = NULL;
        void *val = NULL;
        int64_t slots = tsi_map_slots(f->box);
        while (f->i < slots && (!tsi_map_at(f->box, f->i, &key, &val) ||
                                json_w_absent(f->any, val, tsi_map_word(f->box, f->i), described)))
          f->i++;
        if (f->i == slots) {
          ts_json_obj_close(w);
          if (f->owned && f->owned_drop) f->owned_drop(f->owned);
          n--;
          continue;
        }
        // The slot's whole word: a pointer is narrower than a double on a
        // 32-bit target, so the value `tsi_map_at` hands back would halve it.
        word = tsi_map_word(f->box, f->i);
        f->i++;
        ts_json_key_str(w, key);
        v = val;
        any = f->any;
        break;
      }
      if (f->kind == JSON_W_ORDERED_OBJECT) {
        TsString *key = NULL;
        void *val = NULL;
        int64_t slots = f->order->len;
        while (f->i < slots &&
               (!tsi_map_at(f->box, tsi_record_position(f->order, f->i), &key, &val) ||
                json_w_absent(f->any, val, tsi_map_word(f->box, tsi_record_position(f->order, f->i)), described)))
          f->i++;
        if (f->i == slots) {
          ts_json_obj_close(w);
          ts_array_drop(f->order);
          if (f->owned && f->owned_drop) f->owned_drop(f->owned);
          n--;
          continue;
        }
        word = tsi_map_word(f->box, tsi_record_position(f->order, f->i));
        f->i++;
        ts_json_key_str(w, key);
        v = val;
        any = f->any;
        break;
      }
      TsArray *a = f->box;
      if ((uint32_t)a->kind & TS_ARRAY_VIEW) {
        TsArrayView *view = (TsArrayView *)(void *)a;
        TsArray *raw = view->backing;
        while (raw && ((uint32_t)raw->kind & TS_ARRAY_VIEW)) {
          raw = ((TsArrayView *)(void *)raw)->backing;
        }
        int64_t len = raw ? raw->len : 0;
        if (f->i == len) {
          ts_json_arr_close(w);
          if (f->owned && f->owned_drop) f->owned_drop(f->owned);
          n--;
          continue;
        }
        any = f->any;
        v = view->read_ptr(view->backing, f->i);
        word = (uint64_t)(uintptr_t)v;
        if (a->eops && a->eops->drop && v) {
          held = v;
          held_drop = a->eops->drop;
        }
        if (any == TSI_ANY_DESC) {
          if (v && v != tsi_null) {
            if (a->eops && a->eops->dup) a->eops->dup(v);
            void *boxed = tsi_unknown_desc(v, a->eops->desc);
            if (held && held_drop) held_drop(held);
            v = held = boxed;
            held_drop = tsi_unknown_ops->drop;
          }
          any = TSI_ANY_UNKNOWN;
        }
        f->i++;
        break;
      }
      if (f->i == a->len) {
        ts_json_arr_close(w);
        if (f->owned && f->owned_drop) f->owned_drop(f->owned);
        n--;
        continue;
      }
      any = f->any;
      // Each slot at its own width: a byte for a boolean, eight for a number,
      // and a pointer's, which is four on a 32-bit target.
      const char *at = a->data + f->i * a->elem_size;
      if (any == TSI_ANY_BOOL) {
        word = (uint64_t)*(const uint8_t *)at;
      } else if (any == TSI_ANY_F64 || any == TSI_ANY_INT || any == TSI_ANY_OPT_NUM) {
        memcpy(&word, at, sizeof word);
      } else {
        word = (uint64_t)(uintptr_t)ts_load_ptr(at);
      }
      v = (void *)(uintptr_t)word;
      // An object the compiler laid out is written by the writer a described
      // box of its type has, so it is put in one for as long as that takes.
      if (any == TSI_ANY_DESC) {
        if (v && v != tsi_null) {
          if (a->eops->dup) a->eops->dup(v);
          v = held = tsi_unknown_desc(v, a->eops->desc);
          held_drop = tsi_unknown_ops->drop;
        }
        any = TSI_ANY_UNKNOWN;
      }
      f->i++;
      break;
    }
  }
}
