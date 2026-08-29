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
#include <stdlib.h>
#include <string.h>

typedef struct {
  char *buf;
  size_t len;
  size_t cap;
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
} Json;

static void grow(Json *j, size_t need) {
  if (j->len + need <= j->cap) return;
  size_t want = j->cap ? j->cap * 2 : 256;
  while (want < j->len + need) want *= 2;
  char *b = realloc(j->buf, want);
  if (!b) trap("out of memory building JSON");
  j->buf = b;
  j->cap = want;
}

static void put(Json *j, const char *p, size_t n) {
  if (!n) return;
  grow(j, n);
  memcpy(j->buf + j->len, p, n);
  j->len += n;
}

static void put1(Json *j, char c) {
  grow(j, 1);
  j->buf[j->len++] = c;
}

#define LIT(j, s) put((j), (s), sizeof(s) - 1)

// The comma, the newline and the indent, which every value and every name owes
// unless it is the first thing in its container or a name has already paid.
static void sep(Json *j) {
  if (j->pending) {
    j->pending = 0;
    return;
  }
  if (!j->fresh) put1(j, ',');
  j->fresh = 0;
  // Indentation is what a container puts before the things inside it, so the
  // outermost value gets none: a document does not start with a newline.
  if (!j->indent_n || j->depth == 0) return;
  put1(j, '\n');
  for (int32_t i = 0; i < j->depth; i++) put(j, j->indent, (size_t)j->indent_n);
}

void *ts_json_begin(double space, TsString *text) {
  Json *j = calloc(1, sizeof *j);
  if (!j) trap("out of memory building JSON");
  j->fresh = 1;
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
  return j;
}

// A string, escaped the way the standard says and no further: the quote, the
// backslash, the five short forms, and everything below a space as `\u00xx`.
// A byte at or above one is passed through, so UTF-8 travels as itself and
// DEL is not escaped, which is what both engines print.
static void write_string(Json *j, TsString *s) {
  put1(j, '"');
  if (!s) {
    put1(j, '"');
    return;
  }
  const char *p = tsi_cstr(s);
  size_t n = (size_t)s->len;
  size_t run = 0;
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)p[i];
    const char *esc = NULL;
    char u[7];
    switch (c) {
      case '"': esc = "\\\""; break;
      case '\\': esc = "\\\\"; break;
      case '\b': esc = "\\b"; break;
      case '\f': esc = "\\f"; break;
      case '\n': esc = "\\n"; break;
      case '\r': esc = "\\r"; break;
      case '\t': esc = "\\t"; break;
      default:
        if (c < 0x20) {
          static const char *hex = "0123456789abcdef";
          u[0] = '\\';
          u[1] = 'u';
          u[2] = '0';
          u[3] = '0';
          u[4] = hex[(c >> 4) & 15];
          u[5] = hex[c & 15];
          u[6] = 0;
          esc = u;
        }
        break;
    }
    if (!esc) {
      run++;
      continue;
    }
    put(j, p + i - run, run);
    run = 0;
    put(j, esc, strlen(esc));
  }
  put(j, p + n - run, run);
  put1(j, '"');
}

void ts_json_str(void *w, TsString *s) {
  Json *j = w;
  sep(j);
  write_string(j, s);
}

// A number is what `String(n)` answers, which is already written down once in
// `ts_num_to_str` and must not be written down twice. What JSON adds is that
// anything not finite is `null`, which is the one place the two disagree.
void ts_json_num(void *w, double v) {
  Json *j = w;
  sep(j);
  if (!isfinite(v)) {
    LIT(j, "null");
    return;
  }
  TsString *s = ts_num_to_str(v);
  put(j, tsi_cstr(s), (size_t)s->len);
  ts_str_drop(s);
}

void ts_json_bool(void *w, int32_t v) {
  Json *j = w;
  sep(j);
  if (v) LIT(j, "true");
  else LIT(j, "false");
}

void ts_json_null(void *w) {
  Json *j = w;
  sep(j);
  LIT(j, "null");
}

void ts_json_key(void *w, TsString *k) {
  Json *j = w;
  sep(j);
  write_string(j, k);
  put1(j, ':');
  if (j->indent_n) put1(j, ' ');
  j->pending = 1;
}

// The name a typed array's element has, which is its index as decimal. That is
// what makes `JSON.stringify(bytes)` an object rather than an array, which
// surprises people and is what both engines do.
void ts_json_index(void *w, double i) {
  Json *j = w;
  TsString *s = ts_num_to_str(i);
  ts_json_key(w, s);
  ts_str_drop(s);
  (void)j;
}

static void open(Json *j, char c) {
  sep(j);
  put1(j, c);
  j->depth++;
  j->fresh = 1;
}

// An empty container is two characters with nothing between them, whatever the
// indentation is: the newline is owed by a first element that never came.
static void close_at(Json *j, char c) {
  j->depth--;
  if (!j->fresh && j->indent_n) {
    put1(j, '\n');
    for (int32_t i = 0; i < j->depth; i++) put(j, j->indent, (size_t)j->indent_n);
  }
  put1(j, c);
  j->fresh = 0;
}

void ts_json_obj_open(void *w) { open(w, '{'); }
void ts_json_obj_close(void *w) { close_at(w, '}'); }
void ts_json_arr_open(void *w) { open(w, '['); }
void ts_json_arr_close(void *w) { close_at(w, ']'); }

TsString *ts_json_end(void *w) {
  Json *j = w;
  char *b = tsi_bump_k(j->len + 1, TS_K_STR_DATA);
  memcpy(b, j->buf, j->len);
  b[j->len] = '\0';
  TsString *out = tsi_str_alloc(b, (int64_t)j->len);
  free(j->buf);
  free(j);
  return out;
}
