// `Headers`, `Request` and `Response`: the Fetch Standard's objects, with no
// wire under them.
//
// They are here rather than in `http.c` because who builds one is not only a
// server. A client fetches one, an HTTP/2 stream carries one, a WASI host
// hands one over, and a program writes `new Response(body)` with nothing
// listening anywhere; under `--target wasm32-browser` the page's own `fetch`
// answers one and there is no server at all. So the objects are a unit every
// build carries and the server is a unit a build may leave out.
//
// **One layout for both halves.** A request carries a method and a target and
// a response carries a status, and nothing else about them differs enough to
// be worth two objects and two counting pairs; the type checker is what keeps
// `res.method` from compiling.
//
// **A message borrows until something keeps it.** A request's method, target
// and header rows are slices into the loop's read buffer, and `req.method` is
// what turns one into a string, so a handler that answers a constant
// allocates nothing at all. The slices point into a buffer the next read
// overwrites, so a message whose count is above one when its turn ends is
// detached: every slice is copied and the object stops borrowing. That is a
// real copy, and it happens exactly when a program asked for it.
//
// **Who fills a body is a table.** A server connection, a client request, an
// HTTP/2 stream and a page's `fetch` all fill a message a program already
// has, and what the message asks any of them is the same two questions:
// `TsBodyOps` in `http.h` is that table, and it is why nothing here names a
// socket.
#include "blob.h"
#include "formdata.h"
#include "message.h"
#include "picohttpparser.h"

#include "async.h"
#include "arraybuffer.h"
#include "collections.h"
#include "json.h"
#include "encoding.h"
#include "emitter.h"
#include "except.h"
#include "rt.h"
#include "stream.h"
#include "text.h"
#include "url.h"
#include "fs.h"

#include <stdlib.h>
#include <string.h>

// ----------------------------------------------------------------- headers

// A request line's method and target, which every request has and which
// last as long as it does: from the arena, sized by the length kept beside
// the pointer, where `malloc` and `free` were a fifth of a request's
// allocator time.
static char *line_dup(const char *p, size_t n) {
  char *out = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(out, p, n);
  out[n] = '\0';
  return out;
}

// A header row's name or value, from the arena for the same reason, and
// given back by the length the row keeps.
static char *hdr_dup(const char *p, size_t n) { return line_dup(p, n); }
static void hdr_free(const char *p, int32_t n) {
  if (p) tsi_bump_free((void *)(uintptr_t)p, (size_t)n + 1);
}

static void row_free_value(const HeaderRow *r) {
  if (!(r->kept & HDR_VALUE_KEPT)) hdr_free(r->value, r->value_len);
}

static void row_free(const HeaderRow *r) {
  if (!(r->kept & HDR_NAME_KEPT)) hdr_free(r->name, r->name_len);
  row_free_value(r);
}

// Whether a string's bytes outlive every list, which a literal's do and so do
// those of anything made persistent: nothing frees them, and a flat one ends
// in the terminator a row's bytes are read up to.
static int lasting(const TsString *s) { return s && s->rc == TS_RC_PERSISTENT && s->kind == TS_STR_FLAT; }



TsHeaders *tsi_headers_new(int32_t owned) {
  TsHeaders *h = ts_alloc((int64_t)sizeof(TsHeaders));
  h->rc = 1;
  h->kind = TS_OBJ_HEADERS;
  h->owned = owned;
  h->rows = h->inline_rows;
  h->cap = (int32_t)(sizeof h->inline_rows / sizeof h->inline_rows[0]);
  return h;
}

void tsi_headers_clear(TsHeaders *h) {
  if (h->owned) {
    for (int32_t i = 0; i < h->n; i++) row_free(&h->rows[i]);
  }
  h->n = 0;
}

void ts_headers_dup(void *p) {
  TsHeaders *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("dup of Headers whose count is already negative", h);
  if (h->kind != TS_OBJ_HEADERS)
    rc_fail("dup of Headers with a corrupt kind, probably already freed", h);
#endif
  h->rc++;
}

void ts_headers_drop(void *p) {
  TsHeaders *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("drop of Headers whose count is already negative", h);
  if (h->kind != TS_OBJ_HEADERS)
    rc_fail("drop of Headers with a corrupt kind, probably already freed", h);
#endif
  if (--h->rc > 0) return;
  tsi_headers_clear(h);
  if (h->rows != h->inline_rows) free(h->rows);
  ts_free(h, (int64_t)sizeof(TsHeaders));
}

TS_ELEM_OPS(ts_elem_headers, void, ts_headers_dup, ts_headers_drop);

static int headers_room(TsHeaders *h) {
  if (h->n < h->cap) return 1;
  int32_t cap = h->cap ? h->cap * 2 : 8;
  HeaderRow *rows;
  if (h->rows == h->inline_rows) {
    rows = malloc(sizeof(HeaderRow) * (size_t)cap);
    if (!rows) return 0;
    memcpy(rows, h->inline_rows, sizeof(HeaderRow) * (size_t)h->n);
  } else {
    rows = realloc(h->rows, sizeof(HeaderRow) * (size_t)cap);
    if (!rows) return 0;
  }
  h->rows = rows;
  h->cap = cap;
  return 1;
}

void tsi_headers_borrow(TsHeaders *h, const char *n, size_t nn, const char *v,
                           size_t vn) {
  if (!headers_room(h)) return;
  h->rows[h->n].name = n;
  h->rows[h->n].name_len = (int32_t)nn;
  h->rows[h->n].value = v;
  h->rows[h->n].value_len = (int32_t)vn;
  h->rows[h->n].kept = 0;
  h->n++;
}

enum { LINE_METHOD_KEPT = 1, LINE_URL_KEPT = 2 };

void tsi_msg_line_free(TsMessage *m) {
  if (!m->owned) return;
  if (m->method && !(m->line_kept & LINE_METHOD_KEPT))
    tsi_bump_free((void *)(uintptr_t)m->method, (size_t)m->method_len + 1);
  if (m->url && !(m->line_kept & LINE_URL_KEPT)) tsi_bump_free((void *)(uintptr_t)m->url, (size_t)m->url_len + 1);
  m->method = NULL;
  m->url = NULL;
  m->owned = 0;
  m->line_kept = 0;
}

static char *dup_slice(const char *p, size_t n) {
  char *out = malloc(n + 1);
  if (!out) return NULL;
  memcpy(out, p, n);
  out[n] = '\0';
  return out;
}

// Copies every row's bytes out of whatever they were pointing at. Called when
// a request outlives the turn it arrived in, and when a response header is set
// on a `Headers` that was still borrowing.
static void headers_detach(TsHeaders *h) {
  if (h->owned) return;
  for (int32_t i = 0; i < h->n; i++) {
    char *n = hdr_dup(h->rows[i].name, (size_t)h->rows[i].name_len);
    char *v = hdr_dup(h->rows[i].value, (size_t)h->rows[i].value_len);
    h->rows[i].name = n;
    h->rows[i].value = v;
    h->rows[i].kept = 0;
  }
  h->owned = 1;
}

// HTTP field names are case-insensitive, and so are the tokens the framing
// fields carry: `Chunked` and `100-Continue` are what they say they are. The
// parser hands both over as they were sent rather than folded, so the
// comparison is what folds.
//
// Both sides, not one. This used to fold the stored name against a `want` the
// comment promised was lower case, which was true of every caller inside this
// file and not of `Headers.get`, whose `want` is whatever the program wrote:
// `h.set("Content-Type", ...)` then `h.get("CONTENT-TYPE")` answered null.
int tsi_header_fold_eq(const char *p, int32_t n, const char *want, size_t wn) {
  if ((size_t)n != wn) return 0;
  for (size_t i = 0; i < wn; i++) {
    char a = p[i];
    char b = want[i];
    if (a >= 'A' && a <= 'Z') a = (char)(a + 32);
    if (b >= 'A' && b <= 'Z') b = (char)(b + 32);
    if (a != b) return 0;
  }
  return 1;
}

// Two names in the order iteration puts them, folded, which is what makes the
// sort stable against the case the wire happened to use.
static int name_cmp(const HeaderRow *a, const HeaderRow *b) {
  int32_t n = a->name_len < b->name_len ? a->name_len : b->name_len;
  for (int32_t i = 0; i < n; i++) {
    char x = a->name[i];
    char y = b->name[i];
    if (x >= 'A' && x <= 'Z') x = (char)(x + 32);
    if (y >= 'A' && y <= 'Z') y = (char)(y + 32);
    if (x != y) return x < y ? -1 : 1;
  }
  return a->name_len - b->name_len;
}

int tsi_header_name_is(const HeaderRow *r, const char *want, size_t n) {
  return tsi_header_fold_eq(r->name, r->name_len, want, n);
}

int32_t tsi_headers_find(TsHeaders *h, const char *name, size_t n) {
  for (int32_t i = 0; i < h->n; i++) {
    if (tsi_header_name_is(&h->rows[i], name, n)) return i;
  }
  return -1;
}

TsString *tsi_msg_str_of(const char *p, size_t n) {
  char *b = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(b, p, n);
  b[n] = '\0';
  return tsi_str_alloc(b, (int64_t)n);
}

// The same, for bytes that arrived as a body rather than as a header and so
// have not been past a validator. Reading one as text is a decode, and node
// replaces each maximal invalid subpart with one U+FFFD; the measure is the
// pass that finds out, so a body that is valid, which is almost all of them,
// pays nothing for the check.
static TsString *str_utf8(const char *p, size_t n) {
  if (tsi_utf8_measure(p, n) >= 0) return tsi_msg_str_of(p, n);
  size_t fixed_n = 0;
  int64_t u16 = 0;
  char *fixed = tsi_utf8_repair(p, n, &fixed_n, &u16);
  if (!fixed) return ts_str_new_lit("");
  return tsi_str_own(fixed, (int64_t)fixed_n, u16);
}

// The one field the Fetch standard never combines.
//
// Every other name appended twice becomes one row holding both values joined
// by a comma, because that is what the field grammar says a repeated field
// means. `Set-Cookie` is not that grammar: its value may contain a comma in a
// date, so two of them joined cannot be taken apart again. The standard
// therefore keeps them as separate rows and gives `getSetCookie` to read them,
// which is why this file's row list may hold a duplicate name at all.
static int is_set_cookie(const char *n, size_t len) {
  return tsi_header_fold_eq(n, (int32_t)len, "set-cookie", 10);
}

// `Headers.get`, which answers `null` rather than `undefined` when there is no
// such field. That is the whole reason the runtime is handed the program's null
// singleton at startup: a null pointer already means `undefined`.
//
// Every row with the name, joined by a comma and a space, which is what the
// standard says `get` answers whether the values arrived as one field or
// several. Only `Set-Cookie` can be more than one row here, so this is the
// single-row read for every other name.
void *ts_headers_get(TsHeaders *h, TsString *name) {
  const char *n = tsi_cstr(name);
  size_t nn = strlen(n);
  int32_t at = tsi_headers_find(h, n, nn);
  if (at < 0) return tsi_null;
  size_t total = 0;
  int32_t rows = 0;
  for (int32_t i = at; i < h->n; i++) {
    if (!tsi_header_name_is(&h->rows[i], n, nn)) continue;
    total += (size_t)h->rows[i].value_len;
    rows++;
  }
  if (rows == 1) return tsi_msg_str_of(h->rows[at].value, (size_t)h->rows[at].value_len);
  total += (size_t)(rows - 1) * 2;
  char *b = tsi_bump_k(total + 1, TS_K_STR_DATA);
  size_t off = 0;
  for (int32_t i = at; i < h->n; i++) {
    if (!tsi_header_name_is(&h->rows[i], n, nn)) continue;
    if (off) {
      b[off++] = ',';
      b[off++] = ' ';
    }
    memcpy(b + off, h->rows[i].value, (size_t)h->rows[i].value_len);
    off += (size_t)h->rows[i].value_len;
  }
  b[off] = '\0';
  return tsi_str_alloc(b, (int64_t)off);
}

// One row added, whatever is already there.
static void headers_push_kept(TsHeaders *h, const char *n, size_t nn, const char *v,
                              size_t vn, uint8_t kept) {
  if (!headers_room(h)) return;
  h->rows[h->n].name = kept & HDR_NAME_KEPT ? n : hdr_dup(n, nn);
  h->rows[h->n].name_len = (int32_t)nn;
  h->rows[h->n].value = kept & HDR_VALUE_KEPT ? v : hdr_dup(v, vn);
  h->rows[h->n].value_len = (int32_t)vn;
  h->rows[h->n].kept = kept;
  h->n++;
}

static void headers_push(TsHeaders *h, const char *n, size_t nn, const char *v,
                         size_t vn) {
  headers_push_kept(h, n, nn, v, vn, 0);
}

// A row of another list, whose lasting bytes stay pointed at.
static void headers_push_row(TsHeaders *h, const TsHeaders *from, const HeaderRow *r) {
  headers_push_kept(h, r->name, (size_t)r->name_len, r->value, (size_t)r->value_len,
                    from->owned ? r->kept : 0);
}

// `Headers.append`, which adds a value rather than replacing one.
static void headers_append_kept(TsHeaders *h, const char *n, size_t nn,
                                const char *v, size_t vn, uint8_t kept) {
  headers_detach(h);
  int32_t at = tsi_headers_find(h, n, nn);
  if (at < 0 || is_set_cookie(n, nn)) {
    headers_push_kept(h, n, nn, v, vn, kept);
    return;
  }
  // Joined into the row that is there, so `get` reads one value and the
  // rendering writes one field, which is what the grammar means.
  size_t old = (size_t)h->rows[at].value_len;
  char *both = tsi_bump_k(old + 2 + vn + 1, TS_K_STR_DATA);
  memcpy(both, h->rows[at].value, old);
  both[old] = ',';
  both[old + 1] = ' ';
  memcpy(both + old + 2, v, vn);
  both[old + 2 + vn] = '\0';
  row_free_value(&h->rows[at]);
  h->rows[at].value = both;
  h->rows[at].value_len = (int32_t)(old + 2 + vn);
  h->rows[at].kept &= (uint8_t)~HDR_VALUE_KEPT;
}

static void headers_append_slice(TsHeaders *h, const char *n, size_t nn,
                                 const char *v, size_t vn) {
  headers_append_kept(h, n, nn, v, vn, 0);
}

void ts_headers_append(TsHeaders *h, TsString *name, TsString *value) {
  const char *n = tsi_cstr(name);
  const char *v = tsi_cstr(value);
  const uint8_t kept = (uint8_t)((lasting(name) ? HDR_NAME_KEPT : 0) | (lasting(value) ? HDR_VALUE_KEPT : 0));
  headers_append_kept(h, n, strlen(n), v, strlen(v), kept);
}

// The rows in the order the standard iterates them, which is sorted by name.
//
// It is a sort rather than a stored order because `append` joins into whatever
// row is already there: the list is in insertion order and iteration is not,
// and node, bun and every browser agree on the second. `set-cookie` is the one
// name that keeps several rows, and those stay in the order they arrived.
//
// Answers a freshly allocated index rather than reordering in place, because
// `getSetCookie` and the rendering both read the insertion order and a sort
// under them would change the wire.
static int32_t *headers_order(TsHeaders *h) {
  if (h->n <= 0) return NULL;
  int32_t *idx = malloc(sizeof(int32_t) * (size_t)h->n);
  if (!idx) return NULL;
  for (int32_t i = 0; i < h->n; i++) idx[i] = i;
  // Insertion sort: a header set is a handful of rows and this keeps equal
  // names in the order they arrived, which is what `set-cookie` needs.
  for (int32_t i = 1; i < h->n; i++) {
    int32_t v = idx[i];
    int32_t j = i - 1;
    while (j >= 0 && name_cmp(&h->rows[idx[j]], &h->rows[v]) > 0) {
      idx[j + 1] = idx[j];
      j--;
    }
    idx[j + 1] = v;
  }
  return idx;
}

// The name in lower case, which is what a program reads back: node's
// `Headers` hold what they were given folded, and a client already folds what
// it takes off the wire.
TsString *tsi_header_name_of(const HeaderRow *r) {
  char small[80];
  size_t n = (size_t)r->name_len;
  if (n >= sizeof small) return tsi_msg_str_of(r->name, n);
  for (size_t i = 0; i < n; i++) {
    char c = r->name[i];
    small[i] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
  }
  return tsi_msg_str_of(small, n);
}

// `new Headers(other)`, which is a copy and not a second name for one set.
//
// The standard fills a fresh header list from the init, so mutating either
// afterwards leaves the other alone; a program that aliased them would see a
// request change after it was made.
TsHeaders *ts_headers_copy(TsHeaders *from) {
  TsHeaders *h = tsi_headers_new(1);
  if (!from) return h;
  for (int32_t i = 0; i < from->n; i++) headers_push_row(h, from, &from->rows[i]);
  return h;
}

TsArray *ts_headers_keys(TsHeaders *h) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  int32_t *idx = headers_order(h);
  for (int32_t i = 0; i < h->n; i++) {
    ts_store_ptr(ts_array_push_slot(out), tsi_header_name_of(&h->rows[idx ? idx[i] : i]));
  }
  free(idx);
  return out;
}

TsArray *ts_headers_values(TsHeaders *h) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  int32_t *idx = headers_order(h);
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *r = &h->rows[idx ? idx[i] : i];
    ts_store_ptr(ts_array_push_slot(out), tsi_msg_str_of(r->value, (size_t)r->value_len));
  }
  free(idx);
  return out;
}

// `[...headers]`, as an array of two-element arrays. A tuple is a layout the
// compiler owns and the runtime has never seen one, so what crosses is the
// shape both ends already have.
TsArray *ts_headers_entries(TsHeaders *h) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_array);
  int32_t *idx = headers_order(h);
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *r = &h->rows[idx ? idx[i] : i];
    TsArray *pair = ts_array_new(TS_PTR, 2, &ts_elem_str);
    ts_store_ptr(pair->data, tsi_header_name_of(r));
    ts_store_ptr(pair->data + TS_PTR, tsi_msg_str_of(r->value, (size_t)r->value_len));
    ts_store_ptr(ts_array_push_slot(out), pair);
  }
  free(idx);
  return out;
}

// `forEach`, which is `entries()` with the pair the other way round and a call
// per row instead of an array of them.
//
// The snapshot is taken first, because a listener may add or remove a field
// while it runs and node's own walk is over the set as it was: the entries are
// built and then walked, which is the same order `entries()` produces and the
// same rule `runtime/emitter.c` follows for a listener list.
void ts_headers_for_each(TsHeaders *h, void *closure) {
  TsArray *rows = ts_headers_entries(h);
  TsClosureRef *c = closure;
  void (*f)(void *, void *, void *, int64_t) = (void (*)(void *, void *, void *, int64_t))c->code;
  for (int64_t i = 0; i < rows->len; i++) {
    TsArray *pair = ts_load_ptr(rows->data + i * TS_PTR);
    void *name = ts_load_ptr(pair->data);
    void *value = ts_load_ptr(pair->data + TS_PTR);
    // Node hands the value first and the name second, which reads backwards
    // and is what the standard says.
    f(c->env, value, name, 2);
  }
  ts_array_drop(rows);
}

// `getSetCookie`, which is the one field a program has to read row by row.
TsArray *ts_headers_set_cookie(TsHeaders *h) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (int32_t i = 0; i < h->n; i++) {
    if (!tsi_header_name_is(&h->rows[i], "set-cookie", 10)) continue;
    ts_store_ptr(ts_array_push_slot(out), tsi_msg_str_of(h->rows[i].value, (size_t)h->rows[i].value_len));
  }
  return out;
}

int32_t ts_headers_has(TsHeaders *h, TsString *name) {
  const char *n = tsi_cstr(name);
  return tsi_headers_find(h, n, strlen(n)) >= 0;
}

void ts_headers_set(TsHeaders *h, TsString *name, TsString *value) {
  headers_detach(h);
  const char *n = tsi_cstr(name);
  const char *v = tsi_cstr(value);
  size_t nn = strlen(n);
  int32_t at = tsi_headers_find(h, n, nn);
  size_t vn = strlen(v);
  const uint8_t value_kept = lasting(value) ? HDR_VALUE_KEPT : 0;
  const char *vc = value_kept ? v : hdr_dup(v, vn);
  if (at >= 0) {
    row_free_value(&h->rows[at]);
    h->rows[at].value = vc;
    h->rows[at].value_len = (int32_t)vn;
    h->rows[at].kept = (uint8_t)((h->rows[at].kept & HDR_NAME_KEPT) | value_kept);
    // Any further row with the same name goes: `set` replaces the field, and
    // only `Set-Cookie` can have been more than one to begin with.
    int32_t out = at + 1;
    for (int32_t i = at + 1; i < h->n; i++) {
      if (tsi_header_name_is(&h->rows[i], n, nn)) {
        row_free(&h->rows[i]);
        continue;
      }
      h->rows[out++] = h->rows[i];
    }
    h->n = out;
    return;
  }
  if (!headers_room(h)) {
    if (!value_kept) hdr_free(vc, (int32_t)vn);
    return;
  }
  const uint8_t name_kept = lasting(name) ? HDR_NAME_KEPT : 0;
  h->rows[h->n].name = name_kept ? n : hdr_dup(n, nn);
  h->rows[h->n].name_len = (int32_t)nn;
  h->rows[h->n].value = vc;
  h->rows[h->n].value_len = (int32_t)vn;
  h->rows[h->n].kept = (uint8_t)(name_kept | value_kept);
  h->n++;
}

// Every row with the name, not the first: `Set-Cookie` may be several and
// deleting one of them would leave a field the program asked to be rid of.
void ts_headers_delete(TsHeaders *h, TsString *name) {
  const char *n = tsi_cstr(name);
  size_t nn = strlen(n);
  int32_t out = 0;
  for (int32_t i = 0; i < h->n; i++) {
    if (tsi_header_name_is(&h->rows[i], n, nn)) {
      if (h->owned) row_free(&h->rows[i]);
      continue;
    }
    h->rows[out++] = h->rows[i];
  }
  h->n = out;
}

// ------------------------------------------------- filling from an init
//
// The standard's "fill a header list" for an init that is a value: an array
// of pairs, a record or another `Headers`, each entry going through `append`
// as the standard words it. That is where a value is normalised and a name
// or a value that is no header is a `TypeError`; an init written out at the
// call goes through `ts_headers_append`, which cannot raise.

static int header_name_ok(const char *n, size_t len) {
  if (!len) return 0;
  for (size_t i = 0; i < len; i++) {
    unsigned char c = (unsigned char)n[i];
    if ((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')) continue;
    if (c && strchr("!#$%&'*+-.^_`|~", c)) continue;
    return 0;
  }
  return 1;
}

static int http_whitespace(char c) { return c == ' ' || c == '\t' || c == '\n' || c == '\r'; }

// A value as the standard normalises it, without the white space round it.
static void header_value_trim(const char **v, size_t *n) {
  while (*n && http_whitespace((*v)[0])) (*v)++, (*n)--;
  while (*n && http_whitespace((*v)[*n - 1])) (*n)--;
}

enum { FILL_OK = 0, FILL_BAD_NAME, FILL_BAD_VALUE };

static int headers_fill_one(TsHeaders *h, TsString *name, TsString *value) {
  const char *n = tsi_bytes(name);
  size_t nn = (size_t)name->len;
  const char *v = tsi_bytes(value);
  size_t vn = (size_t)value->len;
  header_value_trim(&v, &vn);
  if (!header_name_ok(n, nn)) return FILL_BAD_NAME;
  for (size_t i = 0; i < vn; i++) {
    if (v[i] == '\0' || v[i] == '\n' || v[i] == '\r') return FILL_BAD_VALUE;
  }
  // A trimmed value is kept only where it still ends at the terminator.
  const int value_kept = lasting(value) && v + vn == tsi_bytes(value) + value->len;
  headers_append_kept(h, n, nn, v, vn,
                      (uint8_t)((lasting(name) ? HDR_NAME_KEPT : 0) | (value_kept ? HDR_VALUE_KEPT : 0)));
  return FILL_OK;
}

// The refusal, quoting what was given as it was read: a value may hold a
// NUL, which is one of the three bytes that make it no value, so the message
// is built as a string rather than as C text.
[[noreturn]] static void headers_fill_refuse(int why, TsString *name, TsString *value) {
  TsString *given = why == FILL_BAD_NAME ? name : value;
  const char *quoted = tsi_bytes(given);
  size_t gn = (size_t)given->len;
  if (why == FILL_BAD_VALUE) header_value_trim(&quoted, &gn);
  const char *head = "Headers.append: \"";
  const char *tail = why == FILL_BAD_NAME ? "\" is an invalid header name."
                                          : "\" is an invalid header value.";
  size_t hn = strlen(head), tn = strlen(tail);
  char *text = malloc(hn + gn + tn + 1);
  if (!text) trap("out of memory refusing a header");
  memcpy(text, head, hn);
  memcpy(text + hn, quoted, gn);
  memcpy(text + hn + gn, tail, tn);
  TsString *message = tsi_msg_str_of(text, hn + gn + tn);
  free(text);
  if (!tsi_error_size) tsi_throw_message(tsi_cstr(message));
  TsString *kind = ts_str_new_lit("TypeError");
  void *error = tsi_error_strings("TypeError", kind, message);
  ts_str_drop(kind);
  ts_str_drop(message);
  ts_throw(error, tsi_error_ops);
}

void ts_headers_fill(TsHeaders *h, TsString *name, TsString *value) {
  int why = headers_fill_one(h, name, value);
  if (why) headers_fill_refuse(why, name, value);
}

// A record's own enumerable properties, in the order the object lists them.
void ts_headers_fill_record(TsHeaders *h, TsMap *record) {
  if (!record) return;
  TsArray *order = tsi_record_order(record);
  int64_t n = order ? order->len : tsi_map_slots(record);
  int why = FILL_OK;
  TsString *name = NULL;
  void *value = NULL;
  for (int64_t i = 0; i < n && !why; i++) {
    if (!tsi_map_at(record, tsi_record_position(order, i), &name, &value)) continue;
    why = headers_fill_one(h, name, value);
  }
  ts_array_drop(order);
  if (why) headers_fill_refuse(why, name, value);
}

// `new Headers([["a", "1"], ...])`, each list a name and a value.
void ts_headers_fill_lists(TsHeaders *h, TsArray *lists) {
  if (!lists) return;
  for (int64_t i = 0; i < lists->len; i++) {
    TsArray *pair = ts_load_ptr(lists->data + i * TS_PTR);
    if (!pair || pair->len != 2) {
      char msg[160];
      snprintf(msg, sizeof msg, "Headers constructor: expected name/value pair to be length 2, found %lld.",
               (long long)(pair ? pair->len : 0));
      tsi_throw_named("TypeError", msg);
    }
    ts_headers_fill(h, ts_load_ptr(pair->data), ts_load_ptr(pair->data + TS_PTR));
  }
}

// Another `Headers`, whose rows were each through `append` once already.
void ts_headers_fill_from(TsHeaders *h, TsHeaders *from) {
  if (!from || from == h) return;
  for (int32_t i = 0; i < from->n; i++) {
    const HeaderRow *r = &from->rows[i];
    headers_append_kept(h, r->name, (size_t)r->name_len, r->value, (size_t)r->value_len,
                        from->owned ? r->kept : 0);
  }
}

static void headers_remove(TsHeaders *h, const char *n, size_t nn) {
  headers_detach(h);
  int32_t out = 0;
  for (int32_t i = 0; i < h->n; i++) {
    if (tsi_header_name_is(&h->rows[i], n, nn)) {
      row_free(&h->rows[i]);
      continue;
    }
    h->rows[out++] = h->rows[i];
  }
  h->n = out;
}


// A body still arriving belongs to the connection reading it, and these are
// the two things a message needs from one. They are defined with the
// connection rather than here because that is where the state they touch is;
// what a message knows is only that it has one.

TsMessage *tsi_msg_new(void) {
  // `ts_alloc` hands back a block that is already zero, which is what every
  // field but the three below wants. Clearing it again here was a second
  // memset of the whole message, twice a request: one for what was asked and
  // one for what is being answered.
  TsMessage *m = ts_alloc((int64_t)sizeof(TsMessage));
  m->rc = 1;
  m->kind = TS_OBJ_MSG;
  m->status = 200;
  return m;
}

// A handler's answer, which is a `Response` or a promise of one, and says
// which in the kind word every counted object starts with.
void ts_await_msg_dup(void *p) {
  if (!p) return;
  if (((const TsCounted *)p)->kind == TS_OBJ_PROMISE) ts_promise_dup(p);
  else ts_msg_dup(p);
}

void ts_await_msg_drop(void *p) {
  if (!p) return;
  if (((const TsCounted *)p)->kind == TS_OBJ_PROMISE) ts_promise_drop(p);
  else ts_msg_drop(p);
}

void ts_msg_dup(void *p) {
  TsMessage *m = p;
  if (!m || m->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (m->rc < 0) rc_fail("dup of a Request or Response whose count is negative", m);
  if (m->kind != TS_OBJ_MSG)
    rc_fail("dup of a Request or Response with a corrupt kind", m);
#endif
  m->rc++;
}

void ts_msg_drop(void *p) {
  TsMessage *m = p;
  if (!m || m->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (m->rc < 0) rc_fail("drop of a Request or Response whose count is negative", m);
  if (m->kind != TS_OBJ_MSG)
    rc_fail("drop of a Request or Response with a corrupt kind", m);
#endif
  if (--m->rc > 0) return;
  tsi_msg_forget_line(m);
  tsi_msg_line_free(m);
  if (m->raw_owned) free((void *)(uintptr_t)m->raw);
  free(m->status_text);
  if (m->srv) {
    free(m->srv->out);
    free(m->srv->pend);
    free(m->srv->early);
    if (m->srv->done) ts_promise_drop(m->srv->done);
    if (m->srv->req) ts_msg_drop(m->srv->req);
    if (m->srv->trailers) ts_headers_drop(m->srv->trailers);
    tsi_listeners_free(&m->srv->end_callbacks);
    free(m->srv);
    m->srv = NULL;
  }
  if (m->stream) {
    // The connection is what fills it and the connection is going, so the
    // stream is told before it is dropped: a stream still expecting bytes
    // would otherwise cancel a source that no longer exists.
    tsi_stream_detach(m->stream);
    ts_stream_drop(m->stream);
  }
  if (m->body) ts_str_drop(m->body);
  if (m->headers) ts_headers_drop(m->headers);
  if (m->conn) m->conn_ops->forget(m->conn, m);
  if (m->socket) m->socket_drop(m->socket);
  if (m->trailers) ts_headers_drop(m->trailers);
  if (m->signal) ts_signal_drop(m->signal);
  if (m->referrer) ts_str_drop(m->referrer);
  if (m->integrity) ts_str_drop(m->integrity);
  // A message that was never handed its body still holds what registered for
  // it, and one of those listeners may have captured the message: the count
  // would then never reach here at all if this were the only place they were
  // let go of, which is why `tsi_msg_deliver_body` clears them the moment the body
  // is over. This is the message nothing listened to.
  tsi_listeners_free(&m->on_data);
  tsi_listeners_free(&m->on_end);
  tsi_listeners_free(&m->on_close);
  tsi_listeners_free(&m->on_finish);
  tsi_listeners_free(&m->on_error);
  tsi_listeners_free(&m->on_aborted);
  ts_free(m, (int64_t)sizeof(TsMessage));
}

TS_ELEM_OPS(ts_elem_msg, void, ts_msg_dup, ts_msg_drop);

// A request that outlived the turn it arrived in. Its slices point into the
// loop's read buffer, which the next read overwrites, so keeping one means
// copying it. This is the only allocation a handler can cause by accident, and
// it happens exactly where the program asked for it.
void tsi_msg_detach(TsMessage *m) {
  if (!m->owned) {
    m->method = line_dup(m->method, (size_t)m->method_len);
    m->url = line_dup(m->url, (size_t)m->url_len);
    m->owned = 1;
    if (m->headers) headers_detach(m->headers);
  }
  // The body is borrowed from the read buffer when it arrived whole and from
  // the connection's own when it did not, and both are about to be used for
  // something else.
  if (m->raw && !m->raw_owned) {
    char *b = dup_slice(m->raw, (size_t)m->raw_len);
    if (!b) {
      m->raw = NULL;
      m->raw_len = 0;
      return;
    }
    m->raw = b;
    m->raw_owned = 1;
  }
}

// A word as a string nothing owns, whose hash is filled the first time a
// table asks, as a literal's is.
#define LASTING_WORD(w) {.rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = sizeof w - 1, .data = w, .u16len = sizeof w - 1}

// The methods a request names almost always, so `request.method` is one of
// these rather than one built per request.
static TsString known_methods[] = {
    LASTING_WORD("GET"), LASTING_WORD("POST"), LASTING_WORD("PUT"), LASTING_WORD("DELETE"),
    LASTING_WORD("HEAD"), LASTING_WORD("OPTIONS"), LASTING_WORD("PATCH"),
};

static TsString *known_method(const char *p, int32_t n) {
  for (size_t i = 0; i < sizeof known_methods / sizeof known_methods[0]; i++) {
    if (known_methods[i].len == n && memcmp(known_methods[i].data, p, (size_t)n) == 0) return &known_methods[i];
  }
  return NULL;
}

TsString *ts_msg_method(TsMessage *m) {
  if (!m->method_str && m->method) m->method_str = known_method(m->method, m->method_len);
  if (!m->method_str) m->method_str = tsi_msg_str_of(m->method ? m->method : "", (size_t)m->method_len);
  ts_str_dup(m->method_str);
  return m->method_str;
}

TsString *ts_msg_url(TsMessage *m) {
  if (!m->url_str) m->url_str = tsi_msg_str_of(m->url ? m->url : "", (size_t)m->url_len);
  ts_str_dup(m->url_str);
  return m->url_str;
}

// `Request.url`, which the standard makes absolute. A server reads the target
// off the request line, which for every request but a proxy's is the path, so
// the scheme comes from the connection and the authority from `Host`, as Bun
// and Deno write it; node's `IncomingMessage.url` is the target as read.
TsString *ts_request_url(TsMessage *m) {
  if (!m->conn || !m->url || m->url_len == 0 || m->url[0] != '/') return ts_msg_url(m);
  if (!m->abs_url) {
    const char *host = "localhost";
    size_t host_len = 9;
    int32_t at = m->headers ? tsi_headers_find(m->headers, "host", 4) : -1;
    if (at >= 0) {
      host = m->headers->rows[at].value;
      host_len = (size_t)m->headers->rows[at].value_len;
    }
    int secure = m->conn_ops && m->conn_ops->secure && m->conn_ops->secure(m->conn);
    const char *scheme = secure ? "https://" : "http://";
    size_t scheme_len = strlen(scheme);
    size_t n = scheme_len + host_len + (size_t)m->url_len;
    char *buf = malloc(n + 1);
    if (!buf) return ts_msg_url(m);
    memcpy(buf, scheme, scheme_len);
    memcpy(buf + scheme_len, host, host_len);
    memcpy(buf + scheme_len + host_len, m->url, (size_t)m->url_len);
    buf[n] = '\0';
    m->abs_url = tsi_str_own(buf, (int64_t)n, (int64_t)n);
  }
  ts_str_dup(m->abs_url);
  return m->abs_url;
}

// What the line was read as last, let go of where the line changes.
void tsi_msg_forget_line(TsMessage *m) {
  if (m->method_str) ts_str_drop(m->method_str);
  if (m->url_str) ts_str_drop(m->url_str);
  if (m->abs_url) ts_str_drop(m->abs_url);
  m->method_str = NULL;
  m->url_str = NULL;
  m->abs_url = NULL;
}

double ts_msg_status(TsMessage *m) { return (double)m->status; }

// `text()` and `bytes()`, which answer promises because that is what the
// specification says they answer. Both are settled before they are handed
// over: a body is buffered by the time a handler runs, so the promise is the
// shape rather than something left to wait for.
//
// Which of the two forms the body is in decides which way it converts. A
// response built from a string is UTF-8 already, so `bytes()` is the copy and
// nothing else; a request's body came off the wire, so `text()` is a decode
// and produces the U+FFFD node produces.
// What the standard calls a disturbed body, and the message both engines
// reject with. Their words differ, so what a program can tell is that it was
// rejected and what `bodyUsed` says, which is what the conformance example
// prints.
// Whether the body has been read, which is this flag plus what the stream
// says: holding a stream is not reading one, so taking `body` disturbs nothing
// and both engines agree that `bodyUsed` stays false until something has been
// taken out of it.
static int body_disturbed(TsMessage *m) {
  return m->body_used || (m->stream && tsi_stream_disturbed(m->stream));
}

// A body that has already arrived, as bytes.
//
// The two ways one is held are the two ways it can arrive: `raw` where it came
// in with its headers and is borrowed where it lies, and `body` where it was
// built from a string. Both `bytes()` on the Web `Request` and `data` on
// node's `IncomingMessage` want the same answer, and this is the one place
// that knows how to give it: the two surfaces are two types over one message,
// and a second copy of this is how they would start to disagree about what a
// body is.
static TsArray *tsi_msg_buffered_bytes(TsMessage *m) {
  if (m->body) return ts_encode_utf8(m->body);
  int64_t n = m->raw ? m->raw_len : 0;
  TsArray *a = ts_array_new(1, n, NULL);
  if (n) memcpy(a->data, m->raw, (size_t)n);
  return a;
}

static int body_taken(TsMessage *m) {
  if (!m->body && !m->raw && !m->stream) return 0;
  if (body_disturbed(m)) return 1;
  m->body_used = 1;
  return 0;
}

int32_t ts_msg_body_used(TsMessage *m) { return body_disturbed(m); }

// A body read out of a stream reads it through a reader of its own, which
// the standard never gives back: the stream is locked from the read on,
// whether the bytes were all there or had to be waited for.
static void body_stream_read(TsMessage *m) {
  if (!ts_stream_locked(m->stream)) ts_stream_lock(m->stream);
}

// The body as it stands, for a message whose bytes are all here.
//
// NULL where a stream held them and has already been drained, which is the one
// case the four readers report rather than answer. They were four copies of
// this walk before `json()` and `arrayBuffer()` joined `text()` and `bytes()`,
// and a fifth is how they would start to disagree about what a body is.
static TsString *msg_whole_text(TsMessage *m) {
  if (!m->body && !m->raw && m->stream) {
    int64_t n = 0;
    char *all = tsi_stream_take_all(m->stream, &n);
    if (!all) return NULL;
    body_stream_read(m);
    TsString *got = str_utf8(all, (size_t)n);
    free(all);
    return got;
  }
  if (m->body) {
    ts_str_dup(m->body);
    return m->body;
  }
  if (m->raw) return str_utf8(m->raw, (size_t)m->raw_len);
  return ts_str_new_lit("");
}

static TsArray *msg_whole_bytes(TsMessage *m) {
  if (!m->body && !m->raw && m->stream) {
    int64_t n = 0;
    char *all = tsi_stream_take_all(m->stream, &n);
    if (!all) return NULL;
    body_stream_read(m);
    TsArray *a = ts_array_new(1, n, NULL);
    if (n) memcpy(a->data, all, (size_t)n);
    free(all);
    return a;
  }
  return tsi_msg_buffered_bytes(m);
}

// Whether a body may be read at all, and the message when it may not. The
// three tests are the standard's in the order it puts them, and every reader
// asks the same three.
// A body that cannot be read is a `TypeError` wherever it is asked, which is
// the brand node gives and the one a program tests for. The message is the
// standard's own wording either way.
static void reject_unreadable(TsPromise *p, const char *why) {
  void *e = tsi_error_named("TypeError", why);
  if (e) {
    tsi_promise_reject_owned(p, e);
  } else {
    tsi_promise_settle_error(p, why);
  }
}

static const char *msg_unreadable(TsMessage *m) {
  // A stream somebody holds the lock of is theirs to read, which the standard
  // files under the same sentence. Asked first, because being refused for it
  // has read nothing and `bodyUsed` has to go on saying so.
  if (m->stream && ts_stream_locked(m->stream)) {
    return "Body is unusable: Body has already been read";
  }
  if (body_taken(m)) return "Body is unusable: Body has already been read";
  // The bytes are going to a stream somebody else is holding, so there is
  // nothing left here to answer with. The standard would drain that stream
  // instead; refusing is the honest half of that until something does.
  if (m->stream && m->filler) return "Body is unusable: Body has already been read";
  return NULL;
}

static void body_drain(TsMessage *m, TsPromise *p, int32_t as);

// A body that is not all here yet, parked for whoever is bringing it: the
// connection still filling it, or a stream the message was built over that
// has more to say or a failure to hand over. Answers whether it was.
static int body_parked(TsMessage *m, TsPromise *p, int32_t as) {
  if (m->filler) {
    m->fill_ops->await_body(m->filler, m, p, as);
    return 1;
  }
  if (!m->body && !m->raw && m->stream && !tsi_stream_whole(m->stream)) {
    body_drain(m, p, as);
    return 1;
  }
  return 0;
}

TsPromise *ts_msg_text(TsMessage *m) {
  TsPromise *p = tsi_promise_for_str();
  const char *no = msg_unreadable(m);
  if (no) {
    reject_unreadable(p, no);
    return p;
  }
  // Still arriving, so this settles when it has. That is what a promise is for
  // and it is why the handler was allowed to run before the body was here.
  if (body_parked(m, p, TS_BODY_AS_TEXT)) return p;
  TsString *s = msg_whole_text(m);
  if (!s) {
    reject_unreadable(p, "Body is unusable: Body has already been read");
    return p;
  }
  tsi_promise_settle_str(p, s);
  return p;
}

// The document, parsed, or the rejection node's `SyntaxError` would have been.
//
// `tsi_json_try` rather than `ts_json_parse` because this answers rather than
// raises: a `json()` whose body is not a document is a rejected promise under
// every engine, and a throw here would leave the loop rather than the caller.
// The reference to `text` is this function's and goes either way.
static void msg_settle_json(TsPromise *p, TsString *text) {
  char err[224];
  void *v = tsi_json_try(text, err, sizeof err);
  ts_str_drop(text);
  if (!v) {
    void *e = tsi_error_named("SyntaxError", err);
    if (e) {
      tsi_promise_reject_owned(p, e);
    } else {
      tsi_promise_settle_error(p, err);
    }
    return;
  }
  tsi_promise_settle_ptr(p, v);
}

// `res.json()`, which is `text()` and then the parse. It is one member rather
// than something a program writes out because the standard says the decode is
// always UTF-8 and always the whole body, whatever the `content-type` said.
TsPromise *ts_msg_json(TsMessage *m) {
  TsPromise *p = tsi_promise_for(tsi_unknown_ops);
  const char *no = msg_unreadable(m);
  if (no) {
    reject_unreadable(p, no);
    return p;
  }
  if (body_parked(m, p, TS_BODY_AS_JSON)) return p;
  TsString *text = msg_whole_text(m);
  if (!text) {
    reject_unreadable(p, "Body is unusable: Body has already been read");
    return p;
  }
  msg_settle_json(p, text);
  return p;
}

// `res.arrayBuffer()`, which is the same bytes under the object that owns them
// rather than under a view of them.
TsPromise *ts_msg_array_buffer(TsMessage *m) {
  TsPromise *p = tsi_promise_for(&ts_elem_buffer);
  const char *no = msg_unreadable(m);
  if (no) {
    reject_unreadable(p, no);
    return p;
  }
  if (body_parked(m, p, TS_BODY_AS_BUFFER)) return p;
  TsArray *a = msg_whole_bytes(m);
  if (!a) {
    reject_unreadable(p, "Body is unusable: Body has already been read");
    return p;
  }
  void *b = tsi_buffer_of(a->data, a->len);
  ts_array_drop(a);
  tsi_promise_settle_ptr(p, b);
  return p;
}

// `res.clone()`, which is two responses over one body so that both may be
// read. The standard tees the stream; here the bytes are already whole by the
// time anything can ask, so the copy is the honest form of the same thing.
//
// A body that has been read cannot be cloned, which is what the standard says
// and what stops a program cloning its way around `bodyUsed`.
TsMessage *ts_msg_clone(TsMessage *m) {
  if (body_disturbed(m)) {
    tsi_throw_named("TypeError",
                    "Response.clone: Body has already been consumed");
  }
  if (m->filler || m->stream) {
    tsi_throw_named("TypeError",
                    "Response.clone: a body that is still arriving cannot be "
                    "cloned; read it first");
  }
  TsMessage *c = tsi_msg_new();
  c->status = m->status;
  c->redirected = m->redirected;
  if (m->status_text) c->status_text = dup_slice(m->status_text, strlen(m->status_text));
  if (m->method) {
    c->method = line_dup(m->method, (size_t)m->method_len);
    c->method_len = m->method_len;
  }
  if (m->url) {
    c->url = line_dup(m->url, (size_t)m->url_len);
    c->url_len = m->url_len;
  }
  c->owned = 1;
  if (m->body) {
    ts_str_dup(m->body);
    c->body = m->body;
  } else if (m->raw && m->raw_len > 0) {
    c->raw = dup_slice(m->raw, (size_t)m->raw_len);
    c->raw_len = m->raw_len;
    c->raw_owned = 1;
  }
  if (m->headers) {
    c->headers = tsi_headers_new(1);
    for (int32_t i = 0; i < m->headers->n; i++) headers_push_row(c->headers, m->headers, &m->headers->rows[i]);
  }
  return c;
}

// `Response.redirect(url, status)`, which is a response with a `location` and
// nothing else. The status has to be one of the five the standard names, and
// anything else is a `RangeError` rather than a redirect nobody follows.
TsMessage *ts_response_redirect(TsString *url, double status) {
  int32_t code = (int32_t)status;
  if (code != 301 && code != 302 && code != 303 && code != 307 && code != 308) {
    tsi_throw_named("RangeError", "Failed to execute 'redirect' on 'Response': "
                                  "Invalid status code");
  }
  TsMessage *m = tsi_msg_new();
  m->status = code;
  m->headers = tsi_headers_new(1);
  const char *u = tsi_cstr(url);
  headers_push(m->headers, "location", 8, u, strlen(u));
  return m;
}

// `Response.error()`, which is the network error a program can tell from a
// server's own answer: status zero, and `ok` false because zero is not in the
// range.
TsMessage *ts_response_error(void) {
  TsMessage *m = tsi_msg_new();
  m->status = 0;
  m->msg_type = 2;
  m->headers = tsi_headers_new(1);
  return m;
}

// `new Request(url, init)`, which is the same object a `Response` is under the
// other type: a method, a target, a header set and a body.
//
// The media type a string body carries is set here for the reason
// `ts_response_new` sets one: `req.headers.get("content-type")` can see it, and
// the standard puts extracting the body before anything reads the headers.
//
// The six methods the standard normalises are upper-cased whatever case they
// were written in, and any other is kept as it was: `post` is `POST` and
// `patch` stays `patch`, which is node's.
static const char *const normalised_methods[] = {"DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"};

static const char *request_method(const char *m) {
  size_t n = strlen(m);
  for (size_t i = 0; i < sizeof normalised_methods / sizeof normalised_methods[0]; i++) {
    if (tsi_header_fold_eq(m, (int32_t)n, normalised_methods[i], strlen(normalised_methods[i])))
      return normalised_methods[i];
  }
  return m;
}

// Whether a method is one of the list's own spellings, which last the run.
static int static_method(const char *m) {
  for (size_t i = 0; i < sizeof normalised_methods / sizeof normalised_methods[0]; i++) {
    if (m == normalised_methods[i]) return 1;
  }
  return 0;
}

// node's `TypeError` for a request's URL, which quotes the input whole.
static void *request_url_error(const char *says, TsString *url) {
  TsString *head = ts_str_new_lit(says);
  TsString *message = url ? ts_str_concat(head, url) : head;
  if (url) ts_str_drop(head);
  TsString *name = ts_str_new_lit("TypeError");
  void *e = tsi_error_strings("TypeError", name, message);
  ts_str_drop(name);
  if (!e) tsi_throw_named("TypeError", tsi_cstr(message));
  ts_str_drop(message);
  return e;
}

TsMessage *ts_request_new(TsString *url, TsString *method, TsHeaders *headers,
                          TsString *body_str, TsArray *body_bytes,
                          int32_t form) {
  const char *m = method ? request_method(tsi_cstr(method)) : "GET";
  // The URL is what the parser makes of it, as node's is, and one that will
  // not parse is node's `TypeError` with the parser's own as its cause. The
  // string answered is what `url` reads back, so it is kept rather than
  // copied out of the line again.
  int credentials = 0;
  TsString *href = tsi_url_href_of(url, &credentials);
  if (credentials) {
    ts_str_drop(href);
    ts_throw(request_url_error("Request cannot be constructed from a URL that includes credentials: ", url),
             tsi_error_ops);
  }
  if (!href) {
    void *e = request_url_error("Failed to parse URL from ", url);
    tsi_error_set_cause(e, tsi_coded_error("TypeError", "ERR_INVALID_URL", "Invalid URL"));
    ts_throw(e, tsi_error_ops);
  }
  // Neither half of the line is copied: the method is the list's own
  // spelling or the literal, and the URL is the string `url` answers.
  TsMessage *r = tsi_msg_new();
  const int method_kept = !method || static_method(m);
  r->method = method_kept ? m : line_dup(m, strlen(m));
  r->method_len = (int32_t)strlen(m);
  r->url = tsi_cstr(href);
  r->url_len = (int32_t)href->len;
  r->owned = 1;
  r->line_kept = (method_kept ? LINE_METHOD_KEPT : 0) | LINE_URL_KEPT;
  r->headers = tsi_headers_new(1);
  r->url_str = href;
  r->redirect_mode = 1;
  if (headers) {
    for (int32_t i = 0; i < headers->n; i++) headers_push_row(r->headers, headers, &headers->rows[i]);
  }
  if (body_str) {
    ts_str_dup(body_str);
    r->body = body_str;
    if (tsi_headers_find(r->headers, "content-type", 12) < 0) {
      if (form) {
        headers_push(r->headers, "content-type", 12,
                     "application/x-www-form-urlencoded;charset=UTF-8", 47);
      } else {
        headers_push(r->headers, "content-type", 12,
                     "text/plain;charset=UTF-8", 24);
      }
    }
  } else if (body_bytes && body_bytes->len > 0) {
    char *b = dup_slice(body_bytes->data, (size_t)body_bytes->len);
    if (b) {
      r->raw = b;
      r->raw_len = body_bytes->len;
      r->raw_owned = 1;
    }
  }
  return r;
}

// A `Request`'s other settings, each a word out of the standard's list, kept
// as its index and answered as the word, which the compiler types as the
// standard's set and so counts no reference to. The defaults are what `new
// Request(url)` answers under node.
static TsString request_words[] = {
    // cache
    LASTING_WORD("default"), LASTING_WORD("no-store"), LASTING_WORD("reload"),
    LASTING_WORD("no-cache"), LASTING_WORD("force-cache"), LASTING_WORD("only-if-cached"),
    // credentials
    LASTING_WORD("same-origin"), LASTING_WORD("omit"), LASTING_WORD("include"),
    // mode
    LASTING_WORD("cors"), LASTING_WORD("no-cors"), LASTING_WORD("same-origin"), LASTING_WORD("navigate"),
    // referrerPolicy
    LASTING_WORD(""), LASTING_WORD("no-referrer"), LASTING_WORD("no-referrer-when-downgrade"),
    LASTING_WORD("same-origin"), LASTING_WORD("origin"), LASTING_WORD("strict-origin"),
    LASTING_WORD("origin-when-cross-origin"), LASTING_WORD("strict-origin-when-cross-origin"),
    LASTING_WORD("unsafe-url"),
    // priority
    LASTING_WORD("auto"), LASTING_WORD("high"), LASTING_WORD("low"),
};
enum { RW_CACHE = 0, RW_CREDENTIALS = 6, RW_MODE = 9, RW_REFERRER_POLICY = 13, RW_PRIORITY = 22 };

// `which` is the field and `value` its word, which the compiler checked
// against the list before it got here.
void ts_request_set_word(TsMessage *m, int32_t which, TsString *value) {
  const char *v = tsi_cstr(value);
  int base = which == 0 ? RW_CACHE : which == 1 ? RW_CREDENTIALS : which == 2 ? RW_MODE
           : which == 3 ? RW_REFERRER_POLICY : RW_PRIORITY;
  int end = which == 0 ? RW_CREDENTIALS : which == 1 ? RW_MODE : which == 2 ? RW_REFERRER_POLICY
          : which == 3 ? RW_PRIORITY : (int)(sizeof request_words / sizeof request_words[0]);
  for (int i = base; i < end; i++) {
    if (strcmp(request_words[i].data, v) == 0) {
      int8_t at = (int8_t)(i - base);
      if (which == 0) m->cache = at;
      else if (which == 1) m->credentials = at;
      else if (which == 2) m->mode = at;
      else if (which == 3) m->referrer_policy = at;
      else m->priority = at;
      return;
    }
  }
  tsi_throw_named("TypeError", "the option's value is not one the standard lists");
}

TsString *ts_request_word(TsMessage *m, int32_t which) {
  int base = which == 0 ? RW_CACHE : which == 1 ? RW_CREDENTIALS : which == 2 ? RW_MODE
           : which == 3 ? RW_REFERRER_POLICY : RW_PRIORITY;
  int8_t at = which == 0 ? m->cache : which == 1 ? m->credentials : which == 2 ? m->mode
            : which == 3 ? m->referrer_policy : m->priority;
  return &request_words[base + at];
}

void ts_request_set_redirect(TsMessage *m, int32_t mode) { m->redirect_mode = mode; }
static TsString redirect_words[] = {LASTING_WORD("manual"), LASTING_WORD("follow"), LASTING_WORD("error")};
TsString *ts_request_redirect(TsMessage *m) { return &redirect_words[m->redirect_mode]; }
int32_t tsi_msg_redirect_mode(const TsMessage *m) { return m->redirect_mode; }

void ts_request_set_signal(TsMessage *m, TsSignal *s) {
  if (m->signal) ts_signal_drop(m->signal);
  m->signal = s;
  if (s) ts_signal_dup(s);
}
// A request made with no signal answers one that never fires, as node's does.
TsSignal *ts_request_signal(TsMessage *m) {
  if (!m->signal) m->signal = ts_signal_new();
  ts_signal_dup(m->signal);
  return m->signal;
}
TsSignal *tsi_msg_signal(const TsMessage *m) { return m->signal; }

void ts_request_set_keepalive(TsMessage *m, int32_t on) { m->keepalive = on; }
int32_t ts_request_keepalive(TsMessage *m) { return m->keepalive; }
void ts_request_set_referrer(TsMessage *m, TsString *s) {
  if (m->referrer) ts_str_drop(m->referrer);
  m->referrer = s;
  if (s) ts_str_dup(s);
}
TsString *ts_request_referrer(TsMessage *m) {
  if (!m->referrer) return ts_str_new_lit("about:client");
  ts_str_dup(m->referrer);
  return m->referrer;
}
void ts_request_set_integrity(TsMessage *m, TsString *s) {
  if (m->integrity) ts_str_drop(m->integrity);
  m->integrity = s;
  if (s) ts_str_dup(s);
}
TsString *ts_request_integrity(TsMessage *m) {
  if (!m->integrity) return ts_str_new_lit("");
  ts_str_dup(m->integrity);
  return m->integrity;
}

// ------------------------------------------- a request from an init value
//
// `new Request(input, init)` where the init is a value rather than written
// out at the call: the request is made from the input, each member the init
// has is applied to it, and `ts_request_init_done` makes the checks the
// standard makes once everything is known. A member that is `undefined` is
// a null pointer here and changes nothing.

// `new Request(request)`: the method, the target, the headers and the
// settings of another, with the body left for `ts_request_init_done` to
// move, since an init may bring its own.
TsMessage *ts_request_from(TsMessage *src) {
  TsMessage *r = tsi_msg_new_request(src->method ? src->method : "GET",
                                     src->method ? (size_t)src->method_len : 3,
                                     src->url ? src->url : "", (size_t)src->url_len);
  if (src->headers) {
    for (int32_t i = 0; i < src->headers->n; i++) headers_push_row(r->headers, src->headers, &src->headers->rows[i]);
  }
  r->redirect_mode = src->redirect_mode;
  r->cache = src->cache;
  r->credentials = src->credentials;
  r->mode = src->mode;
  r->referrer_policy = src->referrer_policy;
  r->priority = src->priority;
  r->keepalive = src->keepalive;
  if (src->signal) {
    ts_signal_dup(src->signal);
    r->signal = src->signal;
  }
  if (src->referrer) {
    ts_str_dup(src->referrer);
    r->referrer = src->referrer;
  }
  if (src->integrity) {
    ts_str_dup(src->integrity);
    r->integrity = src->integrity;
  }
  return r;
}

void ts_request_init_method(TsMessage *r, TsString *method) {
  if (!method) return;
  const char *m = tsi_cstr(method);
  char msg[160];
  if (!header_name_ok(m, strlen(m))) {
    snprintf(msg, sizeof msg, "'%.100s' is not a valid HTTP method.", m);
    tsi_throw_named("TypeError", msg);
  }
  static const char *const forbidden[] = {"CONNECT", "TRACE", "TRACK"};
  for (size_t i = 0; i < sizeof forbidden / sizeof forbidden[0]; i++) {
    if (tsi_header_fold_eq(m, (int32_t)strlen(m), forbidden[i], strlen(forbidden[i]))) {
      snprintf(msg, sizeof msg, "'%.100s' HTTP method is unsupported.", m);
      tsi_throw_named("TypeError", msg);
    }
  }
  m = request_method(m);
  size_t kn = strlen(m);
  const int method_kept = static_method(m);
  const char *kept = method_kept ? m : line_dup(m, kn);
  if (r->owned && r->method && !(r->line_kept & LINE_METHOD_KEPT))
    tsi_bump_free((void *)(uintptr_t)r->method, (size_t)r->method_len + 1);
  if (r->method_str) ts_str_drop(r->method_str);
  r->method_str = NULL;
  r->method = kept;
  r->method_len = (int32_t)kn;
  r->line_kept = method_kept ? r->line_kept | LINE_METHOD_KEPT : r->line_kept & ~LINE_METHOD_KEPT;
}

// The init's headers in place of the input's, which is the standard's: an
// init that names any replaces the list rather than adding to it.
void ts_request_init_headers(TsMessage *r, TsHeaders *init) {
  if (!init) return;
  tsi_headers_clear(r->headers);
  ts_headers_fill_from(r->headers, init);
}

static void request_body_type(TsMessage *r, const char *type, size_t n) {
  if (n && tsi_headers_find(r->headers, "content-type", 12) < 0) {
    headers_push(r->headers, "content-type", 12, type, n);
  }
}

static void request_body_clear(TsMessage *r) {
  if (r->body) ts_str_drop(r->body);
  if (r->raw_owned) free((void *)(uintptr_t)r->raw);
  r->body = NULL;
  r->raw = NULL;
  r->raw_len = 0;
  r->raw_owned = 0;
  if (r->stream) {
    ts_stream_drop(r->stream);
    r->stream = NULL;
  }
  r->stream_init = 0;
}

// A body out of the init: a string, with the media type its source gives
// it, or bytes, which carry none. An empty one is still a body.
void ts_request_init_body(TsMessage *r, TsString *text, TsArray *bytes, int32_t form) {
  if (!text && !bytes) return;
  request_body_clear(r);
  if (text) {
    ts_str_dup(text);
    r->body = text;
    const char *type = form ? "application/x-www-form-urlencoded;charset=UTF-8"
                            : "text/plain;charset=UTF-8";
    request_body_type(r, type, strlen(type));
    return;
  }
  r->raw = dup_slice(bytes->data, (size_t)bytes->len);
  r->raw_len = r->raw ? bytes->len : 0;
  r->raw_owned = r->raw != NULL;
}

void ts_request_init_blob(TsMessage *r, TsBlob *blob) {
  if (!blob) return;
  request_body_clear(r);
  int64_t n = tsi_blob_size(blob);
  char *bytes = malloc((size_t)n + 1);
  if (!bytes) return;
  int64_t at = 0;
  for (int64_t i = 0; i < tsi_blob_parts(blob); i++) {
    int64_t plen = 0;
    const char *p = tsi_blob_part(blob, i, &plen);
    memcpy(bytes + at, p, (size_t)plen);
    at += plen;
  }
  bytes[at] = '\0';
  r->raw = bytes;
  r->raw_len = at;
  r->raw_owned = 1;
  TsString *type = tsi_blob_type(blob);
  if (type) request_body_type(r, tsi_bytes(type), (size_t)type->len);
}

// A stream as the body, which the request reads from as any message whose
// body is one does: `text()` drains it and `fetch` sends it as it comes.
void ts_request_init_stream(TsMessage *r, void *stream) {
  if (!stream || stream == tsi_null) return;
  TsStream *s = stream;
  if (ts_stream_locked(s) || tsi_stream_disturbed(s)) {
    tsi_throw_named("TypeError", "Response body object should not be disturbed or locked");
  }
  request_body_clear(r);
  ts_stream_dup(s);
  r->stream = s;
  r->stream_init = 1;
}

// `signal`, where `null` is no signal and `undefined` keeps the input's.
void ts_request_init_signal(TsMessage *r, void *signal) {
  if (!signal) return;
  ts_request_set_signal(r, signal == tsi_null ? NULL : signal);
}

void ts_request_init_redirect(TsMessage *r, TsString *word) {
  if (!word) return;
  const char *w = tsi_cstr(word);
  if (strcmp(w, "follow") == 0) r->redirect_mode = 1;
  else if (strcmp(w, "manual") == 0) r->redirect_mode = 0;
  else if (strcmp(w, "error") == 0) r->redirect_mode = 2;
  else {
    char msg[200];
    snprintf(msg, sizeof msg,
             "Request constructor: %.80s is not an accepted type. Expected one of follow, error, manual.", w);
    tsi_throw_named("TypeError", msg);
  }
}

void ts_request_init_word(TsMessage *r, int32_t which, TsString *word) {
  if (word) ts_request_set_word(r, which, word);
}

// `duplex`, whose one word is `half`: node asks for it beside a body that
// is a stream and refuses any other.
void ts_request_init_duplex(TsMessage *r, TsString *word) {
  if (!word) return;
  if (strcmp(tsi_cstr(word), "half") == 0) {
    r->duplex_half = 1;
    return;
  }
  char msg[200];
  snprintf(msg, sizeof msg,
           "Request constructor: %.80s is not an accepted type. Expected one of half.",
           tsi_cstr(word));
  tsi_throw_named("TypeError", msg);
}

// `duplex` on the value under a view that does not declare it, where only
// whether it is there can be asked.
void ts_request_init_duplex_present(TsMessage *r, int32_t present) {
  if (present) r->duplex_half = 1;
}

// `keepalive`, as whether the init had one and what it said.
void ts_request_init_keepalive(TsMessage *r, int32_t absent, int32_t on) {
  if (!absent) r->keepalive = on;
}

void ts_request_init_referrer(TsMessage *r, TsString *s) {
  if (s) ts_request_set_referrer(r, s);
}

void ts_request_init_integrity(TsMessage *r, TsString *s) {
  if (s) ts_request_set_integrity(r, s);
}

// `dispatcher` is undici's own member of an init, the agent a request goes
// out through. Requests here go out through one client, so one that is set
// stops the program rather than being sent some other way than asked.
void ts_request_init_dispatcher(int32_t absent) {
  if (absent) return;
  tsi_throw_named("TypeError",
                  "fetch: a `dispatcher` is set on this init, and a request here goes out "
                  "through the runtime's own client: a dispatcher of the program's is not built");
}

// The end of `new Request(input, init)`: the input's body moves over where
// the init brought none, which leaves the input used, and a `GET` or a
// `HEAD` that ended up with a body is refused.
void ts_request_init_done(TsMessage *r, TsMessage *src) {
  if (src && !r->body && !r->raw && !r->stream_init && (src->body || src->raw || src->stream || src->filler)) {
    if (body_disturbed(src) || (src->stream && ts_stream_locked(src->stream))) {
      tsi_throw_named("TypeError", "Cannot construct a Request with a Request object that "
                                   "has already been used.");
    }
    if (src->filler || src->stream) {
      tsi_throw_named("TypeError", "a Request whose body is a stream or is still arriving "
                                   "cannot be the input of another yet: read it first");
    }
    if (src->body) {
      ts_str_dup(src->body);
      r->body = src->body;
    } else {
      r->raw = dup_slice(src->raw, (size_t)src->raw_len);
      r->raw_len = r->raw ? src->raw_len : 0;
      r->raw_owned = r->raw != NULL;
    }
    src->body_used = 1;
  }
  if ((r->body || r->raw || r->stream_init) &&
      (tsi_header_fold_eq(r->method, r->method_len, "GET", 3) ||
       tsi_header_fold_eq(r->method, r->method_len, "HEAD", 4))) {
    tsi_throw_named("TypeError", "Request with GET/HEAD method cannot have body.");
  }
  if (r->stream_init && !r->duplex_half) {
    tsi_throw_named("TypeError", "RequestInit: duplex option is required when sending a body.");
  }
}

// The stream a request's body is, handed to the client that sends it, which
// leaves the request used; NULL where its body is not one.
TsStream *tsi_msg_take_stream(TsMessage *m) {
  if (!m->stream || m->filler) return NULL;
  m->body_used = 1;
  ts_stream_dup(m->stream);
  return m->stream;
}

// `req.body`, which is `null` for a message with none and the same stream
// every time for one that has. That is what the specification says and it is
// the difference a program can act on: `bodyUsed` is false either way.
//
// Making one marks the body used, because from that moment `text()` cannot
// answer: the bytes belong to whoever is reading the stream.
void *ts_msg_body_stream(TsMessage *m) {
  // Still arriving, which is the case the stream is for. The source is the
  // connection, so from here the consumer's appetite is what decides whether
  // it reads: `body_want` is the whole of the backpressure and `http_arm` is
  // where it lands.
  if (m->filler) {
    TsStream *live = m->fill_ops->body_stream(m->filler, m);
    ts_stream_dup(live);
    return live;
  }
  // A response built from a stream holds that stream and nothing else, so it
  // is the answer rather than the cache of one.
  if (m->stream) {
    ts_stream_dup(m->stream);
    return m->stream;
  }
  if (!m->body && !m->raw) return tsi_null;
  if (!m->stream) {
    m->stream = tsi_stream_new(NULL, NULL, 1);
    if (m->raw && m->raw_len > 0) {
      tsi_stream_push(m->stream, m->raw, m->raw_len);
    } else if (m->body && m->body->len > 0) {
      tsi_stream_push(m->stream, ts_str_flatten(m->body), m->body->len);
    }
    tsi_stream_close(m->stream);
  }
  ts_stream_dup(m->stream);
  return m->stream;
}

// `Response.ok`, which is the status alone and is a member rather than
// something a program writes out because the range is the standard's.
int32_t ts_msg_ok(TsMessage *m) {
  return m->status >= 200 && m->status <= 299;
}

int32_t ts_msg_redirected(TsMessage *m) { return m->redirected; }

// `req.httpVersion`, which is what the peer spoke rather than what this
// serves: a client that sent `HTTP/1.0` is `"1.0"` here and node says the same.
TsString *ts_msg_http_version(TsMessage *m) {
  return ts_str_new_lit(m->http_minor == 0 ? "1.0" : "1.1");
}

// `req.complete`, which is whether the whole message has arrived. It is false
// inside a handler and true from the `end` event on, which is node's: the flag
// is set where that event fires.
int32_t ts_msg_complete(TsMessage *m) { return m->complete; }

// `req.rawHeaders`, which is the wire's own: the case it used, the order it
// sent them in, repeats kept apart, and a flat array of name and value rather
// than pairs. `req.headers` is the folded and joined view of the same rows.

TsString *ts_msg_type(TsMessage *m) {
  switch (m->msg_type) {
    case 1: return ts_str_new_lit("basic");
    case 2: return ts_str_new_lit("error");
    default: return ts_str_new_lit("default");
  }
}

void tsi_msg_set_type(TsMessage *m, int32_t which) { m->msg_type = which; }

// What the peer spoke, for a message this file did not parse. A client reads
// it off the status line and the server off the request line, and `httpVersion`
// answers the same field either way.
void tsi_msg_set_version(TsMessage *m, int32_t minor) { m->http_minor = minor; }

// The reason phrase, which is the one the wire carried where there was one and
// the status's own otherwise. Node answers the empty string for a code it has
// no phrase for rather than inventing one, so the table below is the set it
// knows and nothing else.
// The reason phrase, which is the one that arrived and not the one the status
// usually has: `new Response("x").statusText` is the empty string under node,
// and a client's is whatever the wire said. `tsi_status_text` is what a server
// writes on the status line and is a different question.
TsString *ts_msg_status_text(TsMessage *m) {
  return ts_str_new_lit(m->status_text ? m->status_text : "");
}

void tsi_msg_set_status_text(TsMessage *m, const char *text, size_t len) {
  free(m->status_text);
  m->status_text = dup_slice(text, len);
}

void tsi_msg_set_redirected(TsMessage *m) { m->redirected = 1; }

// The `content-type` a body carries, which is what a blob made out of it takes
// as its own type. Null where the message has none, which is what the standard
// says a blob with no type is.
//
// The caller owns what comes back and lets go of it: the blob normalises the
// text into a string of its own rather than keeping this one, so handing it
// over would leak one per read.
static TsString *msg_content_type(TsMessage *m) {
  if (!m->headers) return NULL;
  int32_t i = tsi_headers_find(m->headers, "content-type", 12);
  if (i < 0) return NULL;
  return tsi_msg_str_of(m->headers->rows[i].value, (size_t)m->headers->rows[i].value_len);
}

// `blob()`, which is `bytes()` with the message's own `content-type` on it.
// The standard says exactly that: the blob's type is the body's, lower-cased,
// and empty where there is none.
TsPromise *ts_msg_blob(TsMessage *m) {
  TsPromise *p = tsi_promise_for(&ts_elem_blob);
  const char *no = msg_unreadable(m);
  if (no) {
    reject_unreadable(p, no);
    return p;
  }
  if (body_parked(m, p, TS_BODY_AS_BLOB)) return p;
  TsArray *a = msg_whole_bytes(m);
  if (!a) {
    reject_unreadable(p, "Body is unusable: Body has already been read");
    return p;
  }
  TsString *type = msg_content_type(m);
  TsBlob *b = tsi_blob_of(a->data, a->len, type);
  if (type) ts_str_drop(type);
  ts_array_drop(a);
  tsi_promise_settle_ptr(p, b);
  return p;
}

// `formData()`: the body read back as the entries it was posted as, by its
// media type, multipart or urlencoded, and a rejection carrying node's
// words for a body that is neither.
static void msg_settle_form(TsMessage *m, TsPromise *p, const char *raw, int64_t n) {
  TsString *type = msg_content_type(m);
  const char *why = NULL;
  TsFormData *form = tsi_formdata_parse(raw ? raw : "", (size_t)n,
                                        type ? tsi_bytes(type) : "", type ? (size_t)type->len : 0,
                                        m->form_values, m->form_string_tag, m->form_file_tag, &why);
  if (type) ts_str_drop(type);
  if (!form) {
    void *err = tsi_error_named("TypeError", why);
    if (err) tsi_promise_reject_owned(p, err);
    else tsi_promise_settle_error(p, why);
    return;
  }
  tsi_promise_settle_ptr(p, form);
}

TsPromise *ts_msg_form_data(TsMessage *m, const TsElemOps *values, int32_t string_tag,
                            int32_t file_tag) {
  TsPromise *p = tsi_promise_for(&ts_elem_formdata);
  m->form_values = values;
  m->form_string_tag = string_tag;
  m->form_file_tag = file_tag;
  const char *no = msg_unreadable(m);
  if (no) {
    reject_unreadable(p, no);
    return p;
  }
  if (body_parked(m, p, TS_BODY_AS_FORM)) return p;
  TsArray *a = msg_whole_bytes(m);
  if (!a) {
    reject_unreadable(p, "Body is unusable: Body has already been read");
    return p;
  }
  msg_settle_form(m, p, a->data, a->len);
  ts_array_drop(a);
  return p;
}

TsPromise *ts_msg_bytes(TsMessage *m) {
  TsPromise *p = tsi_promise_for_array();
  const char *no = msg_unreadable(m);
  if (no) {
    reject_unreadable(p, no);
    return p;
  }
  if (body_parked(m, p, TS_BODY_AS_BYTES)) return p;
  TsArray *a = msg_whole_bytes(m);
  if (!a) {
    reject_unreadable(p, "Body is unusable: Body has already been read");
    return p;
  }
  tsi_promise_settle_array(p, a);
  return p;
}

// A message's headers, made on the first read rather than on every request.
TsHeaders *ts_msg_headers(TsMessage *m) {
  if (!m->headers) m->headers = tsi_headers_new(1);
  ts_headers_dup(m->headers);
  return m->headers;
}

// `new Response(body)`. Status 200 and a `content-type` the serialiser
// supplies, which is what the specification says a string body gets.
TsMessage *ts_response_new(TsString *body) {
  TsMessage *m = tsi_msg_new();
  if (body) {
    ts_str_dup(body);
    m->body = body;
    // Extracting a body from a string sets `text/plain;charset=UTF-8`, and it
    // is set here rather than when the response is rendered because
    // `res.headers.get("content-type")` can see it: node answers the type on a
    // `Response` nothing has sent. An init that names its own replaces this,
    // which is the order the standard puts them in too.
    tsi_msg_set_header_kept(m, "content-type", 12, "text/plain;charset=UTF-8", 24,
                            HDR_NAME_KEPT | HDR_VALUE_KEPT);
  }
  return m;
}

// `new Response(bytes)`. The bytes are copied rather than referenced, which is
// what the standard says: extracting a body from a `BufferSource` takes the
// bytes as they are at construction, so an array the program goes on to write
// to does not change what was sent. A byte body carries no media type where a
// string body carries `text/plain;charset=UTF-8`, which is the same rule read
// the other way.
TsMessage *ts_response_new_bytes(TsArray *body) {
  TsMessage *m = tsi_msg_new();
  int64_t n = body ? body->len : 0;
  if (n > 0) {
    char *b = dup_slice(body->data, (size_t)n);
    if (b) {
      m->raw = b;
      m->raw_len = n;
      m->raw_owned = 1;
    }
  }
  return m;
}

// `new Response(stream)`. A stream has no length to declare, so this is the
// one body that goes out chunked, a chunk at a time as the stream produces
// them. That is what makes a large answer not a large allocation: nothing here
// ever holds more of it than one chunk.
// `new Response(blob)`. The bytes are copied, exactly as a `BufferSource`
// body is, and the `content-type` is the blob's own where it has one: the
// standard says a blob body sets the type from the blob and leaves it unset
// where the blob has none.
TsMessage *ts_response_new_blob(TsBlob *body) {
  TsMessage *m = tsi_msg_new();
  if (!body) return m;
  int64_t n = tsi_blob_size(body);
  char *bytes = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  int64_t at = 0;
  for (int64_t i = 0; i < tsi_blob_parts(body); i++) {
    int64_t plen = 0;
    const char *p = tsi_blob_part(body, i, &plen);
    memcpy(bytes + at, p, (size_t)plen);
    at += plen;
  }
  bytes[at] = '\0';
  m->body = tsi_str_known(bytes, at, at);
  TsString *type = tsi_blob_type(body);
  if (type && type->len) {
    tsi_msg_set_header_kept(m, "content-type", 12, tsi_bytes(type), (size_t)type->len, HDR_NAME_KEPT);
  }
  return m;
}

TsMessage *ts_response_new_stream(TsStream *body) {
  TsMessage *m = tsi_msg_new();
  if (body) {
    ts_stream_dup(body);
    m->stream = body;
  }
  return m;
}

// A status as an init gives it: read as WebIDL reads an `unsigned short`,
// truncated and wrapped at 2^16 with NaN and the infinities as zero, so
// `200.7` is 200, and what is out of range is node's `RangeError`.
static int32_t response_status(double status) {
  double whole = isfinite(status) ? fmod(trunc(status), 65536.0) : 0.0;
  if (whole < 0) whole += 65536.0;
  int32_t code = (int32_t)whole;
  if (code < 200 || code > 599) {
    tsi_throw_named("RangeError",
                    "init[\"status\"] must be in the range of 200 to 599, inclusive.");
  }
  return code;
}

// A status that says there is no body, on a response that has one.
static void response_null_body(const TsMessage *m) {
  if (m->status != 204 && m->status != 205 && m->status != 304) return;
  if (!m->body && !m->raw && !m->stream) return;
  char msg[64];
  snprintf(msg, sizeof msg, "Response constructor: Invalid response status code %d", m->status);
  tsi_throw_named("TypeError", msg);
}

// The status a `Response` init asked for. A separate call rather than an
// argument to each of the three constructors, so a response built without an
// init costs nothing it did not ask for, which is what the plaintext benchmark
// measures.
void ts_msg_set_status(TsMessage *m, double status) {
  if (!m) return;
  m->status = response_status(status);
  response_null_body(m);
}

// The status a message read off a wire carries, which is the peer's and is
// not held to what a constructor's init may say.
void tsi_msg_set_wire_status(TsMessage *m, int32_t code) {
  if (code < 200 || code > 599) {
    tsi_throw_message("a Response status has to be between 200 and 599");
  }
  m->status = code;
}

// `statusText`, which WebIDL reads as a `ByteString` and the standard then
// holds to the reason phrase's grammar: a tab, a space, the visible ASCII
// and the bytes above it.
void ts_msg_set_status_text(TsMessage *m, TsString *text) {
  if (!text) return;
  const unsigned char *p = (const unsigned char *)tsi_bytes(text);
  size_t n = (size_t)text->len;
  int grammar = 1;
  int64_t unit = 0;
  for (size_t i = 0; i < n;) {
    uint32_t c = p[i];
    size_t more = c < 0x80 ? 0 : c < 0xE0 ? 1 : c < 0xF0 ? 2 : 3;
    if (more) c &= 0x3Fu >> more;
    for (size_t k = 1; k <= more && i + k < n; k++) c = (c << 6) | (p[i + k] & 0x3Fu);
    if (c > 255) {
      char msg[160];
      snprintf(msg, sizeof msg,
               "Cannot convert argument to a ByteString because the character at index "
               "%lld has a value of %u which is greater than 255.",
               (long long)unit, c > 0xFFFF ? 0xD800 + ((c - 0x10000) >> 10) : c);
      tsi_throw_named("TypeError", msg);
    }
    if (c != '\t' && (c < 0x20 || c == 0x7F)) grammar = 0;
    i += more + 1;
    unit++;
  }
  if (!grammar) tsi_throw_named("TypeError", "Invalid statusText");
  tsi_msg_set_status_text(m, (const char *)p, n);
}

// A `Response` init that is a value, read in the standard's order: the
// status and the reason phrase, then the headers, then whether a status
// that has no body was given one.
void ts_response_init(TsMessage *m, double status, TsString *status_text) {
  uint64_t bits;
  memcpy(&bits, &status, sizeof bits);
  int32_t code = bits == TS_OPT_NUM_UNDEF ? m->status : response_status(status);
  ts_msg_set_status_text(m, status_text);
  m->status = code;
}

// The init's headers over the one a body brought: a `content-type` the init
// names replaces the body's, which the standard reaches by filling first and
// adding the body's only where none was given. So the body's comes after the
// init's rows, which is the order the list is printed in.
void ts_response_init_headers(TsMessage *m, TsHeaders *init) {
  if (!init) return;
  if (!m->headers) m->headers = tsi_headers_new(1);
  if (tsi_headers_find(init, "content-type", 12) >= 0) {
    headers_remove(m->headers, "content-type", 12);
  }
  if (m->headers->n == 0) {
    ts_headers_fill_from(m->headers, init);
    return;
  }
  TsHeaders *body = m->headers;
  m->headers = tsi_headers_new(1);
  ts_headers_fill_from(m->headers, init);
  ts_headers_fill_from(m->headers, body);
  ts_headers_drop(body);
}

void ts_response_init_done(TsMessage *m) { response_null_body(m); }

// The body's `content-type`, moved behind the rows an init written out at the
// call set one at a time, where the init named no type of its own.
void ts_response_type_last(TsMessage *m) {
  TsHeaders *h = m->headers;
  if (!h) return;
  int32_t at = tsi_headers_find(h, "content-type", 12);
  if (at < 0 || at == h->n - 1) return;
  HeaderRow row = h->rows[at];
  memmove(&h->rows[at], &h->rows[at + 1], sizeof(HeaderRow) * (size_t)(h->n - 1 - at));
  h->rows[h->n - 1] = row;
}

TsHeaders *ts_headers_new(void) { return tsi_headers_new(1); }

void tsi_msg_park_body(TsMessage *m, TsPromise *p, int32_t as) {
  // The read has happened whether or not the bytes have: `bodyUsed` is true
  // from the call and the second read is refused, which is what a body being
  // a stream means. `body_taken` cannot see that, a message still filling
  // having nothing in it yet; a body that arrived whole is marked there.
  m->body_used = 1;
  m->body_promise = p;
  m->body_promise_as = as;
  ts_promise_dup(p);
}

// The body is whole: whatever was parked settles as the reader that parked it
// asked for. The filler calls this, whichever filler it is.
void tsi_msg_body_settled(TsMessage *m) {
  if (!m->body_promise) return;
  TsPromise *p = m->body_promise;
  m->body_promise = NULL;
  const char *raw = m->raw;
  int64_t n = raw ? m->raw_len : 0;
  switch (m->body_promise_as) {
    case TS_BODY_AS_BYTES: {
      TsArray *a = ts_array_new(1, n, NULL);
      if (n) memcpy(a->data, raw, (size_t)n);
      tsi_promise_settle_array(p, a);
      break;
    }
    case TS_BODY_AS_BUFFER:
      tsi_promise_settle_ptr(p, tsi_buffer_of(raw, n));
      break;
    case TS_BODY_AS_BLOB: {
      TsString *type = msg_content_type(m);
      tsi_promise_settle_ptr(p, tsi_blob_of(raw, n, type));
      if (type) ts_str_drop(type);
      break;
    }
    case TS_BODY_AS_JSON:
      msg_settle_json(p, raw ? str_utf8(raw, (size_t)n) : ts_str_new_lit(""));
      break;
    case TS_BODY_AS_FORM:
      msg_settle_form(m, p, raw, n);
      break;
    default:
      tsi_promise_settle_str(p, raw ? str_utf8(raw, (size_t)n)
                                    : ts_str_new_lit(""));
      break;
  }
  ts_promise_drop(p);
}

// The body will not arrive. Whatever was parked rejects rather than waiting
// for the life of the process.
void tsi_msg_body_failed(TsMessage *m, const char *why) {
  if (!m->body_promise) return;
  TsPromise *p = m->body_promise;
  m->body_promise = NULL;
  tsi_promise_settle_error(p, why);
  ts_promise_drop(p);
}

// The same, with an error the caller already holds: a body cancelled by an
// `AbortSignal` rejects with the reason the program gave `abort`, and building
// a second `Error` from its message would lose the class it was.
void tsi_msg_body_rejected(TsMessage *m, void *err) {
  if (!m->body_promise) {
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
    return;
  }
  TsPromise *p = m->body_promise;
  m->body_promise = NULL;
  tsi_promise_reject_owned(p, err);
  ts_promise_drop(p);
}

static void body_gather(TsMessage *m, const char *p, int64_t n) {
  if (m->raw_len + n > m->raw_cap) {
    int64_t want = m->raw_cap ? m->raw_cap : 4096;
    while (want < m->raw_len + n) want *= 2;
    char *grown = realloc((void *)(uintptr_t)m->raw, (size_t)want);
    if (!grown) trap("out of memory reading a body");
    m->raw = grown;
    m->raw_cap = want;
    m->raw_owned = 1;
  }
  memcpy((char *)(uintptr_t)m->raw + m->raw_len, p, (size_t)n);
  m->raw_len += n;
}

// Bytes of a body that is still arriving, from a filler with no buffer of its
// own.
//
// They go to the stream where the program took one and into the message
// otherwise, which is the same two places the server's accumulation ends up.
// Answers whether the consumer wants more, so a filler that can stop reading
// knows when to: a stream that has filled its queue says no, and that is the
// whole of the backpressure from this side.
int32_t tsi_msg_body_push(TsMessage *m, const char *p, int64_t n) {
  if (n <= 0) return 1;
  if (m->stream) return tsi_stream_push(m->stream, p, n);
  body_gather(m, p, n);
  return 1;
}

// ------------------------------------------------ a body read off a stream
//
// `new Response(stream).text()` over a stream that is not finished: one whose
// source is still producing, which is every stream with a `pull`, and one that
// failed. The standard reads it to the end through a reader of its own, so
// the stream is locked from the call, the chunks are gathered where a body
// still arriving off a connection gathers them, and what was parked settles
// the way it does there. A stream that fails rejects the read with what it
// failed with, the value itself and not a sentence about it.

typedef struct {
  TsMessage *m;
  TsPromise *read;
} BodyDrain;

static void body_drain_step(void *ctx);

static void body_drain_drop(void *ctx) {
  BodyDrain *d = ctx;
  ts_promise_drop(d->read);
  ts_msg_drop(d->m);
  free(d);
}

static void body_drain_next(TsMessage *m) {
  BodyDrain *d = calloc(1, sizeof *d);
  if (!d) trap("out of memory reading a body");
  d->m = m;
  ts_msg_dup(m);
  d->read = ts_stream_read(m->stream);
  tsi_promise_continue(d->read, body_drain_step, d, body_drain_drop);
}

static void body_drain_step(void *ctx) {
  BodyDrain *d = ctx;
  TsMessage *m = d->m;
  if (!m->body_promise) return;
  if (tsi_promise_state(d->read) == 2) {
    const TsElemOps *ops = NULL;
    void *why = tsi_promise_take_rejection(d->read, &ops);
    TsPromise *p = m->body_promise;
    m->body_promise = NULL;
    tsi_promise_reject_with(p, why, ops);
    ts_promise_drop(p);
    return;
  }
  if (ts_stream_read_done(d->read)) {
    tsi_msg_body_settled(m);
    return;
  }
  // A body is bytes, and a stream of anything else is refused at the chunk
  // that shows it, in node's words: one that ends without a chunk is an empty
  // body whatever it would have carried.
  TsArray *a = NULL;
  if (!tsi_stream_of_strings(m->stream)) {
    uint64_t bits = ts_promise_take_value(d->read);
    memcpy(&a, &bits, sizeof a);
  }
  if (!a || a->elem_size != 1) {
    if (a) ts_array_drop(a);
    TsPromise *p = m->body_promise;
    m->body_promise = NULL;
    reject_unreadable(p, "Received non-Uint8Array chunk");
    ts_promise_drop(p);
    return;
  }
  if (a->len > 0) body_gather(m, a->data, a->len);
  ts_array_drop(a);
  body_drain_next(m);
}

static void body_drain(TsMessage *m, TsPromise *p, int32_t as) {
  tsi_msg_park_body(m, p, as);
  body_stream_read(m);
  body_drain_next(m);
}

// No more of it. A stream closes and a parked reader settles, which is the
// same pair the server's `body_finished` does.
// A body longer than its `content-length` said, cut to what was declared.
// Only a client reaches this: a server frames what it reads.
void tsi_msg_trim_body(TsMessage *m, int64_t len) {
  if (m->raw && m->raw_len > len) m->raw_len = len;
}

// The bytes a message had accumulated, given up because they have gone
// somewhere else: a filler that hands them to a stream owns them from there.
// `take_body(m, NULL, 0)` would leave them with nobody to free them.
void tsi_msg_drop_body(TsMessage *m) {
  if (m->raw_owned) free((void *)(uintptr_t)m->raw);
  m->raw = NULL;
  m->raw_len = 0;
  m->raw_cap = 0;
  m->raw_owned = 0;
}

void tsi_msg_body_done(TsMessage *m) {
  if (m->stream) {
    TsStream *st = m->stream;
    // The message keeps its reference; closing is what tells the consumer.
    tsi_stream_close(st);
  }
  tsi_msg_body_settled(m);
}

void tsi_msg_set_filler(TsMessage *m, void *owner, const TsBodyOps *ops) {
  m->filler = owner;
  m->fill_ops = ops;
}

TsStream *tsi_msg_stream(const TsMessage *m) { return m->stream; }

void tsi_msg_set_stream(TsMessage *m, TsStream *s) { m->stream = s; }

// The server's half of the body table. The promise is parked on the message
// rather than on the connection because it is the message's body it is waiting
// for, and a client parks its own the same way.
// The reason phrase for a status, which is node's own `http.STATUS_CODES`.
//
// Written out rather than guessed at: a server sends this on the status line
// and a client reads it back as `Response.statusText`, so a phrase that is not
// node's is observable from either end. `""` for a code node has no phrase
// for, which is what node answers rather than inventing one.
//
// One table for both directions. There were two for a commit and they already
// disagreed about 418.
const char *tsi_status_text(int32_t code) {
  switch (code) {
    case 100: return "Continue";
    case 101: return "Switching Protocols";
    case 102: return "Processing";
    case 103: return "Early Hints";
    case 200: return "OK";
    case 201: return "Created";
    case 202: return "Accepted";
    case 203: return "Non-Authoritative Information";
    case 204: return "No Content";
    case 205: return "Reset Content";
    case 206: return "Partial Content";
    case 207: return "Multi-Status";
    case 208: return "Already Reported";
    case 226: return "IM Used";
    case 300: return "Multiple Choices";
    case 301: return "Moved Permanently";
    case 302: return "Found";
    case 303: return "See Other";
    case 304: return "Not Modified";
    case 305: return "Use Proxy";
    case 307: return "Temporary Redirect";
    case 308: return "Permanent Redirect";
    case 400: return "Bad Request";
    case 401: return "Unauthorized";
    case 402: return "Payment Required";
    case 403: return "Forbidden";
    case 404: return "Not Found";
    case 405: return "Method Not Allowed";
    case 406: return "Not Acceptable";
    case 407: return "Proxy Authentication Required";
    case 408: return "Request Timeout";
    case 409: return "Conflict";
    case 410: return "Gone";
    case 411: return "Length Required";
    case 412: return "Precondition Failed";
    case 413: return "Payload Too Large";
    case 414: return "URI Too Long";
    case 415: return "Unsupported Media Type";
    case 416: return "Range Not Satisfiable";
    case 417: return "Expectation Failed";
    case 418: return "I'm a Teapot";
    case 421: return "Misdirected Request";
    case 422: return "Unprocessable Entity";
    case 423: return "Locked";
    case 424: return "Failed Dependency";
    case 425: return "Too Early";
    case 426: return "Upgrade Required";
    case 428: return "Precondition Required";
    case 429: return "Too Many Requests";
    case 431: return "Request Header Fields Too Large";
    case 451: return "Unavailable For Legal Reasons";
    case 500: return "Internal Server Error";
    case 501: return "Not Implemented";
    case 502: return "Bad Gateway";
    case 503: return "Service Unavailable";
    case 504: return "Gateway Timeout";
    case 505: return "HTTP Version Not Supported";
    case 506: return "Variant Also Negotiates";
    case 507: return "Insufficient Storage";
    case 508: return "Loop Detected";
    case 509: return "Bandwidth Limit Exceeded";
    case 510: return "Not Extended";
    case 511: return "Network Authentication Required";
    default: return "";
  }
}

TsMessage *tsi_msg_new_response(int32_t status) {
  TsMessage *m = tsi_msg_new();
  m->status = status;
  m->headers = tsi_headers_new(1);
  return m;
}

void tsi_msg_set_header_kept(TsMessage *m, const char *name, size_t nlen,
                             const char *value, size_t vlen, uint8_t kept) {
  if (!m->headers) m->headers = tsi_headers_new(1);
  headers_push_kept(m->headers, name, nlen, value, vlen, kept);
}

void tsi_msg_set_header(TsMessage *m, const char *name, size_t nlen,
                        const char *value, size_t vlen) {
  tsi_msg_set_header_kept(m, name, nlen, value, vlen, 0);
}

int32_t tsi_headers_count(const TsHeaders *h) { return h ? h->n : 0; }

void tsi_headers_at(const TsHeaders *h, int32_t i, const char **name,
                    size_t *nlen, const char **value, size_t *vlen) {
  *name = h->rows[i].name;
  *nlen = (size_t)h->rows[i].name_len;
  *value = h->rows[i].value;
  *vlen = (size_t)h->rows[i].value_len;
}

// The same for a name and a value that arrived as bytes rather than as
// strings, which is every header an HTTP client reads off a wire. Appending
// rather than pushing is what makes a repeated field one row joined by a
// comma, which is the difference `Headers.get` can see.
void tsi_msg_append_header(TsMessage *m, const char *name, size_t nlen,
                           const char *value, size_t vlen) {
  if (!m->headers) m->headers = tsi_headers_new(1);
  headers_append_slice(m->headers, name, nlen, value, vlen);
}

void tsi_msg_take_body(TsMessage *m, char *bytes, int64_t len) {
  m->raw = bytes;
  m->raw_len = len;
  m->raw_owned = bytes != NULL;
}

TsMessage *tsi_msg_new_request(const char *method, size_t mlen, const char *url,
                               size_t ulen) {
  TsMessage *m = tsi_msg_new();
  m->method = line_dup(method, mlen);
  m->method_len = (int32_t)mlen;
  m->url = line_dup(url, ulen);
  m->url_len = (int32_t)ulen;
  m->owned = 1;
  m->headers = tsi_headers_new(1);
  return m;
}

void tsi_msg_set_line(TsMessage *m, const char *method, const char *url) {
  tsi_msg_forget_line(m);
  tsi_msg_line_free(m);
  size_t ml = strlen(method), ul = strlen(url);
  m->method = line_dup(method, ml);
  m->method_len = (int32_t)ml;
  m->url = line_dup(url, ul);
  m->url_len = (int32_t)ul;
  m->owned = 1;
}

int32_t tsi_msg_status(const TsMessage *m) { return m->status; }

int32_t tsi_msg_header_count(const TsMessage *m) {
  return m->headers ? m->headers->n : 0;
}

void tsi_msg_header_at(const TsMessage *m, int32_t i, const char **name,
                       size_t *nlen, const char **value, size_t *vlen) {
  const HeaderRow *r = &m->headers->rows[i];
  *name = r->name;
  *nlen = (size_t)r->name_len;
  *value = r->value;
  *vlen = (size_t)r->value_len;
}

const char *tsi_msg_body(const TsMessage *m, size_t *len) {
  if (m->body) {
    *len = (size_t)m->body->len;
    return ts_str_flatten(m->body);
  }
  if (m->raw) {
    *len = (size_t)m->raw_len;
    return m->raw;
  }
  *len = 0;
  return NULL;
}

int32_t tsi_msg_streamed(const TsMessage *m) {
  return !m->body && !m->raw && m->stream ? 1 : 0;
}


// `req.on("data")` and `req.on("end")`, which is how node's own surface reads
// a body.
//
// The bytes are already here: `serve` buffers a request before it calls
// anything, so there is nothing left to wait for and what these are for is the
// shape rather than the plumbing. The whole body goes over as one chunk, which
// is a chunking node's own is not required to match: node's depends on how the
// bytes arrived off the wire, and a program that only works for one split is
// already broken there.
//
// The listeners are released the moment the body is over. A listener that
// captured the message it is on is a cycle, and this is the terminal state
// that breaks it, exactly as a socket's is `end`.
// The same, for a filler outside this file. A client's `response` listener
// registers for the body and returns exactly as a server's `request` listener
// does, so the body is handed over after that and through the same path.
void tsi_msg_deliver_body(TsMessage *m, int close_after) {
  if (tsi_listening(m->on_data)) {
    // The same bytes `request.bytes()` answers, through the same helper: this
    // is node's surface over the message `serve` already built and not a
    // second body.
    TsArray *a = tsi_msg_buffered_bytes(m);
    // A body of nothing at all is no `data` event, which is node: a request
    // with no body ends without ever having had one.
    if (a->len > 0) {
      // Reading it here disturbs it exactly as reading it there does, so a
      // message cannot be read once through each surface.
      m->body_used = 1;
      tsi_emit1(&m->on_data, a);
    }
    ts_array_drop(a);
  }
  // Before the `end` listeners run, because node's `complete` is true inside
  // one: the flag and the event are the same moment.
  m->complete = 1;
  tsi_emit0(&m->on_end);
  tsi_listeners_free(&m->on_data);
  tsi_listeners_free(&m->on_end);
  // A client's response that has ended is done with, and `close` is how
  // node says so; a server's request closes after its answer has gone.
  if (close_after) tsi_msg_closed(m);
}

// `close`, once. The terminal state of either message, which is where a
// listener that captured the message it is on is let go of.
void tsi_msg_closed(TsMessage *m) {
  if (m->closed) return;
  m->closed = 1;
  tsi_emit0(&m->on_close);
  tsi_listeners_free(&m->on_data);
  tsi_listeners_free(&m->on_end);
  tsi_listeners_free(&m->on_close);
  tsi_listeners_free(&m->on_finish);
  tsi_listeners_free(&m->on_error);
  tsi_listeners_free(&m->on_aborted);
}

// The connection went before the request's body had all arrived. Node's
// order: `aborted`, then `error` for a listener that asked for one and
// nobody else, then `close`.
void tsi_msg_aborted(TsMessage *m) {
  if (m->closed) return;
  m->complete = 0;
  m->was_aborted = 1;
  tsi_emit0(&m->on_aborted);
  if (tsi_listening(m->on_error)) {
    tsi_emit_error(&m->on_error, tsi_error_new("aborted"));
  }
  tsi_msg_closed(m);
}

#define TS_MSG_ON(fn, slot)                                                 \
  void fn(TsMessage *m, void *cb, double mode, const TsElemOps *ops) {       \
    (void)ops;                                                              \
    tsi_listen(&m->slot, cb, (int32_t)mode);                                \
  }

TS_MSG_ON(ts_msg_on_data, on_data)
TS_MSG_ON(ts_msg_on_end, on_end)
TS_MSG_ON(ts_msg_on_close, on_close)
TS_MSG_ON(ts_msg_on_finish, on_finish)
TS_MSG_ON(ts_msg_on_error, on_error)
TS_MSG_ON(ts_msg_on_aborted, on_aborted)


// `req.headers`, which node answers as a plain object rather than as a
// `Headers`. That is node's own difference between `IncomingMessage` and the
// Web `Request`, and the names are lower-cased there because HTTP's are
// case-insensitive and an object's keys are not.
// What a repeated field name does to `req.headers`, which is three rules and
// not one.
//
// Node keeps the first for a list of names whose second copy is meaningless,
// joins `cookie` with `"; "` because that is the field's own separator, and
// joins everything else with `", "`. Read off node 26 rather than out of its
// documentation, which describes the third and not the other two.
//
// `set-cookie` is node's fourth, an array, and is the one this cannot hold: a
// `Record<Str>` holds strings. It joins like any other repeat here, which
// `ROADMAP.md` names, and it is a response field that a request has no
// business carrying anyway.
static const char *header_join(const char *name, size_t n) {
  static const char *const first_wins[] = {
      "age", "authorization", "content-length", "content-type", "etag",
      "expires", "from", "host", "if-modified-since", "if-unmodified-since",
      "last-modified", "location", "max-forwards", "proxy-authorization",
      "referer", "retry-after", "server", "user-agent"};
  for (size_t i = 0; i < sizeof first_wins / sizeof *first_wins; i++) {
    if (tsi_header_fold_eq(name, (int32_t)n, first_wins[i], strlen(first_wins[i]))) {
      return NULL;
    }
  }
  if (tsi_header_fold_eq(name, (int32_t)n, "cookie", 6)) return "; ";
  return ", ";
}

static TsMap *header_record_of(TsHeaders *h) {
  TsMap *out = ts_map_new(1 /* keyed by string */, &ts_elem_str, &ts_elem_str);
  if (!h) return out;
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *row = &h->rows[i];
    char lower[128];
    size_t n = (size_t)row->name_len;
    if (n >= sizeof lower) n = sizeof lower - 1;
    for (size_t j = 0; j < n; j++) {
      char c = row->name[j];
      lower[j] = (c >= 'A' && c <= 'Z') ? (char)(c - 'A' + 'a') : c;
    }
    lower[n] = '\0';
    TsString *key = ts_str_new_lit(lower);
    // A name already there is one of the three rules above rather than an
    // overwrite, which is what this used to be: the last copy won and node
    // answers the first or the join.
    uint64_t *found = ts_map_slot(out, 0, key);
    if (found) {
      const char *sep = header_join(lower, n);
      if (!sep) {
        ts_str_drop(key);
        continue;
      }
      TsString *had = tsi_word_ptr(*found);
      size_t sn = strlen(sep);
      size_t total = (size_t)had->len + sn + (size_t)row->value_len;
      char *both = tsi_bump_k(total + 1, TS_K_STR_DATA);
      memcpy(both, tsi_bytes(had), (size_t)had->len);
      memcpy(both + had->len, sep, sn);
      memcpy(both + had->len + sn, row->value, (size_t)row->value_len);
      both[total] = '\0';
      TsString *joined = tsi_str_alloc(both, (int64_t)total);
      ts_str_drop(had);
      *found = tsi_ptr_word(joined);
      ts_str_drop(key);
      continue;
    }
    char *vbuf = tsi_bump_k((size_t)row->value_len + 1, TS_K_STR_DATA);
    memcpy(vbuf, row->value, (size_t)row->value_len);
    vbuf[row->value_len] = '\0';
    TsString *val = tsi_str_alloc(vbuf, row->value_len);
    uint64_t *slot = ts_map_insert(out, 0, key);
    *slot = tsi_ptr_word(val);
    ts_str_drop(key);
  }
  return out;
}

TsMap *ts_msg_header_record(TsMessage *m) { return header_record_of(m->headers); }

// `trailers`, folded the way `headers` are.
TsMap *ts_msg_trailer_record(TsMessage *m) { return header_record_of(m->trailers); }

static TsArray *raw_rows_of(TsHeaders *h) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (!h) return out;
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *r = &h->rows[i];
    ts_store_ptr(ts_array_push_slot(out), tsi_msg_str_of(r->name, (size_t)r->name_len));
    ts_store_ptr(ts_array_push_slot(out), tsi_msg_str_of(r->value, (size_t)r->value_len));
  }
  return out;
}

TsArray *ts_msg_raw_headers(TsMessage *m) { return raw_rows_of(m->headers); }
TsArray *ts_msg_raw_trailers(TsMessage *m) { return raw_rows_of(m->trailers); }

// `headersDistinct` and `trailersDistinct`: every value under its name,
// unjoined, in an array each, which is node's other view of the rows.
static TsMap *distinct_of(TsHeaders *h) {
  TsMap *out = ts_map_new(1, &ts_elem_str, &ts_elem_array);
  if (!h) return out;
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *row = &h->rows[i];
    char lower[128];
    size_t n = (size_t)row->name_len;
    if (n >= sizeof lower) n = sizeof lower - 1;
    for (size_t j = 0; j < n; j++) {
      char ch = row->name[j];
      lower[j] = (ch >= 'A' && ch <= 'Z') ? (char)(ch - 'A' + 'a') : ch;
    }
    lower[n] = '\0';
    TsString *key = ts_str_new_lit(lower);
    uint64_t *found = ts_map_slot(out, 0, key);
    TsArray *list;
    if (found) {
      list = tsi_word_ptr(*found);
    } else {
      list = ts_array_new(TS_PTR, 0, &ts_elem_str);
      uint64_t *slot = ts_map_insert(out, 0, key);
      *slot = tsi_ptr_word(list);
    }
    ts_store_ptr(ts_array_push_slot(list), tsi_msg_str_of(row->value, (size_t)row->value_len));
    ts_str_drop(key);
  }
  return out;
}

TsMap *ts_msg_headers_distinct(TsMessage *m) { return distinct_of(m->headers); }
TsMap *ts_msg_trailers_distinct(TsMessage *m) { return distinct_of(m->trailers); }

int tsi_trailers_scan(const char *buf, size_t len, size_t *section) {
  // An empty section is the bare line that ends the body.
  if (len >= 1 && buf[0] == '\n') {
    *section = 1;
    return 1;
  }
  if (len >= 2 && buf[0] == '\r' && buf[1] == '\n') {
    *section = 2;
    return 1;
  }
  if (len >= 1 && buf[0] == '\r') return 0;
  for (size_t i = 0; i + 3 < len; i++) {
    if (buf[i] == '\r' && buf[i + 1] == '\n' && buf[i + 2] == '\r' && buf[i + 3] == '\n') {
      *section = i + 4;
      return 1;
    }
  }
  // A section that cannot be trailer lines: no name may start with these.
  if (len >= 1 && (buf[0] == ' ' || buf[0] == ':')) return -1;
  return 0;
}

int tsi_msg_take_trailers(TsMessage *m, const char *buf, size_t len) {
  if (m->trailers) {
    ts_headers_drop(m->trailers);
    m->trailers = NULL;
  }
  if (len <= 2) return 1;
  struct phr_header rows[32];
  size_t n = sizeof rows / sizeof rows[0];
  int got = phr_parse_headers(buf, len, rows, &n, 0);
  if (got < 0) return 0;
  m->trailers = tsi_headers_new(0);
  for (size_t i = 0; i < n; i++) {
    tsi_headers_borrow(m->trailers, rows[i].name, rows[i].name_len, rows[i].value, rows[i].value_len);
  }
  headers_detach(m->trailers);
  return 1;
}

// The flags and the two calls node's readable half has.
int32_t ts_msg_closed(TsMessage *m) { return m->closed; }
int32_t ts_msg_aborted_flag(TsMessage *m) { return m->was_aborted; }

// `resume`, which node reads a body nobody wants with: the body here is
// already off the wire and delivered after the listener returns, `end` and
// `close` included, so there is nothing to start. The message answers itself.
TsMessage *ts_msg_resume(TsMessage *m) {
  ts_msg_dup(m);
  return m;
}

// `destroy`, which on a server is the connection and on a client is the
// response being given up on.
TsMessage *ts_msg_destroy(TsMessage *m) {
  ts_msg_dup(m);
  if (m->conn) {
    m->conn_ops->destroy(m->conn, m);
  } else if (m->filler && m->fill_ops && m->fill_ops->destroy) {
    m->fill_ops->destroy(m->filler, m);
  } else if (!m->closed) {
    tsi_msg_closed(m);
  }
  return m;
}

// ------------------------------------------------------------ inspection
//
// `Headers { 'content-type': 'text/plain' }`, `Response { status, ... }` and
// `Request { method, url, ... }` in the order node's own classes list them.
void ts_ins_brace(TsString *name);
void ts_ins_begin(int32_t kind);
void ts_ins_key(TsString *s);
void ts_ins_bool(int32_t b);
void ts_ins_num(double x);
void ts_ins_str(TsString *s);
void ts_ins_word(TsString *s);
void ts_ins_end(void);
void tsi_ins_fresh(void);
int32_t ts_ins_limit(int32_t limit);
int32_t tsi_ins_restart_depth(void);
void tsi_ins_stream_parts(const TsStream *s, int32_t bytes, int32_t read);

static void ins_text(void (*put)(TsString *), const char *text) {
  TsString *s = ts_str_new_lit(text);
  put(s);
  ts_str_drop(s);
}

static void ins_owned(void (*put)(TsString *), TsString *s) {
  put(s);
  ts_str_drop(s);
}

// node prints the list as it holds it rather than as it iterates: in the
// order each name first arrived, spelled as it first arrived, and with every
// value of the name joined, `set-cookie` included.
void ts_ins_headers(TsHeaders *h) {
  int32_t limit = tsi_ins_restart_depth();
  ins_text(ts_ins_brace, "Headers ");
  ts_ins_begin(0);
  tsi_ins_fresh();
  for (int32_t i = 0; h && i < h->n; i++) {
    const HeaderRow *r = &h->rows[i];
    int32_t first = tsi_headers_find(h, r->name, (size_t)r->name_len);
    if (first != i) continue;
    ins_owned(ts_ins_key, tsi_msg_str_of(r->name, (size_t)r->name_len));
    size_t total = (size_t)r->value_len;
    for (int32_t j = i + 1; j < h->n; j++) {
      const HeaderRow *more = &h->rows[j];
      if (tsi_header_fold_eq(more->name, more->name_len, r->name, (size_t)r->name_len)) {
        total += 2 + (size_t)more->value_len;
      }
    }
    char *joined = malloc(total + 1);
    if (!joined) abort();
    memcpy(joined, r->value, (size_t)r->value_len);
    size_t at = (size_t)r->value_len;
    for (int32_t j = i + 1; j < h->n; j++) {
      const HeaderRow *more = &h->rows[j];
      if (!tsi_header_fold_eq(more->name, more->name_len, r->name, (size_t)r->name_len)) continue;
      memcpy(joined + at, ", ", 2);
      memcpy(joined + at + 2, more->value, (size_t)more->value_len);
      at += 2 + (size_t)more->value_len;
    }
    ins_owned(ts_ins_str, tsi_msg_str_of(joined, total));
    free(joined);
  }
  ts_ins_end();
  ts_ins_limit(limit);
}

// The body is described rather than asked for: asking makes the stream, and
// node's inspection reads the getter without disturbing anything, so a body
// printed before it is read is still there to read.
void ts_ins_response(TsMessage *m) {
  int32_t limit = tsi_ins_restart_depth();
  ins_text(ts_ins_brace, "Response ");
  ts_ins_begin(0);
  tsi_ins_fresh();
  ins_text(ts_ins_key, "status");
  ts_ins_num((double)m->status);
  ins_text(ts_ins_key, "statusText");
  ins_owned(ts_ins_str, ts_msg_status_text(m));
  ins_text(ts_ins_key, "headers");
  ts_ins_headers(m->headers);
  ins_text(ts_ins_key, "body");
  if (m->stream || m->filler) {
    tsi_ins_stream_parts(m->stream, 1, 0);
  } else if (m->body || m->raw) {
    tsi_ins_stream_parts(NULL, 1, body_disturbed(m));
  } else {
    ins_text(ts_ins_word, "null");
  }
  ins_text(ts_ins_key, "bodyUsed");
  ts_ins_bool(body_disturbed(m));
  ins_text(ts_ins_key, "ok");
  ts_ins_bool(ts_msg_ok(m));
  ins_text(ts_ins_key, "redirected");
  ts_ins_bool(m->redirected);
  ins_text(ts_ins_key, "type");
  ins_owned(ts_ins_str, ts_msg_type(m));
  ins_text(ts_ins_key, "url");
  ins_owned(ts_ins_str, ts_msg_url(m));
  ts_ins_end();
  ts_ins_limit(limit);
}
