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
#include "json.h"

#include "except.h"
#include "rt.h"
#include "text.h"

#include <math.h>
#include "buf.h"

#include <stdlib.h>
#include <string.h>

typedef struct {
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
} Json;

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
static TsBuf shared_buf;
static int shared_busy;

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
  Json *j = calloc(1, sizeof *j);
  if (!j) trap("out of memory building JSON");
  j->fresh = 1;
  j->ascii = 1;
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
static inline size_t plain_run(const char *p, size_t n) {
  size_t i = 0;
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
    if (!needs_escape_byte(c)) {
      run++;
      continue;
    }
    char *o = reserve(j, run + 8);
    memcpy(o, p + i - run, run);
    o += run;
    run = 0;
    if (c < 0x20) {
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

static void write_bytes(Json *j, const char *p, size_t n) {
  char *o = reserve(j, sep_room(j) + n + 2);
  o = sep_at(j, o);
  *o++ = '"';
  size_t plain = plain_run(p, n);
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
  write_bytes(j, ts_str_flatten(s), (size_t)s->len);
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
  size_t n = k ? (size_t)k->len : 0;
  char *o = reserve(j, sep_room(j) + n + 2);
  o = sep_at(j, o);
  if (n) {
    o = tsi_copy_small(o, ts_str_flatten(k), n);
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
    o = tsi_copy_small(o, ts_str_flatten(k), n);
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
    const char *p = ts_str_flatten(v);
    size_t plain = plain_run(p, n);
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
    const char *p = ts_str_flatten(v);
    size_t plain = plain_run(p, n);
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
  ts_json_str(w, k);
  char *o = reserve(j, 2);
  *o++ = ':';
  if (j->indent_n) *o++ = ' ';
  j->b.len = (size_t)(o - j->b.data);
  j->pending = 1;
}

void ts_json_lit_key(void *w, TsString *pre) {
  Json *j = w;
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
    TsString *s;
    memcpy(&s, a->data + i * 8, sizeof s);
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
    TsString *s;
    memcpy(&s, a->data + i * 8, sizeof s);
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
      const char *p = ts_str_flatten(s);
      size_t plain = plain_run(p, m);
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
  if (j->shared) {
    // Hand the buffer back to the loop with whatever capacity it reached.
    shared_buf = j->b;
    shared_busy = 0;
  } else {
    free(j->b.data);
  }
  free(j);
  return out;
}
