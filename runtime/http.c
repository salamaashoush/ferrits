// The HTTP server: one buffer per loop, one `send` per batch, nothing
// allocated for a request nobody reads.
//
// The shape here came out of measuring rather than from a diagram, and three
// numbers decided all of it.
//
// **The parser is not the cost.** `picohttpparser` answers a 142-byte
// keep-alive GET at 19.5 M requests a second on this machine and `llhttp` at
// 8.1 M, so at fifty thousand requests a second the difference between them is
// a third of one percent of a core. The faster one is here because it is also
// the one that allocates nothing and hands back pointers into the buffer it was
// given, which is what the rest of this file is built on; the speed is a bonus
// rather than the reason.
//
// **The syscalls are the cost.** A request that costs one `recv` and one `send`
// is two syscalls, and on this machine a bare C server doing nothing else runs
// out at about the same place node does. So the thing worth optimising is the
// number of syscalls per request, which is why responses are assembled into one
// buffer and sent once: sixteen pipelined requests leave as one `send` rather
// than sixteen. `benchmarks/server/load.c` is what showed this, and the comment
// at the top of it is why the obvious load generators could not.
//
// **The allocation is the rest of it.** bun's own numbers say the Web objects
// are what separate `Bun.serve` from the uWebSockets it is built on: a
// `Request`, a `Headers` and a `Response` are built for every request whether
// or not the handler looks at them. Nothing here builds one until it is read.
// A request's method, target and headers are slices into the loop's read
// buffer, and `req.method` is what turns one into a string. A handler that
// answers a constant allocates nothing at all.
//
// The one thing that costs is a handler keeping the request past its turn. The
// slices point into a buffer the next read overwrites, so a request whose count
// is above one when the handler returns is detached: every slice is copied and
// the object stops borrowing. That is a real copy, and it happens exactly when
// a program asked for it.
#include "blob.h"
#include "http.h"

#include "async.h"
#include "arraybuffer.h"
#include "collections.h"
#include "json.h"
#include "encoding.h"
#include "emitter.h"
#include "except.h"
#include "net.h"
#include "poll.h"
#include "rt.h"
#include "stream.h"
#include "text.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#include "picohttpparser.h"

#ifdef MSG_NOSIGNAL
#define TS_SEND_FLAGS MSG_NOSIGNAL
#else
#define TS_SEND_FLAGS 0
#endif

// One read buffer and one write buffer for the whole loop, borrowed by
// whichever connection is being served. A buffer per connection would be half
// a megabyte of untouched memory per idle socket; uSockets sizes its shared one
// the same way and for the same reason.
//
// The read buffer is padded past its end because the parser reads a word at a
// time and would otherwise need a bounds test per byte.
#define RECV_LEN (512 * 1024)
#define RECV_PAD 32
#define CORK_LEN (16 * 1024)
// A request whose headers do not fit in this has nowhere to go, which is the
// answer node gives too: 8 KB is its `maxHeaderSize`.
#define MAX_HEADERS 100
#define MAX_HEADER_BYTES 8192
// A buffered body is memory whose size the client picks, and this is the one
// number that bounds it. Node has no limit at all and its servers fall over
// for it; bun's is 128 MB, which with a buffer per connection is twelve
// gigabytes across a hundred concurrent uploads rather than one and a half. A
// request that declares more than this is answered 413 before a byte of its
// body is read.
#define MAX_BODY_BYTES (16 * 1024 * 1024)
// A body buffer this size or under is kept for the next request on the same
// connection and a larger one is given back. Keeping it is what stops an
// ordinary POST reallocating on every request; giving the large one back is
// what stops a client that uploads once and then idles holding the whole cap
// for as long as it stays connected.
#define BODY_KEEP (64 * 1024)

static char *shared_recv;
static char *shared_cork;
static size_t cork_used;
// `Date`, which every HTTP server sends and which nothing needs to be right to
// the millisecond. Rebuilt once a second, from a clock read taken once per
// batch of requests rather than once per request.
static char date_line[48];
static size_t date_len;
static int64_t date_second = -1;

static int shared_ready(void) {
  if (shared_recv) return 1;
  shared_recv = malloc(RECV_LEN + RECV_PAD);
  shared_cork = malloc(CORK_LEN);
  if (!shared_recv || !shared_cork) {
    free(shared_recv);
    free(shared_cork);
    shared_recv = NULL;
    shared_cork = NULL;
    return 0;
  }
  return 1;
}

static void refresh_date(void) {
  time_t now = time(NULL);
  if ((int64_t)now == date_second) return;
  date_second = (int64_t)now;
  struct tm g;
  gmtime_r(&now, &g);
  static const char *days[] = {"Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"};
  static const char *months[] = {"Jan", "Feb", "Mar", "Apr", "May", "Jun",
                                 "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"};
  date_len = (size_t)snprintf(date_line, sizeof date_line,
                              "date: %s, %02d %s %d %02d:%02d:%02d GMT\r\n",
                              days[g.tm_wday], g.tm_mday, months[g.tm_mon],
                              g.tm_year + 1900, g.tm_hour, g.tm_min, g.tm_sec);
}

// Decimal, into a caller's buffer, answering how many digits it wrote.
// `snprintf` for a content length is a surprising fraction of a small
// response, and a digit at a time is a division each; `text.c` has the table
// that does two for one multiply, and it is the only one now.
static size_t put_uint(char *out, uint64_t v) {
  return (size_t)tsi_uint_to_buf(v, out);
}

// ----------------------------------------------------------------- headers

typedef struct {
  const char *name;
  const char *value;
  int32_t name_len;
  int32_t value_len;
} HeaderRow;

typedef struct TsHeaders {
  int32_t rc;
  int32_t kind;
  // Whether each row's bytes came from `malloc` or point into the loop's read
  // buffer. A request's are borrowed until something keeps them.
  int32_t owned;
  int32_t n;
  int32_t cap;
  HeaderRow *rows;
} TsHeaders;

static TsHeaders *headers_new(int32_t owned) {
  TsHeaders *h = ts_alloc((int64_t)sizeof(TsHeaders));
  h->rc = 1;
  h->kind = TS_OBJ_HEADERS;
  h->owned = owned;
  return h;
}

static void headers_clear(TsHeaders *h) {
  if (h->owned) {
    for (int32_t i = 0; i < h->n; i++) {
      free((void *)(uintptr_t)h->rows[i].name);
      free((void *)(uintptr_t)h->rows[i].value);
    }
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
  headers_clear(h);
  free(h->rows);
  ts_free(h, (int64_t)sizeof(TsHeaders));
}

TS_ELEM_OPS(ts_elem_headers, void, ts_headers_dup, ts_headers_drop);

static int headers_room(TsHeaders *h) {
  if (h->n < h->cap) return 1;
  int32_t cap = h->cap ? h->cap * 2 : 8;
  HeaderRow *rows = realloc(h->rows, sizeof(HeaderRow) * (size_t)cap);
  if (!rows) return 0;
  h->rows = rows;
  h->cap = cap;
  return 1;
}

static void headers_borrow(TsHeaders *h, const char *n, size_t nn, const char *v,
                           size_t vn) {
  if (!headers_room(h)) return;
  h->rows[h->n].name = n;
  h->rows[h->n].name_len = (int32_t)nn;
  h->rows[h->n].value = v;
  h->rows[h->n].value_len = (int32_t)vn;
  h->n++;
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
    char *n = dup_slice(h->rows[i].name, (size_t)h->rows[i].name_len);
    char *v = dup_slice(h->rows[i].value, (size_t)h->rows[i].value_len);
    if (!n || !v) {
      free(n);
      free(v);
      h->n = i;
      break;
    }
    h->rows[i].name = n;
    h->rows[i].value = v;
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
static int fold_eq(const char *p, int32_t n, const char *want, size_t wn) {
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

static int name_is(const HeaderRow *r, const char *want, size_t n) {
  return fold_eq(r->name, r->name_len, want, n);
}

static int32_t headers_find(TsHeaders *h, const char *name, size_t n) {
  for (int32_t i = 0; i < h->n; i++) {
    if (name_is(&h->rows[i], name, n)) return i;
  }
  return -1;
}

static TsString *str_of(const char *p, size_t n) {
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
  if (tsi_utf8_measure(p, n) >= 0) return str_of(p, n);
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
  return fold_eq(n, (int32_t)len, "set-cookie", 10);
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
  int32_t at = headers_find(h, n, nn);
  if (at < 0) return tsi_null;
  size_t total = 0;
  int32_t rows = 0;
  for (int32_t i = at; i < h->n; i++) {
    if (!name_is(&h->rows[i], n, nn)) continue;
    total += (size_t)h->rows[i].value_len;
    rows++;
  }
  if (rows == 1) return str_of(h->rows[at].value, (size_t)h->rows[at].value_len);
  total += (size_t)(rows - 1) * 2;
  char *b = tsi_bump_k(total + 1, TS_K_STR_DATA);
  size_t off = 0;
  for (int32_t i = at; i < h->n; i++) {
    if (!name_is(&h->rows[i], n, nn)) continue;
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
static void headers_push(TsHeaders *h, const char *n, size_t nn, const char *v,
                         size_t vn) {
  char *nc = dup_slice(n, nn);
  char *vc = dup_slice(v, vn);
  if (!nc || !vc || !headers_room(h)) {
    free(nc);
    free(vc);
    return;
  }
  h->rows[h->n].name = nc;
  h->rows[h->n].name_len = (int32_t)nn;
  h->rows[h->n].value = vc;
  h->rows[h->n].value_len = (int32_t)vn;
  h->n++;
}

// `Headers.append`, which adds a value rather than replacing one.
static void headers_append_slice(TsHeaders *h, const char *n, size_t nn,
                                 const char *v, size_t vn) {
  headers_detach(h);
  int32_t at = headers_find(h, n, nn);
  if (at < 0 || is_set_cookie(n, nn)) {
    headers_push(h, n, nn, v, vn);
    return;
  }
  // Joined into the row that is there, so `get` reads one value and the
  // rendering writes one field, which is what the grammar means.
  size_t old = (size_t)h->rows[at].value_len;
  char *both = malloc(old + 2 + vn + 1);
  if (!both) return;
  memcpy(both, h->rows[at].value, old);
  both[old] = ',';
  both[old + 1] = ' ';
  memcpy(both + old + 2, v, vn);
  both[old + 2 + vn] = '\0';
  free((void *)(uintptr_t)h->rows[at].value);
  h->rows[at].value = both;
  h->rows[at].value_len = (int32_t)(old + 2 + vn);
}

void ts_headers_append(TsHeaders *h, TsString *name, TsString *value) {
  const char *n = tsi_cstr(name);
  const char *v = tsi_cstr(value);
  headers_append_slice(h, n, strlen(n), v, strlen(v));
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
static TsString *header_name_of(const HeaderRow *r) {
  char small[80];
  size_t n = (size_t)r->name_len;
  if (n >= sizeof small) return str_of(r->name, n);
  for (size_t i = 0; i < n; i++) {
    char c = r->name[i];
    small[i] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
  }
  return str_of(small, n);
}

// `new Headers(other)`, which is a copy and not a second name for one set.
//
// The standard fills a fresh header list from the init, so mutating either
// afterwards leaves the other alone; a program that aliased them would see a
// request change after it was made.
TsHeaders *ts_headers_copy(TsHeaders *from) {
  TsHeaders *h = headers_new(1);
  if (!from) return h;
  for (int32_t i = 0; i < from->n; i++) {
    const HeaderRow *r = &from->rows[i];
    headers_push(h, r->name, (size_t)r->name_len, r->value,
                 (size_t)r->value_len);
  }
  return h;
}

TsArray *ts_headers_keys(TsHeaders *h) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  int32_t *idx = headers_order(h);
  for (int32_t i = 0; i < h->n; i++) {
    TsString *s = header_name_of(&h->rows[idx ? idx[i] : i]);
    memcpy(ts_array_push_slot(out), &s, 8);
  }
  free(idx);
  return out;
}

TsArray *ts_headers_values(TsHeaders *h) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  int32_t *idx = headers_order(h);
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *r = &h->rows[idx ? idx[i] : i];
    TsString *s = str_of(r->value, (size_t)r->value_len);
    memcpy(ts_array_push_slot(out), &s, 8);
  }
  free(idx);
  return out;
}

// `[...headers]`, as an array of two-element arrays. A tuple is a layout the
// compiler owns and the runtime has never seen one, so what crosses is the
// shape both ends already have.
TsArray *ts_headers_entries(TsHeaders *h) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_array);
  int32_t *idx = headers_order(h);
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *r = &h->rows[idx ? idx[i] : i];
    TsArray *pair = ts_array_new(8, 2, &ts_elem_str);
    TsString *k = header_name_of(r);
    TsString *v = str_of(r->value, (size_t)r->value_len);
    memcpy(pair->data, &k, 8);
    memcpy(pair->data + 8, &v, 8);
    memcpy(ts_array_push_slot(out), &pair, 8);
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
    TsArray *pair;
    memcpy(&pair, rows->data + i * 8, 8);
    void *name;
    void *value;
    memcpy(&name, pair->data, 8);
    memcpy(&value, pair->data + 8, 8);
    // Node hands the value first and the name second, which reads backwards
    // and is what the standard says.
    f(c->env, value, name, 2);
  }
  ts_array_drop(rows);
}

// `getSetCookie`, which is the one field a program has to read row by row.
TsArray *ts_headers_set_cookie(TsHeaders *h) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  for (int32_t i = 0; i < h->n; i++) {
    if (!name_is(&h->rows[i], "set-cookie", 10)) continue;
    TsString *s = str_of(h->rows[i].value, (size_t)h->rows[i].value_len);
    memcpy(ts_array_push_slot(out), &s, 8);
  }
  return out;
}

int32_t ts_headers_has(TsHeaders *h, TsString *name) {
  const char *n = tsi_cstr(name);
  return headers_find(h, n, strlen(n)) >= 0;
}

void ts_headers_set(TsHeaders *h, TsString *name, TsString *value) {
  headers_detach(h);
  const char *n = tsi_cstr(name);
  const char *v = tsi_cstr(value);
  size_t nn = strlen(n);
  int32_t at = headers_find(h, n, nn);
  char *vc = dup_slice(v, strlen(v));
  if (!vc) return;
  if (at >= 0) {
    free((void *)(uintptr_t)h->rows[at].value);
    h->rows[at].value = vc;
    h->rows[at].value_len = (int32_t)strlen(vc);
    // Any further row with the same name goes: `set` replaces the field, and
    // only `Set-Cookie` can have been more than one to begin with.
    int32_t out = at + 1;
    for (int32_t i = at + 1; i < h->n; i++) {
      if (name_is(&h->rows[i], n, nn)) {
        free((void *)(uintptr_t)h->rows[i].name);
        free((void *)(uintptr_t)h->rows[i].value);
        continue;
      }
      h->rows[out++] = h->rows[i];
    }
    h->n = out;
    return;
  }
  char *nc = dup_slice(n, nn);
  if (!nc || !headers_room(h)) {
    free(nc);
    free(vc);
    return;
  }
  h->rows[h->n].name = nc;
  h->rows[h->n].name_len = (int32_t)nn;
  h->rows[h->n].value = vc;
  h->rows[h->n].value_len = (int32_t)strlen(vc);
  h->n++;
}

// Every row with the name, not the first: `Set-Cookie` may be several and
// deleting one of them would leave a field the program asked to be rid of.
void ts_headers_delete(TsHeaders *h, TsString *name) {
  const char *n = tsi_cstr(name);
  size_t nn = strlen(n);
  int32_t out = 0;
  for (int32_t i = 0; i < h->n; i++) {
    if (name_is(&h->rows[i], n, nn)) {
      if (h->owned) {
        free((void *)(uintptr_t)h->rows[i].name);
        free((void *)(uintptr_t)h->rows[i].value);
      }
      continue;
    }
    h->rows[out++] = h->rows[i];
  }
  h->n = out;
}

// --------------------------------------------------------------- a message
//
// One layout for both halves. A request carries a method and a target and a
// response carries a status, and nothing else about them differs enough to be
// worth two objects and two counting pairs. The type checker is what keeps
// `res.method` from compiling.

typedef struct TsMessage {
  int32_t rc;
  int32_t kind;
  int32_t status;
  // Whether `method` and `url` point at bytes this owns.
  int32_t owned;
  const char *method;
  const char *url;
  int32_t method_len;
  int32_t url_len;
  // A body, in whichever of its two forms. A response built from a string
  // holds the string; a request holds the bytes that arrived, borrowed from
  // wherever they are sitting until something keeps the request. That is a
  // second ownership flag rather than the one above because the two are
  // decided at different moments: a request whose body straddles two reads has
  // its method and target copied while its body is still on its way.
  TsString *body;
  const char *raw;
  int64_t raw_len;
  int32_t raw_owned;
  // Room past `raw_len`, for a body this message is accumulating itself. Only
  // a filler with no buffer of its own uses it: the server hands over the
  // connection's buffer whole, and a client has nowhere else to put the bytes.
  int64_t raw_cap;
  // Whether the whole message has arrived, which is `req.complete`.
  //
  // Not "nothing is filling it": node's is false inside a handler even for a
  // body that came with the head, because it is set when the stream ends and
  // the stream ends after the handler has had its turn to listen. So this is
  // set where the `end` event fires, which is the same moment.
  int32_t complete;
  // Whether the body has been read. A body is a stream in the standard and
  // reading one disturbs it, so the second `text()` or `bytes()` answers a
  // rejected promise rather than the bytes again. A message with no body at
  // all is never disturbed, which is why `new Response().text()` may be called
  // twice and `new Response("").text()` may not.
  int32_t body_used;
  // `req.body`, made on the first read of it and the same object after. A
  // request nobody streams never has one.
  TsStream *stream;
  // Who is still filling this body, borrowed and cleared the moment the body
  // is complete. It is what `text()` needs to answer a promise that settles
  // later rather than a wrong answer now, and what `body` needs to hand the
  // stream a source. A message whose body arrived whole never has one, which
  // is every request a client sent in one go.
  //
  // A table rather than a `TsHttp *` because there are two fillers and only
  // one of them is in this file: `http.h` carries why that matters.
  void *filler;
  const TsBodyOps *fill_ops;
  // What a `text()`, `bytes()`, `json()` or `arrayBuffer()` that asked before
  // the bytes were here is waiting on, and which of the four it was.
  TsPromise *body_promise;
  int32_t body_promise_as;
  TsHeaders *headers;
  // The node-shaped response, which is a `ServerResponse` rather than a
  // `Response`: the handler is handed one to fill in and finishes it later.
  // NULL for every message `serve` makes, which is all of them until a program
  // calls `createServer`.
  struct SrvRes *srv;
  // The reason phrase a response carried, or NULL for the status's own. A
  // client reads it off the wire and `new Response(b, { statusText })` writes
  // one; both are observable and neither can be derived from the status, node
  // answering the empty string for a code it has no phrase for.
  char *status_text;
  // Whether a redirect was followed to get here, which is `Response.redirected`
  // and the one thing about the chain that survives it.
  int32_t redirected;
  // The minor version of HTTP/1 this message was, which is the `1` in
  // `httpVersion`'s "1.1" and is `0` for a peer that spoke 1.0. A message the
  // program built has none and answers node's default.
  int32_t http_minor;
  // `Response.type`, as the three this can be: 0 `default`, which is a
  // response the program built, 1 `basic`, which is one a client fetched, and
  // 2 `error`, which is `Response.error()`. The other two the standard names,
  // `cors` and `opaque`, are a browser's answer to a cross-origin policy that
  // has no meaning outside one.
  int32_t msg_type;
  // What `req.on("data")` and `req.on("end")` registered.
  //
  // Node's `IncomingMessage` is a stream and a program reads its body by
  // listening for the bytes. The bytes are already here by the time a handler
  // runs, `serve` having buffered them, so what these are for is the shape
  // rather than the plumbing: a listener registers and then returns, and the
  // body is handed over after that.
  TsListener *on_data;
  TsListener *on_end;
} TsMessage;

// What a `ServerResponse` is over a `Response`: somewhere to accumulate the
// body, and the promise `end` settles.
//
// The promise is why this is an adapter rather than a second server. A handler
// answering a promise is a path `serve` already has, with the parking, the
// ordering and the batching already written; `createServer` builds one, hands
// the program a response object, and lets `end` settle it. Everything after
// that is the code that was already there.
typedef struct SrvRes {
  char *out;
  int64_t len;
  int64_t cap;
  TsPromise *done;
  int32_t ended;
  // Whether anything has committed the head, which is what `headersSent`
  // answers. Node sets it when the head goes on the wire, which is at
  // `writeHead` or at the first `write`; nothing goes out here before `end`,
  // so what this records is the same decision at the same moment rather than
  // the send.
  int32_t head_sent;
  // Whether `write` was called before `end`.
  //
  // Node's framing follows from when the head has to go out. `end(body)` alone
  // knows the length, so it sends a `content-length`; a `write` before it does
  // not, so the head is already gone by the time the length is known and the
  // body has to be chunked. The chunks are framed as they are written here
  // rather than at the end, so the boundaries are the ones the program made
  // and the bytes on the wire are node's.
  int32_t chunked;
} SrvRes;

// Defined with the node-shaped server at the end of this file, and needed
// where a message is released and where a handler is called.
static void http_events_free(TsHttp *h);

// The upgrade, in `runtime/ws.c`. Declared here rather than in a header
// because it is the whole of the boundary: this file hands over a descriptor,
// a record layer and the bytes it read past the request, and never looks at a
// WebSocket again.
void *tsi_ws_adopt(int fd, void *tls, const TsTlsOps *ops, const char *key,
                   size_t key_len, const char *protocol, size_t protocol_len,
                   const char *ext, size_t ext_len, const char *rest,
                   size_t rest_len);
void tsi_ws_start(void *ws);
void ts_ws_drop(void *ws);
static SrvRes *srv_of(TsMessage *m);
static void msg_deliver_body(TsMessage *m);

// A body still arriving belongs to the connection reading it, and these are
// the two things a message needs from one. They are defined with the
// connection rather than here because that is where the state they touch is;
// what a message knows is only that it has one.

static TsMessage *msg_new(void) {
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
  if (m->owned) {
    free((void *)(uintptr_t)m->method);
    free((void *)(uintptr_t)m->url);
  }
  if (m->raw_owned) free((void *)(uintptr_t)m->raw);
  free(m->status_text);
  if (m->srv) {
    free(m->srv->out);
    if (m->srv->done) ts_promise_drop(m->srv->done);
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
  // A message that was never handed its body still holds what registered for
  // it, and one of those listeners may have captured the message: the count
  // would then never reach here at all if this were the only place they were
  // let go of, which is why `msg_deliver_body` clears them the moment the body
  // is over. This is the message nothing listened to.
  tsi_listeners_free(&m->on_data);
  tsi_listeners_free(&m->on_end);
  ts_free(m, (int64_t)sizeof(TsMessage));
}

TS_ELEM_OPS(ts_elem_msg, void, ts_msg_dup, ts_msg_drop);

// A request that outlived the turn it arrived in. Its slices point into the
// loop's read buffer, which the next read overwrites, so keeping one means
// copying it. This is the only allocation a handler can cause by accident, and
// it happens exactly where the program asked for it.
static void msg_detach(TsMessage *m) {
  if (!m->owned) {
    m->method = dup_slice(m->method, (size_t)m->method_len);
    m->url = dup_slice(m->url, (size_t)m->url_len);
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

TsString *ts_msg_method(TsMessage *m) {
  return str_of(m->method ? m->method : "", (size_t)m->method_len);
}

TsString *ts_msg_url(TsMessage *m) {
  return str_of(m->url ? m->url : "", (size_t)m->url_len);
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
static const char *msg_unreadable(TsMessage *m) {
  if (body_taken(m)) return "Body is unusable: Body has already been read";
  // The bytes are going to a stream somebody else is holding, so there is
  // nothing left here to answer with. The standard would drain that stream
  // instead; refusing is the honest half of that until something does.
  if (m->stream && m->filler) return "Body is unusable: Body has already been read";
  return NULL;
}

TsPromise *ts_msg_text(TsMessage *m) {
  TsPromise *p = tsi_promise_for_str();
  const char *no = msg_unreadable(m);
  if (no) {
    tsi_promise_settle_error(p, no);
    return p;
  }
  // Still arriving, so this settles when it has. That is what a promise is for
  // and it is why the handler was allowed to run before the body was here.
  if (m->filler) {
    m->fill_ops->await_body(m->filler, m, p, TS_BODY_AS_TEXT);
    return p;
  }
  TsString *s = msg_whole_text(m);
  if (!s) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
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
    tsi_promise_settle_error(p, no);
    return p;
  }
  if (m->filler) {
    m->fill_ops->await_body(m->filler, m, p, TS_BODY_AS_JSON);
    return p;
  }
  TsString *text = msg_whole_text(m);
  if (!text) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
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
    tsi_promise_settle_error(p, no);
    return p;
  }
  if (m->filler) {
    m->fill_ops->await_body(m->filler, m, p, TS_BODY_AS_BUFFER);
    return p;
  }
  TsArray *a = msg_whole_bytes(m);
  if (!a) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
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
  TsMessage *c = msg_new();
  c->status = m->status;
  c->redirected = m->redirected;
  if (m->status_text) c->status_text = dup_slice(m->status_text, strlen(m->status_text));
  if (m->method) {
    c->method = dup_slice(m->method, (size_t)m->method_len);
    c->method_len = m->method_len;
  }
  if (m->url) {
    c->url = dup_slice(m->url, (size_t)m->url_len);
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
    c->headers = headers_new(1);
    for (int32_t i = 0; i < m->headers->n; i++) {
      const HeaderRow *r = &m->headers->rows[i];
      headers_push(c->headers, r->name, (size_t)r->name_len, r->value,
                   (size_t)r->value_len);
    }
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
  TsMessage *m = msg_new();
  m->status = code;
  m->headers = headers_new(1);
  const char *u = tsi_cstr(url);
  headers_push(m->headers, "location", 8, u, strlen(u));
  return m;
}

// `Response.error()`, which is the network error a program can tell from a
// server's own answer: status zero, and `ok` false because zero is not in the
// range.
TsMessage *ts_response_error(void) {
  TsMessage *m = msg_new();
  m->status = 0;
  m->msg_type = 2;
  m->headers = headers_new(1);
  return m;
}

// `new Request(url, init)`, which is the same object a `Response` is under the
// other type: a method, a target, a header set and a body.
//
// The media type a string body carries is set here for the reason
// `ts_response_new` sets one: `req.headers.get("content-type")` can see it, and
// the standard puts extracting the body before anything reads the headers.
TsMessage *ts_request_new(TsString *url, TsString *method, TsHeaders *headers,
                          TsString *body_str, TsArray *body_bytes,
                          int32_t form) {
  const char *m = method ? tsi_cstr(method) : "GET";
  const char *u = url ? tsi_cstr(url) : "";
  TsMessage *r = tsi_msg_new_request(m, strlen(m), u, strlen(u));
  if (headers) {
    for (int32_t i = 0; i < headers->n; i++) {
      const HeaderRow *row = &headers->rows[i];
      headers_push(r->headers, row->name, (size_t)row->name_len, row->value,
                   (size_t)row->value_len);
    }
  }
  if (body_str) {
    ts_str_dup(body_str);
    r->body = body_str;
    if (headers_find(r->headers, "content-type", 12) < 0) {
      if (form) {
        headers_push(r->headers, "content-type", 12,
                     "application/x-www-form-urlencoded;charset=UTF-8", 46);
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
TsArray *ts_msg_raw_headers(TsMessage *m) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  if (!m->headers) return out;
  for (int32_t i = 0; i < m->headers->n; i++) {
    const HeaderRow *r = &m->headers->rows[i];
    TsString *n = str_of(r->name, (size_t)r->name_len);
    TsString *v = str_of(r->value, (size_t)r->value_len);
    memcpy(ts_array_push_slot(out), &n, 8);
    memcpy(ts_array_push_slot(out), &v, 8);
  }
  return out;
}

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
  int32_t i = headers_find(m->headers, "content-type", 12);
  if (i < 0) return NULL;
  return str_of(m->headers->rows[i].value, (size_t)m->headers->rows[i].value_len);
}

// `blob()`, which is `bytes()` with the message's own `content-type` on it.
// The standard says exactly that: the blob's type is the body's, lower-cased,
// and empty where there is none.
TsPromise *ts_msg_blob(TsMessage *m) {
  TsPromise *p = tsi_promise_for(&ts_elem_blob);
  const char *no = msg_unreadable(m);
  if (no) {
    tsi_promise_settle_error(p, no);
    return p;
  }
  if (m->filler) {
    m->fill_ops->await_body(m->filler, m, p, TS_BODY_AS_BLOB);
    return p;
  }
  TsArray *a = msg_whole_bytes(m);
  if (!a) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
    return p;
  }
  TsString *type = msg_content_type(m);
  TsBlob *b = tsi_blob_of(a->data, a->len, type);
  if (type) ts_str_drop(type);
  ts_array_drop(a);
  tsi_promise_settle_ptr(p, b);
  return p;
}

TsPromise *ts_msg_bytes(TsMessage *m) {
  TsPromise *p = tsi_promise_for_array();
  const char *no = msg_unreadable(m);
  if (no) {
    tsi_promise_settle_error(p, no);
    return p;
  }
  if (m->filler) {
    m->fill_ops->await_body(m->filler, m, p, TS_BODY_AS_BYTES);
    return p;
  }
  TsArray *a = msg_whole_bytes(m);
  if (!a) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
    return p;
  }
  tsi_promise_settle_array(p, a);
  return p;
}

// A message's headers, made on the first read rather than on every request.
TsHeaders *ts_msg_headers(TsMessage *m) {
  if (!m->headers) m->headers = headers_new(1);
  ts_headers_dup(m->headers);
  return m->headers;
}

// `new Response(body)`. Status 200 and a `content-type` the serialiser
// supplies, which is what the specification says a string body gets.
TsMessage *ts_response_new(TsString *body) {
  TsMessage *m = msg_new();
  if (body) {
    ts_str_dup(body);
    m->body = body;
    // Extracting a body from a string sets `text/plain;charset=UTF-8`, and it
    // is set here rather than when the response is rendered because
    // `res.headers.get("content-type")` can see it: node answers the type on a
    // `Response` nothing has sent. An init that names its own replaces this,
    // which is the order the standard puts them in too.
    tsi_msg_set_header(m, "content-type", 12, "text/plain;charset=UTF-8", 24);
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
  TsMessage *m = msg_new();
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
  TsMessage *m = msg_new();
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
    tsi_msg_set_header(m, "content-type", 12, tsi_bytes(type), (size_t)type->len);
  }
  return m;
}

TsMessage *ts_response_new_stream(TsStream *body) {
  TsMessage *m = msg_new();
  if (body) {
    ts_stream_dup(body);
    m->stream = body;
  }
  return m;
}

// The status a `Response` init asked for. A separate call rather than an
// argument to each of the three constructors, so a response built without an
// init costs nothing it did not ask for, which is what the plaintext benchmark
// measures.
void ts_msg_set_status(TsMessage *m, double status) {
  if (!m) return;
  int32_t code = (int32_t)status;
  if (code < 200 || code > 599) {
    tsi_throw_message("a Response status has to be between 200 and 599");
  }
  m->status = code;
}

TsHeaders *ts_headers_new(void) { return headers_new(1); }

// ------------------------------------------------------------- the server

enum { ROLE_LISTEN = 1, ROLE_CONN = 2 };

struct TsHttp {
  int32_t rc;
  int32_t kind;
  int fd;
  int32_t interest;
  int32_t role;

  // The record layer, where there is one. On a listener it is the context
  // every connection it accepts is wrapped in; on a connection it is that
  // connection's own state. Both are opaque here, and the table is how they
  // are used: naming anything inside would make every program that serves
  // plain HTTP link BoringSSL's SSL layer, which is 1.2 MB.
  void *tls;
  const TsTlsOps *tls_ops;
  // How a listener lets its context go, and how it wraps what it accepts.
  //
  // Pointers rather than calls by name, for the reason the table above is one:
  // a name here is a reference from this file, and `tls.c` reaches BoringSSL's
  // SSL layer. `http_shut` and `listener_readable` are on every HTTP path, so
  // naming either would put 1.2 MB into a program that serves plain HTTP.
  // `ts_serve_tls` and `ts_https_create_server` fill both, and they are the
  // only two functions here that name anything in `tls.c`; nothing reaches
  // either in a program that never asks for a certificate.
  void (*ctx_drop)(void *ctx);
  void *(*ctx_wrap)(void *ctx, int fd, const TsTlsOps **ops);
  // Whether the handshake has finished, and which readiness it is waiting for
  // while it has not. A record is a unit, so a read may need to write.
  int32_t tls_ready;
  int32_t tls_want;

  // A listener. The handler is the closure object rather than a copy of its
  // fields, because keeping it means keeping a reference: a helper borrows its
  // arguments and dups whatever it holds on to, which is what `ts_set_timeout`
  // does with the callback it keeps. Copying the struct out took the
  // environment without counting it, and the release pass then freed it under
  // the server.
  void *handler;
  // The node-shaped surface, which is the same server under listeners. A
  // program uses one shape or the other: `serve` takes a handler and
  // `createServer` registers a `request` listener, and the two are told apart
  // by which of these is set.
  TsListener *on_request;
  TsListener *on_listening;
  TsListener *on_close;
  TsListener *on_error;
  // A request that stops being one. `Upgrade: websocket` hands the descriptor,
  // the record layer and whatever was read past the request to `runtime/ws.c`,
  // and this connection is finished with without closing anything.
  TsListener *on_upgrade;
  const TsElemOps *ws_ops;
  // The same handover, where what takes it is a `WebSocketServer` rather than
  // a listener the program wrote. `http.h` carries why that is a table.
  void *up_owner;
  const TsUpgradeHooks *up_hooks;
  // This server was made to be upgraded and serves nothing else, which is what
  // `new WebSocketServer({ port })` is. A plain request to one is answered 426
  // Upgrade Required, which is the answer `ws` installs a request handler to
  // give and is a different thing from a server with no handler at all.
  int32_t upgrade_only;
  // How to release the `ServerResponse` this hands a listener, which is a
  // message and is released through the table the compiler emitted.
  const TsElemOps *msg_ops;
  // Started by `createServer` rather than by `serve`, which decides who the
  // bind reports to: node's reports through the `listening` event and this
  // one's answers the promise `serve` returned.
  int32_t node_shaped;
  TsPromise *done;
  int32_t local_port;
  char local[64];

  // A connection.
  TsHttp *server;
  // What was read and not yet parsed: the tail of a request that straddled two
  // reads, or everything queued behind a handler that has not answered.
  //
  // `partial_off` is why this is parsed where it lies rather than copied back
  // into the loop's buffer first. A batch of pipelined requests behind a
  // handler that parks once per request was copied out and copied back once
  // per request, which is quadratic in the depth of the batch and was a fifth
  // of the time this server spent on one.
  char *partial;
  size_t partial_off;
  size_t partial_len;
  size_t partial_cap;
  // What was written and not yet accepted by the socket.
  char *pending;
  size_t pending_len;
  size_t pending_off;
  size_t pending_cap;
  int32_t closing;
  // Answers rendered and not sent, because more of this batch is on its way.
  // The loop flushes every connection on this list before it waits, so the
  // bytes are never held past the moment they would have gone out anyway.
  TsHttp *held_next;
  int32_t held;
  // Whether a handler has been called and has not answered yet. Nothing more
  // is read or parsed until it has: responses go out in the order their
  // requests arrived, and the buffer the unparsed ones are sitting in is the
  // loop's rather than this connection's.
  int32_t waiting;
  // A request's body while it is still arriving. Nothing is collected at all
  // for one that came whole in a single read, which is every request a client
  // sent in one go: the message borrows those bytes where they lie, exactly as
  // it borrows its method and its target. This is what the other case needs,
  // and it belongs to the connection so that one buffer serves every request
  // on it.
  char *body_buf;
  size_t body_cap;
  size_t body_len;
  // The declared length, and -1 while the framing is chunked and the length is
  // therefore not knowable until the last chunk says so.
  int64_t body_want;
  int32_t collecting;
  int32_t chunked;
  // Where the bytes of the body go. A body nobody has asked to stream is
  // buffered, which is what `text()` reads; asking for `body` switches the
  // sink to the stream and from then on the consumer's appetite is what
  // decides whether this connection reads.
  TsStream *sink;
  int32_t body_paused;
  // How much of a declared body has arrived, which `body_len` no longer says
  // once the bytes are going to a stream rather than into the buffer.
  size_t body_len_seen;
  // The consumer cancelled, so the rest of the body is read past rather than
  // kept: a server that stopped reading would parse it as the next request.
  int32_t body_dropping;
  struct phr_chunked_decoder chunk;
  // Read off the request line and its `connection` field, and wanted again
  // when the body finishes arriving several reads later.
  int keep_pending;
  // A response whose body is a stream, still going out. Nothing else may be
  // parsed or answered while it is: the answers go in the order they were
  // asked for and this one has not finished being said.
  TsStream *out;
  int32_t out_keep;
  int32_t out_pulling;
  // The connections a listener has open, so that closing the server closes
  // them. No reference either way beyond the one a connection already holds on
  // its listener: `http_shut` leaves the list before anything else, so a
  // connection on its way out is off it first.
  TsHttp *conns;
  TsHttp *conn_next;
  TsHttp **conn_at;
  // The request object handed to the handler, kept across requests on this
  // connection. Reused only when the handler gave it back, which its count
  // says.
  TsMessage *req;
};

static void http_shut(TsHttp *h);
static void held_leave(TsHttp *h);

void ts_http_dup(void *p) {
  TsHttp *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("dup of a server whose count is already negative", h);
  if (h->kind != TS_OBJ_HTTP)
    rc_fail("dup of a server with a corrupt kind, probably already freed", h);
#endif
  h->rc++;
}

void ts_http_drop(void *p) {
  TsHttp *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("drop of a server whose count is already negative", h);
  if (h->kind != TS_OBJ_HTTP)
    rc_fail("drop of a server with a corrupt kind, probably already freed", h);
#endif
  if (--h->rc > 0) return;
  http_shut(h);
  if (h->out) ts_stream_drop(h->out);
  if (h->handler) ts_closure_drop(h->handler);
  http_events_free(h);
  if (h->done) ts_promise_drop(h->done);
  if (h->server) ts_http_drop(h->server);
  if (h->req) ts_msg_drop(h->req);
  free(h->partial);
  free(h->pending);
  free(h->body_buf);
  ts_free(h, (int64_t)sizeof(TsHttp));
}

TS_ELEM_OPS(ts_elem_http, void, ts_http_dup, ts_http_drop);

static TsHttp *http_new(int fd, int32_t role) {
  TsHttp *h = ts_alloc((int64_t)sizeof(TsHttp));
  h->rc = 1;
  h->kind = TS_OBJ_HTTP;
  h->fd = fd;
  h->role = role;
  return h;
}

// The poller's reference is taken when the interest becomes non-empty and given
// back when it becomes empty, exactly as a socket's is. Unlike a socket, a
// connection stays registered for reading for its whole life: a server always
// has somewhere to put the next request, so there is no `epoll_ctl` per
// request here at all.
static int http_arm(TsHttp *h, int mask) {
  if (h->fd < 0) mask = 0;
  int was = h->interest;
  if (mask == was) return 1;
  if (!tsi_loop_watch(h->fd, was, mask, h)) return 0;
  h->interest = mask;
  if (!was) ts_http_dup(h);
  else if (!mask) ts_http_drop(h);
  return 1;
}

// What this connection waits for, in one place, because four things now have
// an opinion about it and the poller is level-triggered: a descriptor left
// registered with nothing to do reports ready on every pass.
//
// The order is the order of authority. A connection on its way out waits for
// nothing. One with a body still arriving waits to read it, unless the
// consumer of that body has said it has had enough, which is the whole of what
// backpressure is here. One with a handler out waits for nothing, because
// nothing it read could be answered before what is already queued. Everything
// else waits to read.
static void conn_rearm(TsHttp *c) {
  int mask = 0;
  if (!c->closing && c->fd >= 0) {
    // The record layer waiting on the direction it does not belong to, which
    // is a handshake flight going out under a read or a write that needs one
    // more record in first. It is added rather than substituted: the two rules
    // below still say what this connection owes.
    mask |= c->tls_want;
    // Behind on writing, so the socket has to say when it can take more. This
    // is a direction of its own rather than an alternative to reading: a
    // handler answering the request's own body streams in and out at once, and
    // waiting for one of the two would wait for ever.
    if (c->pending_len > c->pending_off) mask |= TS_POLL_WRITE;
    if (c->collecting) {
      // A body still arriving, unless whoever is reading it has had enough,
      // which is the whole of the backpressure.
      if (!c->body_paused) mask |= TS_POLL_READ;
    } else if (!c->waiting && !c->out) {
      // Nothing owed, so the next request.
      mask |= TS_POLL_READ;
    }
  }
  http_arm(c, mask);
}

static void http_shut(TsHttp *h) {
  held_leave(h);
  if (h->conn_at) {
    *h->conn_at = h->conn_next;
    if (h->conn_next) h->conn_next->conn_at = h->conn_at;
    h->conn_at = NULL;
    h->conn_next = NULL;
  }
  if (h->fd < 0) return;
  // A body still arriving is a stream whose source has just gone, and a read
  // parked on one of those would never settle: whoever was waiting for the
  // next chunk would wait for the life of the process, holding this connection
  // and its promise with it. Saying so is what ends that, and it is what the
  // client did by leaving.
  if (h->sink) {
    TsStream *body = h->sink;
    h->sink = NULL;
    tsi_stream_fail(body, "the connection closed before the body arrived");
  }
  h->collecting = 0;
  if (h->tls) {
    // A connection's own state; a listener's is the context, which is counted
    // and goes back through its own release rather than this one.
    if (h->role == ROLE_CONN) {
      h->tls_ops->shutdown(h->tls);
      h->tls_ops->release(h->tls);
    } else if (h->ctx_drop) {
      h->ctx_drop(h->tls);
    }
    h->tls = NULL;
    h->tls_ops = NULL;
  }
  int had = h->interest;
  if (had) {
    tsi_loop_watch(h->fd, had, 0, h);
    h->interest = 0;
  }
  close(h->fd);
  h->fd = -1;
  if (had) ts_http_drop(h);
}

// The consumer's appetite, as the poller's interest, which is the sentence
// that makes a body a stream rather than a queue with a promise on it. A
// handler that stops reading stops the reads, and what the client keeps
// sending then piles up in a socket buffer the kernel bounds rather than in a
// list this process does not.
static void body_want(void *source, int on) {
  TsHttp *c = source;
  c->body_paused = !on;
  conn_rearm(c);
}

// The consumer will not read the rest of it. The rest is still read, because a
// server that stopped would parse the body it abandoned as the next request,
// but it is read past rather than kept.
static TsPromise *body_cancel(void *source) {
  TsHttp *c = source;
  c->body_dropping = 1;
  c->body_paused = 0;
  c->sink = NULL;
  conn_rearm(c);
  // Nothing to wait for: the rest is read past whether or not anyone asked.
  return NULL;
}

static const TsStreamSource body_source = {body_want, body_cancel};

// A reader that asked before the bytes were here. One slot, because a body may
// be read once, so a second question cannot be outstanding.
void tsi_msg_park_body(TsMessage *m, TsPromise *p, int32_t as) {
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
  return 1;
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
static void server_await_body(void *owner, TsMessage *m, TsPromise *p,
                              int32_t as) {
  (void)owner;
  tsi_msg_park_body(m, p, as);
}

// How much of a body may sit unread before the reads stop. A consumer keeping
// up never reaches it and one that has stopped reaches it within a read or
// two, which is what turns a slow consumer into a slow reader rather than into
// a growing list.
#define BODY_WATER (64 * 1024)

static TsStream *server_body_stream(void *owner, TsMessage *m) {
  TsHttp *c = owner;
  if (m->stream) return m->stream;
  m->stream = tsi_stream_new(c, &body_source, BODY_WATER);
  c->sink = m->stream;
  // What arrived with the headers goes in first, so a handler sees the body
  // from its first byte rather than from wherever it happened to start.
  if (c->body_len) {
    tsi_stream_push(m->stream, c->body_buf, (int64_t)c->body_len);
    c->body_len = 0;
  }
  return m->stream;
}

static const TsBodyOps server_body_ops = {server_await_body, server_body_stream};

// ---------------------------------------------------------- writing back

static int cork_room(size_t want) { return cork_used + want <= CORK_LEN; }

// One span out, and whatever the socket would not take is kept. The connection
// then asks to be told when it can write again and reads nothing until it has
// drained: that is the backpressure, and without it a slow client is a buffer
// that grows without bound.
//
// Anything already waiting goes first, because a response cannot overtake the
// one before it.
static int flush_span(TsHttp *c, const char *data, size_t len) {
  if (c->pending_len > c->pending_off) {
    // Something was already waiting, so this joins the back of it rather than
    // overtaking it.
    size_t left = c->pending_len - c->pending_off;
    if (c->pending_cap < left + len) {
      size_t cap = left + len;
      char *p = realloc(c->pending, cap);
      if (!p) return 0;
      c->pending = p;
      c->pending_cap = cap;
    }
    memmove(c->pending, c->pending + c->pending_off, left);
    memcpy(c->pending + left, data, len);
    c->pending_off = 0;
    c->pending_len = left + len;
    data = c->pending;
    len = c->pending_len;
  }
  size_t off = 0;
  while (off < len) {
    ssize_t n;
    if (c->tls) {
      int64_t got = 0;
      const char *msg = NULL;
      int r = c->tls_ops->write(c->tls, data + off, (int64_t)(len - off), &got, &msg);
      if (r == TS_TLS_FAILED) return 0;
      if (r != TS_TLS_DONE) {
        // The record layer has the bytes and the socket would not take them,
        // so what is left is the readiness it named. `conn_rearm` reads
        // `tls_want`, which is why it is set rather than acted on here.
        c->tls_want = r == TS_TLS_WANT_WRITE ? TS_POLL_WRITE : TS_POLL_READ;
        break;
      }
      c->tls_want = 0;
      n = (ssize_t)got;
    } else {
      n = send(c->fd, data + off, len - off, TS_SEND_FLAGS);
    }
    if (n > 0) {
      off += (size_t)n;
      continue;
    }
    if (n < 0 && errno == EINTR) continue;
    if (n == 0 || errno == EAGAIN || errno == EWOULDBLOCK) break;
    return 0;
  }
  if (off >= len) {
    c->pending_len = 0;
    c->pending_off = 0;
    // Nothing to listen for while a handler is out, unless a body is still
    // arriving for it, which is what `conn_rearm` weighs up.
    conn_rearm(c);
    return 1;
  }
  if (data != c->pending) {
    size_t left = len - off;
    if (c->pending_cap < left) {
      char *p = realloc(c->pending, left);
      if (!p) return 0;
      c->pending = p;
      c->pending_cap = left;
    }
    memcpy(c->pending, data + off, left);
    c->pending_len = left;
    c->pending_off = 0;
  } else {
    c->pending_off = off;
  }
  // Reading stops until it has drained, which is what makes a slow reader cost
  // one buffer rather than an unbounded queue. What decides that is the one
  // rule, because a connection can owe both directions at once.
  conn_rearm(c);
  return 1;
}

// Everything the cork buffer holds, in one `send`. Sixteen pipelined responses
// leave here as one syscall rather than sixteen.
static int flush(TsHttp *c) {
  size_t len = cork_used;
  cork_used = 0;
  return flush_span(c, shared_cork, len);
}

// The connections holding answers they have not sent. The list is the loop's
// rather than a field on the loop because the loop has no idea what an HTTP
// connection is; `tsi_http_flush_held` is the whole of the interface and
// `pump_once` calls it in the one place it matters, immediately before it
// would sleep.
static TsHttp *held_head;

// No reference is taken, and it does not need one. A connection joins only
// while a handler of its own is out, and the `Pending` that handler parked on
// holds a reference for exactly that long; `http_shut` leaves the list before
// anything else, so a connection on its way out is off it first. Taking one
// here instead would mean `held_leave` could be the drop that frees the
// connection, in the middle of the call that is using it.
static void held_join(TsHttp *c) {
  if (c->held) return;
  c->held = 1;
  c->held_next = held_head;
  held_head = c;
}

static void held_leave(TsHttp *c) {
  if (!c->held) return;
  TsHttp **at = &held_head;
  while (*at && *at != c) at = &(*at)->held_next;
  if (*at) *at = c->held_next;
  c->held = 0;
  c->held_next = NULL;
}

// Everything the cork buffer holds, moved onto the connection rather than
// sent. What the two buffers are for is different: the shared one belongs to
// whichever connection is being served this turn, and this one to a connection
// across turns.
static int cork_hold(TsHttp *c) {
  size_t len = cork_used;
  cork_used = 0;
  if (!len) return 1;
  size_t have = c->pending_len - c->pending_off;
  if (c->pending_cap < have + len) {
    size_t cap = have + len;
    char *p = realloc(c->pending, cap);
    if (!p) return 0;
    c->pending = p;
    c->pending_cap = cap;
  }
  if (c->pending_off) memmove(c->pending, c->pending + c->pending_off, have);
  memcpy(c->pending + have, shared_cork, len);
  c->pending_off = 0;
  c->pending_len = have + len;
  return 1;
}

// What a turn does with the answers it produced.
//
// A batch answered without parking renders every response into the cork buffer
// and sends them in one syscall, which is most of the distance between this
// server and node's. A batch whose handlers park answers one response per turn
// and was therefore one `send` per response: at sixteen deep that is sixteen
// times the syscalls for the same work, and it was over half of what this
// server spent on a body.
//
// So an answer waits when more of the same batch is still out, and goes when
// nothing more is. The waiting is bounded by the loop rather than by hope:
// `tsi_http_flush_held` runs before the loop sleeps, so a handler that turns
// out to be slow costs the answers ahead of it nothing more than the turn they
// were already going to wait.
static int settle_output(TsHttp *c) {
  if (!cork_hold(c)) return 0;
  size_t held = c->pending_len - c->pending_off;
  if (!held) {
    held_leave(c);
    return 1;
  }
  if (c->waiting && !c->closing && held < CORK_LEN) {
    held_join(c);
    return 1;
  }
  held_leave(c);
  return flush_span(c, "", 0);
}

void tsi_http_flush_held(void) {
  while (held_head) {
    TsHttp *c = held_head;
    held_head = c->held_next;
    c->held = 0;
    c->held_next = NULL;
    if (c->fd >= 0 && !flush_span(c, "", 0)) http_shut(c);
  }
}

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

static const char *status_text(int32_t code) {
  const char *known = tsi_status_text(code);
  // The status line needs a word even where node has no phrase, and node's own
  // server writes this one.
  return known[0] ? known : "Unknown";
}

static void cork_put(const char *p, size_t n) {
  memcpy(shared_cork + cork_used, p, n);
  cork_used += n;
}

#define CORK_LIT(s) cork_put((s), sizeof(s) - 1)

// One response into the cork buffer. Answers zero when it would not fit, which
// the caller turns into a flush and a retry.
static int render(TsHttp *c, TsMessage *res, int keep_alive) {
  const char *body = "";
  size_t body_len = 0;
  // A body that is a stream has no length to declare, so it goes out chunked
  // and a chunk at a time. That is the only body this does not write here.
  int streamed = !res->body && !res->raw && res->stream;
  // A `ServerResponse` whose body was written a piece at a time is already
  // framed: the chunk headers went into the buffer as each `write` made one.
  int pre_chunked = res->srv && res->srv->chunked;
  if (res->body) {
    body = ts_str_flatten(res->body);
    body_len = (size_t)res->body->len;
  } else if (res->raw) {
    body = res->raw;
    body_len = (size_t)res->raw_len;
  }
  size_t custom = 0;
  TsHeaders *h = res->headers;
  if (h) {
    for (int32_t i = 0; i < h->n; i++) {
      custom += (size_t)h->rows[i].name_len + (size_t)h->rows[i].value_len + 4;
    }
  }
  // The status line, the date, the connection pair and a length or an
  // encoding, plus what the handler set. The body is decided separately below,
  // because it is the one part with no bound: a page is routinely larger than
  // this whole buffer and copying it through would answer 500 to anything over
  // sixteen kilobytes, which is what this used to do.
  //
  // The status line carries a reason a program may have set, so the bound
  // counts it rather than assuming the longest one this file knows.
  size_t reason = res->status_text ? strlen(res->status_text) : 40;
  size_t head = 112 + reason + date_len + custom;
  if (!cork_room(head)) {
    if (!flush(c)) return -1;
    // Only a response whose own headers do not fit in the buffer reaches here,
    // which is a program that built something pathological rather than a size
    // this has to cope with.
    if (!cork_room(head)) return 0;
  }
  CORK_LIT("HTTP/1.1 ");
  cork_used += put_uint(shared_cork + cork_used, (uint64_t)res->status);
  shared_cork[cork_used++] = ' ';
  // The reason a program set, where it set one, and the status's own
  // otherwise. `res.statusMessage = "..."` is observable on the status line
  // and nowhere else.
  const char *text =
      res->status_text ? res->status_text : status_text(res->status);
  cork_put(text, strlen(text));
  CORK_LIT("\r\n");
  // The order and the capitalisation are node's, which is not the order they
  // were written in here before: node puts what the handler set first, in the
  // order it set them, and then the four it decides itself, and it writes
  // `date` folded and the other three capitalised. All of that is visible to
  // anything reading the bytes, which is what `tests/extensions/`
  // compares, and none of it was.
  if (h) {
    for (int32_t i = 0; i < h->n; i++) {
      cork_put(h->rows[i].name, (size_t)h->rows[i].name_len);
      CORK_LIT(": ");
      cork_put(h->rows[i].value, (size_t)h->rows[i].value_len);
      CORK_LIT("\r\n");
    }
  }
  cork_put(date_line, date_len);
  if (keep_alive) {
    CORK_LIT("Connection: keep-alive\r\nKeep-Alive: timeout=5\r\n");
  } else {
    CORK_LIT("Connection: close\r\n");
  }
  // The three statuses that carry no body carry no framing either: node sends
  // neither a length nor an encoding for them, and a `Content-Length: 0` on a
  // 204 is a field the standard says must not be there.
  int no_body = res->status == 204 || res->status == 304 ||
                (res->status >= 100 && res->status < 200);
  if (no_body) {
    /* nothing */
  } else if (streamed || pre_chunked) {
    CORK_LIT("Transfer-Encoding: chunked\r\n");
  } else if (!h || headers_find(h, "content-length", 14) < 0) {
    CORK_LIT("Content-Length: ");
    cork_used += put_uint(shared_cork + cork_used, body_len);
    CORK_LIT("\r\n");
  }
  CORK_LIT("\r\n");
  if (streamed) {
    // The head is said and the rest of it follows from the stream. Taking a
    // reference here is what keeps the stream alive after the handler's
    // response is dropped, which happens as soon as this returns.
    ts_stream_dup(res->stream);
    c->out = res->stream;
    c->out_keep = keep_alive;
    return 1;
  }
  if (!body_len) return 1;
  // A body that fits rides out with the head, and with the responses either
  // side of it, which is the whole point of the buffer. One that does not is
  // sent on its own: the head goes first so the order is right, and the body
  // is handed to the socket where it lies rather than copied through anything.
  if (cork_room(body_len)) {
    cork_put(body, body_len);
    return 1;
  }
  if (!flush(c)) return -1;
  return flush_span(c, body, body_len) ? 1 : -1;
}

// What a server that exists only to be upgraded says to a plain request.
//
// `ws` installs a request handler answering this on the server it creates for
// `{ port }`, so a browser pointed at the port gets a sentence rather than an
// empty 500. The body is `http.STATUS_CODES[426]`, which is the phrase this
// file already has.
static void send_upgrade_required(TsHttp *c) {
  static const char body[] = "Upgrade Required";
  if (cork_used) flush(c);
  refresh_date();
  CORK_LIT("HTTP/1.1 426 Upgrade Required\r\n");
  cork_put(date_line, date_len);
  CORK_LIT("content-type: text/plain\r\ncontent-length: 16\r\n"
           "connection: close\r\n\r\n");
  cork_put(body, sizeof body - 1);
  c->closing = 1;
  flush(c);
}

// The last thing this connection says. Whatever the batch had already rendered
// goes out first: a malformed request after three good ones does not cancel
// their answers, it follows them.
static void send_error(TsHttp *c, int32_t status) {
  if (cork_used) flush(c);
  refresh_date();
  const char *text = status_text(status);
  CORK_LIT("HTTP/1.1 ");
  cork_used += put_uint(shared_cork + cork_used, (uint64_t)status);
  shared_cork[cork_used++] = ' ';
  cork_put(text, strlen(text));
  CORK_LIT("\r\n");
  cork_put(date_line, date_len);
  CORK_LIT("content-length: 0\r\nconnection: close\r\n\r\n");
  c->closing = 1;
  flush(c);
}

// ------------------------------------------------- a response still going out
//
// A body that is a stream is written a chunk at a time, and the pull is
// `tsi_promise_continue`: the same continuation an async handler parks on,
// which is what the plan meant by a stream's pull being something the runtime
// already had. Nothing here holds more of the body than one chunk, which is
// the whole point of answering with a stream rather than with the answer.
//
// Backpressure works in both directions through one rule: the next chunk is
// asked for only once the socket has taken the last one. A client that reads
// slowly therefore slows the stream down rather than filling this process
// with what it has not read.

typedef struct {
  TsHttp *conn;
  TsPromise *promise;
} OutPull;

// What `drain` did with the buffer it was given, and the parse loop itself,
// which a finished response carries on into: what arrived while it was going
// out was kept and not parsed.
enum { DRAIN_MORE = 0, DRAIN_DONE = 1, DRAIN_PARKED = 2 };
static int drain(TsHttp *c, char *base, size_t off, size_t have, int in_partial);

static void out_pump(TsHttp *c);

static void out_pull_drop(void *p) {
  OutPull *w = p;
  ts_promise_drop(w->promise);
  ts_http_drop(w->conn);
  free(w);
}

// The end of a streamed body, and whatever the connection does next.
static void out_finish(TsHttp *c) {
  ts_stream_drop(c->out);
  c->out = NULL;
  if (!c->out_keep) c->closing = 1;
  if (!settle_output(c)) {
    http_shut(c);
    return;
  }
  if (c->closing && c->pending_len == c->pending_off) {
    http_shut(c);
    return;
  }
  // Whatever arrived while this was going out, which nothing was allowed to
  // parse until the answer before it had been said in full.
  size_t start = c->partial_off;
  size_t end = c->partial_len;
  if (end > start) {
    c->partial_off = 0;
    c->partial_len = 0;
    cork_used = 0;
    if (drain(c, c->partial, start, end, 1) == DRAIN_MORE && c->fd >= 0) {
      conn_rearm(c);
    }
    return;
  }
  conn_rearm(c);
}

static void out_chunk(void *ctx) {
  OutPull *w = ctx;
  TsHttp *c = w->conn;
  c->out_pulling = 0;
  if (c->fd < 0 || !c->out) return;
  cork_used = 0;
  // The state and not whether it settled: the second is 0 or 1, so this was
  // never true and a body stream that failed part way was written out as one
  // that ended, terminating chunk and all.
  if (tsi_promise_state(w->promise) == 2) {
    // The stream failed part way. The head has gone and the length was never
    // declared, so there is no status left to change: ending the connection
    // without the terminating chunk is what tells the client the body it was
    // reading is not all there, and it is what every server does here.
    http_shut(c);
    return;
  }
  if (ts_stream_read_done(w->promise)) {
    CORK_LIT("0\r\n\r\n");
    out_finish(c);
    return;
  }
  uint64_t bits = ts_promise_take_value(w->promise);
  TsArray *a = NULL;
  memcpy(&a, &bits, sizeof a);
  if (!a) {
    http_shut(c);
    return;
  }
  // `<size in hex>\r\n<bytes>\r\n`, which is the framing a length nobody knew
  // in advance needs.
  char head[24];
  size_t hn = 0;
  uint64_t v = (uint64_t)a->len;
  char digits[16];
  size_t dn = 0;
  do {
    digits[dn++] = "0123456789abcdef"[v & 15];
    v >>= 4;
  } while (v);
  while (dn) head[hn++] = digits[--dn];
  head[hn++] = '\r';
  head[hn++] = '\n';
  cork_put(head, hn);
  if (cork_room((size_t)a->len + 2)) {
    cork_put(a->data, (size_t)a->len);
    CORK_LIT("\r\n");
    ts_array_drop(a);
    if (!settle_output(c)) {
      http_shut(c);
      return;
    }
  } else {
    // Larger than the buffer, so it goes on its own rather than through it,
    // which is the same answer a large string body already gets.
    int ok = flush(c) && flush_span(c, a->data, (size_t)a->len);
    ts_array_drop(a);
    if (!ok) {
      http_shut(c);
      return;
    }
    cork_used = 0;
    CORK_LIT("\r\n");
    if (!settle_output(c)) {
      http_shut(c);
      return;
    }
  }
  out_pump(c);
}

static void out_pump(TsHttp *c) {
  if (!c->out || c->out_pulling || c->fd < 0) return;
  // Not while the socket is behind. The next chunk is asked for once the last
  // one has gone, so a client that reads slowly slows the stream rather than
  // filling this process with what it has not read.
  if (c->pending_len > c->pending_off) {
    conn_rearm(c);
    return;
  }
  OutPull *w = calloc(1, sizeof *w);
  if (!w) {
    http_shut(c);
    return;
  }
  TsPromise *p = ts_stream_read(c->out);
  ts_http_dup(c);
  w->conn = c;
  w->promise = p;
  c->out_pulling = 1;
  tsi_promise_continue(p, out_chunk, w, out_pull_drop);
}

// -------------------------------------------------------------- the parse

// The handler, and the request it is handed. The request borrows the read
// buffer, so nothing here may read again until the handler has returned.
// Answers whatever the handler answered, which is a `Response` or a promise of
// one: `Awaitable<Response>` in `crates/tsllvm/src/api/http.rs` is what accepts both, and the
// kind word in the first eight bytes is what tells them apart here. Nothing had
// to be passed alongside to say which.
// The handler, in whichever of the two shapes this server has.
//
// `serve` answers a `Response` or a promise of one. `createServer` is handed a
// response to fill in and finishes it later, so what it answers is the promise
// that finishing settles: from here down the two are the same path, which is
// what makes this an adapter rather than a second server.
static void *call_handler(TsHttp *c, TsMessage *req) {
  TsHttp *s = c->server;
  if (s->on_request) {
    TsMessage *res = msg_new();
    SrvRes *r = srv_of(res);
    r->done = ts_promise_new_of(s->msg_ops);
    // One for the promise this answers with, one for the listener's argument.
    ts_promise_dup(r->done);
    TsPromise *answer = r->done;
    ts_msg_dup(req);
    void *args[2] = { req, res };
    tsi_emit(&s->on_request, args, 2);
    // After the listener has returned and not during it, which is the whole of
    // what an event surface promises: a handler registers for the body on the
    // line after it was handed the request, and a body delivered inside the
    // emit would arrive before anything had asked for it.
    msg_deliver_body(req);
    ts_msg_drop(req);
    ts_msg_drop(res);
    return answer;
  }
  const TsClosureRef *h = s->handler;
  if (!h) return NULL;
  void *(*f)(void *, void *, int64_t) = (void *(*)(void *, void *, int64_t))h->code;
  return f(h->env, req, 1);
}

// What a connection holds while it waits for a handler's promise. It keeps the
// connection up, because the poller has let go of it: the interest is empty
// while nothing can be read, so this reference is the only one left.
typedef struct {
  TsHttp *conn;
  TsPromise *promise;
  int keep_alive;
} Pending;

// Defined below, with the rest of the parse loop it carries on from.
static void handler_settled(void *ctx);

static void pending_drop(void *p) {
  Pending *w = p;
  ts_promise_drop(w->promise);
  ts_http_drop(w->conn);
  free(w);
}

// The declared framing of a request's body, and how long it is when the
// request said so in as many words.
//
// Everything refused here is refused because the two ends would otherwise
// disagree about where this request stops and the next one starts, which is
// what request smuggling is. Node destroys the socket without a word for every
// one of them; this answers 400 first, for the same reason `serve` answers a
// malformed request at all.
enum { FRAME_NONE = 0, FRAME_LENGTH = 1, FRAME_CHUNKED = 2, FRAME_BAD = 3 };

// The four fields every request is asked about, found in one walk over the
// rows. Four searches is four times the work on the path every request takes,
// and the length switch means a header that is none of them costs one integer
// comparison. `content_length_again` is a field rather than a flag because a
// second one of those is what has to be refused.
typedef struct {
  int32_t connection;
  int32_t te;
  int32_t cl;
  int32_t cl_again;
  int32_t expect;
} Framing;

static void framing_of(TsHeaders *h, Framing *f) {
  f->connection = -1;
  f->te = -1;
  f->cl = -1;
  f->cl_again = -1;
  f->expect = -1;
  for (int32_t i = 0; i < h->n; i++) {
    const HeaderRow *r = &h->rows[i];
    switch (r->name_len) {
      case 6:
        if (f->expect < 0 && name_is(r, "expect", 6)) f->expect = i;
        break;
      case 10:
        if (f->connection < 0 && name_is(r, "connection", 10)) f->connection = i;
        break;
      case 14:
        if (name_is(r, "content-length", 14)) {
          if (f->cl < 0) f->cl = i;
          else if (f->cl_again < 0) f->cl_again = i;
        }
        break;
      case 17:
        if (f->te < 0 && name_is(r, "transfer-encoding", 17)) f->te = i;
        break;
      default:
        break;
    }
  }
}

static int32_t body_frame(TsHeaders *h, const Framing *f, int64_t *len) {
  *len = 0;
  if (f->te >= 0) {
    // Both framings at once is the smuggling shape itself: one end reads the
    // length and the other reads the chunks, and they land on different
    // request boundaries. So is a transfer coding that is not chunked, because
    // then nothing says where the body ends.
    if (f->cl >= 0) return FRAME_BAD;
    if (!fold_eq(h->rows[f->te].value, h->rows[f->te].value_len, "chunked", 7))
      return FRAME_BAD;
    return FRAME_CHUNKED;
  }
  if (f->cl < 0) return FRAME_NONE;
  // A second `content-length` is refused whatever it says. RFC 9112 requires
  // it when the two disagree, and node refuses it even when they agree, which
  // is the safer reading of a field a proxy may have joined.
  if (f->cl_again >= 0) return FRAME_BAD;
  const HeaderRow *r = &h->rows[f->cl];
  if (r->value_len < 1 || r->value_len > 18) return FRAME_BAD;
  int64_t n = 0;
  for (int32_t i = 0; i < r->value_len; i++) {
    char ch = r->value[i];
    if (ch < '0' || ch > '9') return FRAME_BAD;
    n = n * 10 + (ch - '0');
  }
  *len = n;
  return n > 0 ? FRAME_LENGTH : FRAME_NONE;
}

// Room for a body that is on its way.
static int body_reserve(TsHttp *c, size_t want) {
  if (c->body_cap >= want) return 1;
  char *b = realloc(c->body_buf, want);
  if (!b) {
    send_error(c, 500);
    return 0;
  }
  c->body_buf = b;
  c->body_cap = want;
  return 1;
}

// More of a body. Answers zero when the cap has been reached, having said so.
static int body_append(TsHttp *c, const char *p, size_t n) {
  if (!n) return 1;
  if (c->body_len + n > MAX_BODY_BYTES) {
    send_error(c, 413);
    return 0;
  }
  if (c->body_cap < c->body_len + n) {
    // Doubling from what has actually arrived rather than reserving what was
    // declared. A client may declare the whole cap and then send one byte, and
    // asking for the declared length up front would let it hold sixteen
    // megabytes for the price of a request line. The clamp is what keeps an
    // honest upload from overshooting its own length.
    size_t cap = c->body_cap ? c->body_cap : 4096;
    while (cap < c->body_len + n) cap *= 2;
    if (c->body_want > 0 && cap > (size_t)c->body_want) cap = (size_t)c->body_want;
    if (!body_reserve(c, cap)) return 0;
  }
  memcpy(c->body_buf + c->body_len, p, n);
  c->body_len += n;
  return 1;
}

// A buffer that grew for one large body, given back rather than kept for the
// life of the connection. The request may still be pointing into it, and only
// when it is not its own copy: a handler that kept the request was detached
// before this, which is what made that copy.
static void body_release(TsHttp *c) {
  if (c->body_cap <= BODY_KEEP) return;
  if (c->req && c->req->raw == c->body_buf) {
    c->req->raw = NULL;
    c->req->raw_len = 0;
  }
  free(c->body_buf);
  c->body_buf = NULL;
  c->body_cap = 0;
  c->body_len = 0;
}

// The request object handed to the handler, kept across requests on this
// connection and reused when the handler gave the last one back, which a count
// of one says. A handler that kept the last one gets a fresh object rather
// than having its own overwritten.
static TsMessage *take_req(TsHttp *c) {
  // The last request's body buffer, given back now rather than held for the
  // life of the connection. Nothing points into it any more: a request that
  // was kept had it copied when it completed.
  body_release(c);
  c->body_len = 0;
  TsMessage *req = c->req;
  if (!req || req->rc != 1) {
    if (req) ts_msg_drop(req);
    req = msg_new();
    c->req = req;
    return req;
  }
  if (req->owned) {
    free((void *)(uintptr_t)req->method);
    free((void *)(uintptr_t)req->url);
    req->owned = 0;
  }
  if (req->raw_owned) free((void *)(uintptr_t)req->raw);
  req->raw = NULL;
  req->raw_len = 0;
  req->raw_owned = 0;
  req->body_used = 0;
  if (req->stream) {
    tsi_stream_detach(req->stream);
    ts_stream_drop(req->stream);
    req->stream = NULL;
  }
  if (req->headers && req->headers->rc == 1) {
    headers_clear(req->headers);
    req->headers->owned = 0;
  } else if (req->headers) {
    ts_headers_drop(req->headers);
    req->headers = NULL;
  }
  if (req->body) {
    ts_str_drop(req->body);
    req->body = NULL;
  }
  return req;
}

// The handler, and everything that has to happen either side of the call. The
// request borrows the read buffer, so nothing may read again until this has
// returned.
//
// Answers zero when the connection is finished with, in which case whatever
// had to be said has been, and sets `parked` when the handler answered a
// promise rather than a response.
static int dispatch(TsHttp *c, TsMessage *req, int keep, int *parked) {
  ts_msg_dup(req);
  void *answer = call_handler(c, req);
  // A handler that kept the request gets a copy of the bytes, because the next
  // read is about to overwrite the ones it is pointing at. A handler that
  // answered a promise has kept it whether it meant to or not: the request
  // outlives this turn now, so the same copy is what makes it safe to read.
  int is_promise =
      answer && ((const TsCounted *)answer)->kind == TS_OBJ_PROMISE;
  if (req->rc > 1 || is_promise) msg_detach(req);
  ts_msg_drop(req);

  if (!answer) {
    // A server that exists only to be upgraded says so; one that was given no
    // handler at all is a program error and stays a 500.
    if (c->server && c->server->upgrade_only) send_upgrade_required(c);
    else send_error(c, 500);
    return 0;
  }
  if (is_promise) {
    // Nothing more is parsed or read until this settles. The caller keeps what
    // was queued behind it.
    Pending *w = calloc(1, sizeof *w);
    if (!w) {
      ts_promise_drop(answer);
      send_error(c, 500);
      return 0;
    }
    ts_http_dup(c);
    w->conn = c;
    w->promise = answer;
    w->keep_alive = keep;
    c->waiting = 1;
    *parked = 1;
    tsi_promise_continue(answer, handler_settled, w, pending_drop);
    return 1;
  }
  int ok = render(c, (TsMessage *)answer, keep);
  ts_msg_drop(answer);
  if (ok < 0) return 0;
  if (ok == 0) {
    send_error(c, 500);
    return 0;
  }
  return 1;
}

// Whether a header's value carries a token, comma-separated and folded, which
// is what `Connection: keep-alive, Upgrade` needs and a whole-value compare
// answers wrongly.
static int has_token(const HeaderRow *r, const char *want, size_t wn) {
  int32_t i = 0;
  while (i < r->value_len) {
    while (i < r->value_len && (r->value[i] == ' ' || r->value[i] == ',')) i++;
    int32_t start = i;
    while (i < r->value_len && r->value[i] != ',') i++;
    int32_t end = i;
    while (end > start && r->value[end - 1] == ' ') end--;
    if (fold_eq(r->value + start, end - start, want, wn)) return 1;
  }
  return 0;
}

// Every subprotocol a client offered, as the array a `handleProtocols` hook is
// handed. `ws` passes a `Set`; an array of strings is the same thing a program
// iterates and one allocation fewer, and the field's grammar forbids a repeat
// anyway.
static TsArray *upgrade_protocols(const HeaderRow *r) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  int32_t i = 0;
  while (i < r->value_len) {
    while (i < r->value_len && (r->value[i] == ' ' || r->value[i] == ',')) i++;
    int32_t start = i;
    while (i < r->value_len && r->value[i] != ',') i++;
    int32_t end = i;
    while (end > start && r->value[end - 1] == ' ') end--;
    if (end <= start) continue;
    TsString *one = str_of(r->value + start, (size_t)(end - start));
    void *slot = ts_array_push_slot(out);
    memcpy(slot, &one, sizeof one);
  }
  return out;
}

// `Upgrade: websocket`, and the four other things RFC 6455 requires of the
// request. A request that names the upgrade and gets any of them wrong is
// answered 400 rather than served as an ordinary request: it asked for
// something else and nothing here is going to give it.
//
// Answers 1 when the connection has been handed over or refused, in either
// case leaving nothing for the caller to do with it.
static int try_upgrade(TsHttp *c, TsMessage *req, char *buf, size_t len,
                       size_t used) {
  int32_t up = headers_find(req->headers, "upgrade", 7);
  if (up < 0 || !fold_eq(req->headers->rows[up].value,
                         req->headers->rows[up].value_len, "websocket", 9)) {
    return 0;
  }
  int32_t conn = headers_find(req->headers, "connection", 10);
  int32_t key = headers_find(req->headers, "sec-websocket-key", 17);
  int32_t ver = headers_find(req->headers, "sec-websocket-version", 21);
  int ok = conn >= 0 && has_token(&req->headers->rows[conn], "upgrade", 7)
           && key >= 0 && req->headers->rows[key].value_len > 0 && ver >= 0
           && fold_eq(req->headers->rows[ver].value,
                      req->headers->rows[ver].value_len, "13", 2)
           && req->method_len == 3 && fold_eq(req->method, 3, "get", 3);
  if (!ok) {
    send_error(c, 400);
    return 1;
  }
  // Which targets this server takes, which is `ws`'s `path` option. A request
  // for another one is answered 400 before anything is handed over, so a
  // target nothing serves costs the parse and no socket at all.
  if (c->server->up_hooks && c->server->up_hooks->accepts
      && !c->server->up_hooks->accepts(c->server->up_owner, req->url,
                                       (size_t)req->url_len, req)) {
    send_error(c, 400);
    return 1;
  }

  int32_t proto = headers_find(req->headers, "sec-websocket-protocol", 22);
  const char *pname = NULL;
  size_t pn = 0;
  char pbuf[256];
  if (proto >= 0) {
    // The first the client offered, which is the rule without a hook and is
    // what `ws` does. `handleProtocols` is the hook, and it is handed every
    // one they offered rather than only the first: a server that speaks the
    // second of three has no other way to say so.
    const HeaderRow *r = &req->headers->rows[proto];
    int32_t i = 0;
    while (i < r->value_len && (r->value[i] == ' ' || r->value[i] == ',')) i++;
    int32_t start = i;
    while (i < r->value_len && r->value[i] != ',') i++;
    int32_t end = i;
    while (end > start && r->value[end - 1] == ' ') end--;
    if (end > start) {
      pname = r->value + start;
      pn = (size_t)(end - start);
    }
    if (c->server->up_hooks && c->server->up_hooks->protocol) {
      TsArray *offered = upgrade_protocols(r);
      size_t chosen = 0;
      c->server->up_hooks->protocol(c->server->up_owner, offered, req, pbuf,
                                    sizeof pbuf, &chosen);
      ts_array_drop(offered);
      // The empty string is what `handleProtocols` returning `false` means: no
      // `Sec-WebSocket-Protocol` field at all rather than an empty one.
      pname = chosen ? pbuf : NULL;
      pn = chosen;
    }
  }

  // What the two ends agree to speak on top of the framing, which today is
  // `permessage-deflate` or nothing. The offer is borrowed out of the read
  // buffer, so this happens before `msg_detach` hands that buffer over.
  char ebuf[256];
  const char *ename = NULL;
  size_t en = 0;
  int32_t ext = headers_find(req->headers, "sec-websocket-extensions", 24);
  if (ext >= 0 && c->server->up_hooks && c->server->up_hooks->extensions) {
    const HeaderRow *r = &req->headers->rows[ext];
    size_t chosen = 0;
    c->server->up_hooks->extensions(c->server->up_owner, r->value,
                                    (size_t)r->value_len, ebuf, sizeof ebuf,
                                    &chosen);
    if (chosen) {
      ename = ebuf;
      en = chosen;
    }
  }

  // The headers and the target are borrowed out of the read buffer, which is
  // about to belong to somebody else.
  msg_detach(req);

  void *ws = tsi_ws_adopt(c->fd, c->tls, c->tls_ops,
                          req->headers->rows[key].value,
                          (size_t)req->headers->rows[key].value_len, pname, pn,
                          ename, en, buf + used, len - used);

  // The connection is finished with and must not close what it handed over.
  // Deregistering first is what keeps the poller from holding a tag whose
  // owner is about to stop caring; clearing the descriptor and the record
  // layer is what stops `http_shut` closing and freeing them under the socket
  // that now owns both.
  //
  // The reference is taken across all of it because releasing the poller's
  // may be the last one: everything below reads this connection, and the
  // caller is still going to look at what this answered.
  ts_http_dup(c);
  if (c->interest) {
    tsi_loop_watch(c->fd, c->interest, 0, c);
    c->interest = 0;
    ts_http_drop(c);
  }
  c->fd = -1;
  c->tls = NULL;
  c->tls_ops = NULL;
  c->closing = 1;

  ts_msg_dup(req);
  if (c->server->up_hooks) {
    // `(socket, request)`, which is the order `ws` hands a `connection`
    // listener and the reverse of the one `upgrade` uses. `runtime/ws.c` puts
    // the socket in its set before it calls anything, so `wss.clients` holds
    // this connection while the listener is running.
    c->server->up_hooks->upgraded(c->server->up_owner, req, ws);
  } else {
    void *args[2];
    args[0] = req;
    args[1] = ws;
    tsi_emit(&c->server->on_upgrade, args, 2);
  }
  ts_msg_drop(req);
  // After the listener, so that a listener registered on the line after
  // `upgrade` is already there when the first frame is parsed.
  tsi_ws_start(ws);
  ts_ws_drop(ws);
  http_shut(c);
  ts_http_drop(c);
  return 1;
}

// Answers how many bytes were consumed, zero when the request's headers are
// incomplete, and -1 when the connection is finished with. `parked` is set
// when the handler answered a promise rather than a response, and everything
// after this request then waits for it; `c->collecting` is set when the
// headers arrived and the body did not, and everything after this read then
// waits for the rest of the body.
static int serve_one(TsHttp *c, char *buf, size_t len, int *keep_alive,
                     int *parked) {
  const char *method;
  const char *path;
  size_t method_len;
  size_t path_len;
  int minor;
  struct phr_header rows[MAX_HEADERS];
  size_t nrows = MAX_HEADERS;
  int used = phr_parse_request(buf, len, &method, &method_len, &path, &path_len,
                               &minor, rows, &nrows, 0);
  if (used == -2) return 0;
  // Malformed, or more header fields than there is room for. Node answers 400
  // and closes, and a connection left open with nothing said on it is the one
  // thing worse than either: the client waits for a reply that is never coming
  // and the descriptor stays registered until it gives up.
  if (used < 0) {
    send_error(c, 400);
    return -1;
  }

  TsMessage *req = take_req(c);
  req->http_minor = minor;
  req->method = method;
  req->method_len = (int32_t)method_len;
  req->url = path;
  req->url_len = (int32_t)path_len;
  if (!req->headers) req->headers = headers_new(0);
  for (size_t i = 0; i < nrows; i++) {
    headers_borrow(req->headers, rows[i].name, rows[i].name_len, rows[i].value,
                   rows[i].value_len);
  }

  // A request that stops being one, which is the only shape in this file where
  // the connection outlives the parser. Everything the upgrade needs is in the
  // headers that were just read, and what it takes away is the descriptor, the
  // record layer and the bytes after this request.
  if (c->server && (c->server->on_upgrade || c->server->up_hooks)
      && try_upgrade(c, req, buf, len, (size_t)used)) {
    return -1;
  }

  Framing f;
  framing_of(req->headers, &f);

  // HTTP/1.1 keeps the connection unless it is told not to; 1.0 is the other
  // way round. Nothing else in this file decides it.
  int keep = minor >= 1;
  if (f.connection >= 0) {
    const HeaderRow *r = &req->headers->rows[f.connection];
    if (r->value_len == 5 && (r->value[0] | 32) == 'c') keep = 0;
    else if (r->value_len == 10 && (r->value[0] | 32) == 'k') keep = 1;
  }
  *keep_alive = keep;
  c->keep_pending = keep;

  int64_t want = 0;
  int32_t frame = body_frame(req->headers, &f, &want);
  if (frame == FRAME_BAD) {
    send_error(c, 400);
    return -1;
  }
  // Refused on what it declared rather than after reading it: a client that
  // asks to send a gigabyte is told no before the gigabyte arrives.
  if (frame == FRAME_LENGTH && want > MAX_BODY_BYTES) {
    send_error(c, 413);
    return -1;
  }
  // `Expect`, answered before the body is waited for rather than after. A
  // client that sent this is entitled to wait for permission, and one that is
  // never given it waits until it gives up. Node sends the 100 whether or not
  // the body has already arrived, and answers 417 to an expectation it does
  // not know, which is what these two lines are.
  if (f.expect >= 0) {
    const HeaderRow *r = &req->headers->rows[f.expect];
    if (!fold_eq(r->value, r->value_len, "100-continue", 12)) {
      send_error(c, 417);
      return -1;
    }
    if (!cork_room(24) && !flush(c)) return -1;
    CORK_LIT("HTTP/1.1 100 Continue\r\n\r\n");
    if (!flush(c)) {
      http_shut(c);
      return -1;
    }
  }

  size_t after = len - (size_t)used;
  if (frame == FRAME_LENGTH) {
    // The whole body is already here, which is every request a client sent in
    // one go. It is borrowed where it lies and copied only if the handler
    // keeps the request, exactly as the method and the target are.
    if ((int64_t)after >= want) {
      req->raw = buf + used;
      req->raw_len = want;
      if (!dispatch(c, req, keep, parked)) return -1;
      return used + (int)want;
    }
    // The rest of it is on its way, so the handler runs now and the body
    // follows it. That is what makes `req.body` a stream: a handler that waits
    // for the whole body before it starts is a handler that cannot process one
    // as it arrives, and it is the only difference between this branch and the
    // one above. The headers are copied out first because the read that brings
    // the rest is the read that overwrites them.
    msg_detach(req);
    c->body_len = 0;
    c->body_want = want;
    c->chunked = 0;
    c->collecting = 1;
    c->body_paused = 0;
    c->body_dropping = 0;
    c->sink = NULL;
    c->body_len_seen = after;
    tsi_msg_set_filler(req, c, &server_body_ops);
    if (!body_append(c, buf + used, after)) return -1;
    if (!dispatch(c, req, keep, parked)) return -1;
    return (int)len;
  }
  if (frame == FRAME_CHUNKED) {
    memset(&c->chunk, 0, sizeof c->chunk);
    size_t decoded = after;
    ssize_t left = phr_decode_chunked(&c->chunk, buf + used, &decoded);
    if (left == -1) {
      send_error(c, 400);
      return -1;
    }
    if (decoded > MAX_BODY_BYTES) {
      send_error(c, 413);
      return -1;
    }
    if (left >= 0) {
      // The decoder rewrote the chunk headers out of the buffer in place, so a
      // chunked body that arrived whole is borrowed where it lies exactly as a
      // declared one is.
      req->raw = buf + used;
      req->raw_len = (int64_t)decoded;
      if (!dispatch(c, req, keep, parked)) return -1;
      return used + (int)(after - (size_t)left);
    }
    msg_detach(req);
    c->body_len = 0;
    c->body_want = -1;
    c->chunked = 1;
    c->collecting = 1;
    c->body_paused = 0;
    c->body_dropping = 0;
    c->sink = NULL;
    c->body_len_seen = 0;
    tsi_msg_set_filler(req, c, &server_body_ops);
    if (!body_append(c, buf + used, decoded)) return -1;
    if (!dispatch(c, req, keep, parked)) return -1;
    return (int)len;
  }
  if (!dispatch(c, req, keep, parked)) return -1;
  return used;
}

// More of a body, to whichever of the three places this one is going: the
// stream a handler is reading, the buffer a `text()` is waiting on, or nowhere
// at all, which is a body whose consumer cancelled and which is still read
// past so that the next request is not parsed out of the middle of it.
static int body_take(TsHttp *c, const char *p, size_t n) {
  if (c->body_dropping) return 1;
  if (c->sink) return tsi_stream_push(c->sink, p, (int64_t)n);
  return body_append(c, p, n);
}

// The body is all here. Whoever was waiting for it is told, and the connection
// goes back to waiting for the next request or for the handler that is still
// out.
static void body_finished(TsHttp *c) {
  c->collecting = 0;
  TsMessage *req = c->req;
  if (c->sink) {
    tsi_stream_close(c->sink);
    c->sink = NULL;
  }
  if (req) {
    tsi_msg_set_filler(req, NULL, NULL);
    if (!req->raw && !c->body_dropping && !req->stream) {
      req->raw = c->body_buf;
      req->raw_len = (int64_t)c->body_len;
      // A handler already holding this request gets the bytes copied, for the
      // same reason its headers were: the buffer they are in is the
      // connection's and the next request on it reuses the buffer. The usual
      // detach happened before these bytes existed.
      if (req->rc > 1) msg_detach(req);
    }
  }
  // A `text()`, `bytes()`, `json()` or `arrayBuffer()` that asked before the
  // bytes were here.
  if (req) tsi_msg_body_settled(req);
  c->body_paused = 0;
  c->body_dropping = 0;
}

// More of a body that is still arriving. Answers how much of the span it
// consumed, or -1 when the connection is finished with. The handler ran when
// its headers did, so nothing here dispatches: this only feeds it.
static int resume_body(TsHttp *c, char *buf, size_t len, int *keep_alive,
                       int *parked) {
  (void)parked;
  *keep_alive = c->keep_pending;
  size_t consumed;
  if (c->chunked) {
    size_t decoded = len;
    ssize_t left = phr_decode_chunked(&c->chunk, buf, &decoded);
    if (left == -1) {
      send_error(c, 400);
      return -1;
    }
    if (!body_take(c, buf, decoded)) return -1;
    if (left < 0) return (int)len;
    consumed = len - (size_t)left;
  } else {
    size_t need = (size_t)c->body_want - c->body_len;
    size_t take = len < need ? len : need;
    if (!body_take(c, buf, take)) return -1;
    c->body_len_seen += take;
    if (c->body_len_seen < (size_t)c->body_want) return (int)len;
    consumed = take;
  }
  body_finished(c);
  return (int)consumed;
}

// Bytes read and not yet consumed, kept until there is somewhere to put them:
// the tail of a request split across two reads, or everything queued behind a
// handler that has not answered.
// `in_partial` says the span being parsed is already this buffer, which the
// caller knows and a pointer comparison only guesses at: two unrelated
// allocations may not be ordered against each other, and the version that
// tried left the copy below overlapping itself the moment the offsets it read
// had been reset.
static int keep_back(TsHttp *c, const char *base, size_t off, size_t end,
                     int in_partial) {
  size_t n = end - off;
  if (n > MAX_HEADER_BYTES && !c->waiting) {
    send_error(c, 431);
    return 0;
  }
  // Already in this buffer, which is what the rest of a batch is every time
  // after the first: the offset moves and the bytes do not. Copying them to
  // the front instead is what made a batch of sixteen cost sixteen copies of
  // its own tail.
  if (in_partial) {
    c->partial_off = off;
    c->partial_len = end;
    return 1;
  }
  // The padding the parser reads into rather than bounds-testing every byte,
  // which this buffer needs for the same reason the loop's does: a batch left
  // here is parsed where it lies.
  if (c->partial_cap < n + RECV_PAD) {
    char *p = realloc(c->partial, n + RECV_PAD);
    if (!p) {
      send_error(c, 500);
      return 0;
    }
    c->partial = p;
    c->partial_cap = n + RECV_PAD;
  }
  memcpy(c->partial, base + off, n);
  memset(c->partial + n, 0, RECV_PAD);
  c->partial_off = 0;
  c->partial_len = n;
  return 1;
}

// Answers as many requests as the span holds, in one `send`.
//
// It is separate from the read because a handler's promise settling has to
// carry on from exactly here, with whatever was queued behind it, and waiting
// for another read event to do that would wait for a client that has already
// said everything it had to say.
static int drain(TsHttp *c, char *base, size_t off, size_t have,
                 int in_partial) {
  refresh_date();
  int keep = 1;
  int parked = 0;
  while (off < have) {
    int used = c->collecting
                   ? resume_body(c, base + off, have - off, &keep, &parked)
                   : serve_one(c, base + off, have - off, &keep, &parked);
    if (used < 0) return DRAIN_DONE;
    if (used == 0) {
      if (!keep_back(c, base, off, have, in_partial)) return DRAIN_DONE;
      break;
    }
    off += (size_t)used;
    // The rest of the span went into a body that has not finished arriving, so
    // there is nothing left to parse and nothing to keep back.
    if (c->collecting) break;
    // A handler is out, or an answer is still being written. Everything after
    // that request waits, because the answers go out in the order they were
    // asked for and this buffer is the loop's rather than this connection's,
    // and whether the connection closes afterwards is that answer's to decide
    // rather than this loop's: the request that asked for the close has not
    // been answered yet.
    if (c->waiting || c->out) {
      if (!keep_back(c, base, off, have, in_partial)) return DRAIN_DONE;
      parked = 1;
      break;
    }
    if (!keep) {
      c->closing = 1;
      break;
    }
  }
  // Everything the batch produced, in one `send`. Sixteen pipelined requests
  // leave here as one syscall rather than sixteen, which is the whole reason
  // the buffer exists.
  if (!settle_output(c)) {
    http_shut(c);
    return DRAIN_DONE;
  }
  if (c->closing && c->pending_len == c->pending_off) {
    http_shut(c);
    return DRAIN_DONE;
  }
  // An answer whose body is a stream has only had its head said. The rest of
  // it is pulled a chunk at a time from here on.
  if (c->out) {
    out_pump(c);
    return DRAIN_PARKED;
  }
  return parked ? DRAIN_PARKED : DRAIN_MORE;
}

// The negotiation, before anything on this connection is read as a request.
// Answers zero where it has not finished, having said what it is waiting for.
static int conn_handshake(TsHttp *c) {
  if (!c->tls || c->tls_ready) return 1;
  const char *msg = NULL;
  int r = c->tls_ops->handshake(c->tls, &msg);
  if (r == TS_TLS_DONE) {
    c->tls_ready = 1;
    c->tls_want = 0;
    return 1;
  }
  if (r == TS_TLS_FAILED) {
    // A client this server cannot negotiate with gets nothing: there is no
    // session to write a status line into, and node closes the connection too.
    http_shut(c);
    return 0;
  }
  c->tls_want = r == TS_TLS_WANT_WRITE ? TS_POLL_WRITE : TS_POLL_READ;
  conn_rearm(c);
  return 0;
}

static void conn_readable(TsHttp *c) {
  if (!conn_handshake(c)) return;
  for (;;) {
    size_t pre = c->partial_len - c->partial_off;
    if (pre >= MAX_HEADER_BYTES) {
      send_error(c, 431);
      return;
    }
    if (pre) memcpy(shared_recv, c->partial + c->partial_off, pre);
    ssize_t got;
    if (c->tls) {
      int64_t n = 0;
      const char *msg = NULL;
      int r = c->tls_ops->read(c->tls, shared_recv + pre, (int64_t)(RECV_LEN - pre),
                               &n, &msg);
      if (r == TS_TLS_FAILED) {
        http_shut(c);
        return;
      }
      if (r != TS_TLS_DONE) {
        c->tls_want = r == TS_TLS_WANT_WRITE ? TS_POLL_WRITE : TS_POLL_READ;
        conn_rearm(c);
        return;
      }
      c->tls_want = 0;
      got = (ssize_t)n;
    } else {
      got = recv(c->fd, shared_recv + pre, RECV_LEN - pre, 0);
    }
    if (got < 0 && errno == EINTR) continue;
    if (got < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return;
    if (got <= 0) {
      http_shut(c);
      return;
    }
    size_t have = pre + (size_t)got;
    // The padding the parser reads into rather than bounds-testing every byte.
    memset(shared_recv + have, 0, RECV_PAD);
    c->partial_len = 0;
    c->partial_off = 0;
    cork_used = 0;
    if (drain(c, shared_recv, 0, have, 0) != DRAIN_MORE) return;
    conn_rearm(c);
    // A short read means the socket is drained; anything else and there may be
    // more waiting.
    if ((size_t)got < RECV_LEN - pre) return;
  }
}

// The handler answered. Its response goes out, and then whatever was queued
// behind it is parsed here rather than on the next read: the client may have
// sent everything it is going to send.
static void handler_settled(void *ctx) {
  Pending *w = ctx;
  TsHttp *c = w->conn;
  c->waiting = 0;
  if (c->fd < 0) return;
  cork_used = 0;
  refresh_date();
  // The state and not whether it settled, which is 0 or 1. This one answered
  // 500 anyway, a rejected promise holding no value to read back, but by
  // accident rather than because the test was right.
  if (tsi_promise_state(w->promise) == 2) {
    // A handler that rejected is a 500, and the promise still owns the reason:
    // `tsi_promise_continue` marked it taken, so it is not also reported as a
    // rejection nobody looked at.
    send_error(c, 500);
    return;
  }
  uint64_t bits = ts_promise_take_value(w->promise);
  TsMessage *res = NULL;
  memcpy(&res, &bits, sizeof res);
  if (!res) {
    send_error(c, 500);
    return;
  }
  int ok = render(c, res, w->keep_alive);
  ts_msg_drop(res);
  if (ok <= 0) {
    if (ok == 0) send_error(c, 500);
    return;
  }
  // An answer whose body is a stream: its head has gone and the rest follows
  // from the stream, and nothing queued behind it may be parsed until it has.
  //
  // The close waits for the end of that body rather than being decided here,
  // which is not a detail: a handler answering the request's own body is still
  // reading it, and a connection marked closing stops reading, so deciding it
  // now is a server that waits for a body it has stopped listening for.
  // `out_finish` is where it lands, off `out_keep`.
  if (c->out) {
    if (!settle_output(c)) {
      http_shut(c);
      return;
    }
    out_pump(c);
    return;
  }
  if (!w->keep_alive) c->closing = 1;
  // What was queued behind it, if anything, and otherwise back to listening.
  //
  // Parsed where it lies: this is the buffer the tail of the batch is already
  // in, and copying it into the loop's to parse it there and then copying
  // what is left back again is the quadratic `partial_off` exists to remove.
  // The answer just rendered goes with it, because `drain` takes the cork
  // buffer as it finds it, so a request behind this one that answers without
  // parking leaves in the same `send`.
  size_t start = c->partial_off;
  size_t end = c->partial_len;
  if (end > start) {
    c->partial_off = 0;
    c->partial_len = 0;
    if (drain(c, c->partial, start, end, 1) == DRAIN_MORE && c->fd >= 0) {
      conn_rearm(c);
    }
    return;
  }
  if (!settle_output(c)) {
    http_shut(c);
    return;
  }
  if (c->closing && c->pending_len == c->pending_off) {
    http_shut(c);
    return;
  }
  conn_rearm(c);
}

static void conn_writable(TsHttp *c) {
  cork_used = 0;
  held_leave(c);
  if (!flush(c)) {
    http_shut(c);
    return;
  }
  if (c->closing && c->pending_len == c->pending_off) {
    http_shut(c);
    return;
  }
  // The socket has taken what it was behind on, so the stream may produce the
  // next chunk. This is the other half of the backpressure: a client that
  // reads slowly slows the stream rather than filling this process.
  if (c->out) out_pump(c);
}

static void listener_readable(TsHttp *s) {
  for (;;) {
    int fd = accept(s->fd, NULL, NULL);
    if (fd < 0) {
      if (errno == EINTR) continue;
      return;
    }
    tsi_socket_prepare(fd);
    TsHttp *c = http_new(fd, ROLE_CONN);
    if (s->tls) {
      c->tls = s->ctx_wrap(s->tls, fd, &c->tls_ops);
      if (!c->tls) {
        http_shut(c);
        ts_http_drop(c);
        continue;
      }
    }
    ts_http_dup(s);
    c->server = s;
    c->conn_next = s->conns;
    if (c->conn_next) c->conn_next->conn_at = &c->conn_next;
    s->conns = c;
    c->conn_at = &s->conns;
    // Registered for reading once, for the life of the connection. A server
    // always has somewhere to put the next request, so unlike a plain socket
    // there is nothing to disarm between two of them.
    if (!http_arm(c, TS_POLL_READ)) {
      http_shut(c);
    }
    ts_http_drop(c);
  }
}

void tsi_http_event(void *tag, int32_t what, int32_t err) {
  (void)err;
  TsHttp *h = tag;
  if (!h || h->fd < 0) return;
  if (!shared_ready()) return;
  if (h->role == ROLE_LISTEN) {
    if (what & TS_EV_READ) listener_readable(h);
    return;
  }
  if (what & TS_EV_WRITE) conn_writable(h);
  if (h->fd < 0) return;
  if (what & (TS_EV_READ | TS_EV_EOF)) conn_readable(h);
  else if (what & TS_EV_ERROR) http_shut(h);
}

// ----------------------------------------------------------------- serve

void tsi_http_listening(void *server, int fd, const char *address, int32_t port,
                        TsPromise *opened) {
  TsHttp *s = server;
  s->fd = fd;
  s->local_port = port;
  snprintf(s->local, sizeof s->local, "%s", address);
  if (!shared_ready() || !http_arm(s, TS_POLL_READ)) {
    http_shut(s);
    tsi_promise_settle_error(opened, "could not watch the listening socket");
    ts_http_drop(s);
    return;
  }
  if (s->node_shaped) {
    // Node reports the bind through the event and through the callback that
    // registered for it, not through a value. The promise settles so that
    // nothing is left waiting on it, and the reference the bind took is given
    // back here rather than travelling with it.
    tsi_promise_settle_ptr(opened, s);
    tsi_emit0(&s->on_listening);
    if (s->up_hooks && s->up_hooks->listening) s->up_hooks->listening(s->up_owner);
    return;
  }
  // The promise hands the server over; the reference `serve` took for the bind
  // is the one that travels.
  tsi_promise_settle_ptr(opened, s);
}

static TsPromise *serve_with(TsString *host, double port, void *handler,
                             void *context) {
  TsHttp *s = http_new(-1, ROLE_LISTEN);
  if (handler) {
    ts_obj_dup(handler);
    s->handler = handler;
  }
  if (context) {
    ts_tlsctx_dup(context);
    s->tls = context;
    s->ctx_drop = ts_tlsctx_drop;
    s->ctx_wrap = tsi_tls_new;
  }
  s->done = ts_promise_new_of(NULL);
  // `tsi_http_listening` takes the reference this holds, whichever way the bind
  // turns out.
  return tsi_http_bind(host, port, s);
}

TsPromise *ts_serve(TsString *host, double port, void *handler) {
  return serve_with(host, port, handler, NULL);
}

// The same server with a record layer under it, which is the whole of what
// `node:https` is: the certificate is the listener's, every connection it
// accepts negotiates before its first request is read, and nothing above that
// line knows the difference.
TsPromise *ts_serve_tls(TsString *host, double port, void *handler,
                        void *context) {
  return serve_with(host, port, handler, context);
}

// A `Response` an HTTP client built, which is the same object a handler
// answers with: one `Response` in this runtime, so `text()`, `json()` and
// `console.log` all work on it without knowing where it came from.
TsMessage *tsi_msg_new_response(int32_t status) {
  TsMessage *m = msg_new();
  m->status = status;
  m->headers = headers_new(1);
  return m;
}

void tsi_msg_set_header(TsMessage *m, const char *name, size_t nlen,
                        const char *value, size_t vlen) {
  if (!m->headers) m->headers = headers_new(1);
  char *n = dup_slice(name, nlen);
  char *v = dup_slice(value, vlen);
  if (!n || !v || !headers_room(m->headers)) {
    free(n);
    free(v);
    return;
  }
  TsHeaders *h = m->headers;
  h->rows[h->n].name = n;
  h->rows[h->n].name_len = (int32_t)nlen;
  h->rows[h->n].value = v;
  h->rows[h->n].value_len = (int32_t)vlen;
  h->n++;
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
  if (!m->headers) m->headers = headers_new(1);
  headers_append_slice(m->headers, name, nlen, value, vlen);
}

void tsi_msg_take_body(TsMessage *m, char *bytes, int64_t len) {
  m->raw = bytes;
  m->raw_len = len;
  m->raw_owned = bytes != NULL;
}

TsMessage *tsi_msg_new_request(const char *method, size_t mlen, const char *url,
                               size_t ulen) {
  TsMessage *m = msg_new();
  m->method = dup_slice(method, mlen);
  m->method_len = (int32_t)mlen;
  m->url = dup_slice(url, ulen);
  m->url_len = (int32_t)ulen;
  m->owned = 1;
  m->headers = headers_new(1);
  return m;
}

void tsi_msg_set_line(TsMessage *m, const char *method, const char *url) {
  if (m->owned) {
    free((void *)(uintptr_t)m->method);
    free((void *)(uintptr_t)m->url);
  }
  size_t ml = strlen(method), ul = strlen(url);
  m->method = dup_slice(method, ml);
  m->method_len = (int32_t)ml;
  m->url = dup_slice(url, ul);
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

double ts_http_port(TsHttp *h) { return (double)h->local_port; }

TsString *ts_http_address(TsHttp *h) { return ts_str_new_lit(h->local); }

// The promise a program awaits to stay up. It settles when the server is
// closed, and never otherwise; the listening descriptor is registered, so a
// loop waiting on it is waiting rather than deadlocked.
TsPromise *ts_http_done(TsHttp *h) {
  ts_promise_dup(h->done);
  return h->done;
}

// Closing a server closes what it has open, which is not what node's `close`
// does: node stops accepting and waits for the connections to finish on their
// own. This is a name node does not have, and `await server.close()` meaning
// the server is done is worth more than it meaning the server will be done
// eventually. What it costs is a request in flight, which is what a program
// asking to stop has decided about.
TsPromise *ts_http_close(TsHttp *h) {
  TsPromise *p = tsi_promise_for_void();
  while (h->conns) {
    TsHttp *c = h->conns;
    // A reference of our own for the length of the shut: it may be the poller
    // holding the last one, and giving that back is what frees the connection.
    ts_http_dup(c);
    http_shut(c);
    ts_http_drop(c);
  }
  http_shut(h);
  if (h->done && !ts_promise_settled(h->done)) tsi_promise_settle_void(h->done);
  tsi_promise_settle_void(p);
  return p;
}

// ------------------------------------------------------- node's own server
//
// `http.createServer` over `serve`, which is what it is: the request listener
// is handed a message to fill in and a promise settles when it says it is
// finished, and the parking, the ordering and the batching are the ones
// `serve` already had. Nothing below is a second server.
//
// The one thing that is genuinely different is the shape of the answer. A
// `serve` handler is a function from a request to a response and cannot be
// half done; a `ServerResponse` is mutable and is finished by a call that may
// come turns later, which is why it carries a promise rather than being one.

// The same record `net` and `dgram` answer, in **alphabetical order**, which
// is the layout the compiler gives the shape and is not the order node prints
// them in. `abi-check` compares the two.
typedef struct {
  TsString *address;
  TsString *family;
  double port;
} TsRecAddressInfo;

static SrvRes *srv_of(TsMessage *m) {
  if (!m->srv) {
    m->srv = calloc(1, sizeof(SrvRes));
    if (!m->srv) trap("out of memory building a response");
  }
  return m->srv;
}

static void srv_append(TsMessage *m, const char *data, int64_t n) {
  if (n <= 0) return;
  SrvRes *r = srv_of(m);
  if (r->len + n > r->cap) {
    int64_t want = r->cap ? r->cap * 2 : 256;
    while (want < r->len + n) want *= 2;
    char *grown = realloc(r->out, (size_t)want);
    if (!grown) trap("out of memory building a response");
    r->out = grown;
    r->cap = want;
  }
  memcpy(r->out + r->len, data, (size_t)n);
  r->len += n;
}

// `res.statusCode = n` and `res.writeHead(n, headers?)`. Node lets both set
// the status and the second also set headers, and neither sends anything: the
// head goes out when the body is finished, which is what makes a single write
// per response possible at all.
void ts_res_status(TsMessage *m, double status) {
  int32_t code = (int32_t)status;
  if (code < 100 || code > 599) {
    tsi_throw_message("a response status has to be between 100 and 599");
  }
  m->status = code;
}

// One chunk, framed. A zero-length `write` sends nothing, because a
// zero-length chunk is what ends the body.
static void srv_chunk(TsMessage *m, const char *data, int64_t n) {
  SrvRes *r = srv_of(m);
  r->chunked = 1;
  r->head_sent = 1;
  if (n <= 0) return;
  char head[24];
  int k = snprintf(head, sizeof head, "%llx\r\n", (unsigned long long)n);
  srv_append(m, head, k);
  srv_append(m, data, n);
  srv_append(m, "\r\n", 2);
}

void ts_res_write(TsMessage *m, TsString *chunk) {
  if (!chunk) return;
  srv_chunk(m, ts_str_flatten(chunk), chunk->len);
}

void ts_res_write_bytes(TsMessage *m, TsArray *chunk) {
  if (!chunk) return;
  srv_chunk(m, chunk->data, chunk->len);
}

// The end of the response, which is what settles the promise the handler
// answered with. Everything after this is `serve`'s.
//
// The body is buffered and sent with a `Content-Length` rather than chunked.
// Node chunks when a handler writes more than once and has not set a length,
// so the bytes on the wire differ there; what a client reads does not, and the
// framing is the one thing about this that is not yet node's.
static void res_finish(TsMessage *m) {
  SrvRes *r = srv_of(m);
  if (r->ended) return;
  r->ended = 1;
  // The last chunk, which is what says the body is over when there is no
  // length to have said it.
  if (r->chunked) srv_append(m, "0\r\n\r\n", 5);
  if (r->len) {
    char *buf = tsi_bump_k((size_t)r->len + 1, TS_K_STR_DATA);
    memcpy(buf, r->out, (size_t)r->len);
    buf[r->len] = '\0';
    m->body = tsi_str_alloc(buf, r->len);
  }
  if (r->done) {
    TsPromise *p = r->done;
    r->done = NULL;
    ts_msg_dup(m);
    tsi_promise_settle_ptr(p, m);
    ts_promise_drop(p);
  }
}

void ts_res_end(TsMessage *m) { res_finish(m); }

// `end(body)` on its own knows the length, so it is not a chunk: node sends a
// `content-length` for exactly this case. After a `write` it is one more chunk
// like any other.
void ts_res_end_str(TsMessage *m, TsString *chunk) {
  if (chunk) {
    if (srv_of(m)->chunked) srv_chunk(m, ts_str_flatten(chunk), chunk->len);
    else srv_append(m, ts_str_flatten(chunk), chunk->len);
  }
  res_finish(m);
}

void ts_res_end_bytes(TsMessage *m, TsArray *chunk) {
  if (chunk) {
    if (srv_of(m)->chunked) srv_chunk(m, chunk->data, chunk->len);
    else srv_append(m, chunk->data, chunk->len);
  }
  res_finish(m);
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
void tsi_msg_deliver_body(TsMessage *m) { msg_deliver_body(m); }

static void msg_deliver_body(TsMessage *m) {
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
}

#define TS_MSG_ON(fn, slot)                                                 \
  void fn(TsMessage *m, void *cb, double mode, const TsElemOps *ops) {       \
    (void)ops;                                                              \
    tsi_listen(&m->slot, cb, (int32_t)mode);                                \
  }

TS_MSG_ON(ts_msg_on_data, on_data)
TS_MSG_ON(ts_msg_on_end, on_end)

// The listeners, whose lists and rules are `emitter.h`'s. What is here is
// which events a server has and when each fires.
static void http_events_free(TsHttp *h) {
  tsi_listeners_free(&h->on_request);
  tsi_listeners_free(&h->on_listening);
  tsi_listeners_free(&h->on_close);
  tsi_listeners_free(&h->on_error);
  tsi_listeners_free(&h->on_upgrade);
}

#define TS_HTTP_ON(fn, slot)                                       \
  void fn(TsHttp *h, void *cb, double mode, const TsElemOps *ops) { \
    if (h->handler) {                                              \
      tsi_throw_message(                                           \
          "a server started with `serve` answers its handler and " \
          "has no listeners: it is one shape or the other");       \
    }                                                              \
    if (ops) h->msg_ops = ops;                                     \
    tsi_listen(&h->slot, cb, (int32_t)mode);                       \
  }

// The hook `http.h` describes, which is the whole of what `runtime/ws.c` needs
// of this file to be a WebSocket server. Clearing it is how a
// `WebSocketServer` on its way out stops this one calling back into it.
void tsi_http_set_upgrade(TsHttp *h, void *owner, const TsUpgradeHooks *hooks) {
  h->up_owner = owner;
  h->up_hooks = hooks;
}

void *tsi_http_upgrade_owner(const TsHttp *h) { return h->up_owner; }

void tsi_http_upgrade_only(TsHttp *h) { h->upgrade_only = 1; }

TS_HTTP_ON(ts_http_on_request, on_request)
TS_HTTP_ON(ts_http_on_listening, on_listening)
TS_HTTP_ON(ts_http_on_close, on_close)
TS_HTTP_ON(ts_http_on_error, on_error)
TS_HTTP_ON(ts_http_on_upgrade, on_upgrade)

TsHttp *ts_http_create_server(void) {
  // No descriptor yet: `listen` is what opens one, which is the whole reason
  // node's server exists before it is bound.
  TsHttp *h = http_new(-1, ROLE_LISTEN);
  h->done = ts_promise_new_of(NULL);
  h->node_shaped = 1;
  return h;
}

// `https.createServer`, which is the node-shaped server with the same record
// layer on it. The second of the two functions in this file that name
// anything in `tls.c`, and it is only reached by a program that asked for a
// certificate.
TsHttp *ts_https_create_server(void *context) {
  TsHttp *h = ts_http_create_server();
  if (context) {
    ts_tlsctx_dup(context);
    h->tls = context;
    h->ctx_drop = ts_tlsctx_drop;
    h->ctx_wrap = tsi_tls_new;
  }
  return h;
}

// `server.listen(port[, host][, cb])`. The bind is `net.c`'s, which is where
// resolving a name happens, and `tsi_http_listening` is what it calls back
// into; `listening` fires from there.
// Answers nothing: node reports the bind through `listening` and through the
// callback that registered for it. A promise handed back here would be one the
// lowering discards, which is a counted value nobody releases.
void ts_http_listen(TsHttp *h, TsString *host, double port) {
  if (h->fd >= 0) {
    tsi_throw_message("listen EALREADY: the server is already listening");
  }
  // The reference the bind's promise settles with.
  //
  // `tsi_http_listening` hands the server to the promise and the promise
  // releases it when it goes, which is right for `serve`: the one `http_new`
  // made travels into it and out again as the value the program awaits.
  // Nothing is handed over here, the program already holding its own, so this
  // is where the one the promise consumes comes from. Without it the count
  // that survives the bind is the poller's alone, and `close` on a server the
  // program has stopped holding frees it inside `http_shut` and then reads its
  // `done` promise: a segfault under `--rc-check` and a poisoned read without.
  ts_http_dup(h);
  ts_promise_drop(tsi_http_bind(host, port, h));
}

void ts_res_set_header(TsMessage *m, TsString *name, TsString *value) {
  if (!m->headers) m->headers = headers_new(1);
  ts_headers_set(m->headers, name, value);
}

TsString *ts_res_get_header(TsMessage *m, TsString *name) {
  if (!m->headers) return tsi_null;
  return ts_headers_get(m->headers, name);
}

int32_t ts_res_has_header(TsMessage *m, TsString *name) {
  if (!m->headers) return 0;
  return ts_headers_has(m->headers, name);
}

void ts_res_remove_header(TsMessage *m, TsString *name) {
  if (!m->headers) return;
  ts_headers_delete(m->headers, name);
}

// `http.STATUS_CODES`, as the object node exports: every code it has a phrase
// for, keyed by the code written out. It is built from `tsi_status_text` rather
// than from a second list, which is what keeps it and the status line agreeing.
TsMap *ts_http_status_codes(void) {
  TsMap *out = ts_map_new(1 /* keyed by string */, &ts_elem_str, &ts_elem_str);
  for (int32_t code = 100; code <= 599; code++) {
    const char *text = tsi_status_text(code);
    if (!text[0]) continue;
    char key[8];
    int n = snprintf(key, sizeof key, "%d", code);
    TsString *k = str_of(key, (size_t)n);
    TsString *v = ts_str_new_lit(text);
    uint64_t *slot = ts_map_insert(out, 0, k);
    memcpy(slot, &v, 8);
    ts_str_drop(k);
  }
  return out;
}

// `http.METHODS`, which is the list node's parser accepts, sorted as node
// sorts it. It is written out because it is llhttp's list and nothing here
// derives it: this server takes any token as a method.
TsArray *ts_http_methods(void) {
  static const char *const names[] = {
      "ACL", "BIND", "CHECKOUT", "CONNECT", "COPY", "DELETE", "GET", "HEAD",
      "LINK", "LOCK", "M-SEARCH", "MERGE", "MKACTIVITY", "MKCALENDAR", "MKCOL",
      "MOVE", "NOTIFY", "OPTIONS", "PATCH", "POST", "PROPFIND", "PROPPATCH",
      "PURGE", "PUT", "QUERY", "REBIND", "REPORT", "SEARCH", "SOURCE",
      "SUBSCRIBE", "TRACE", "UNBIND", "UNLINK", "UNLOCK", "UNSUBSCRIBE"};
  size_t n = sizeof names / sizeof *names;
  TsArray *out = ts_array_new(8, (int64_t)n, &ts_elem_str);
  for (size_t i = 0; i < n; i++) {
    TsString *s = ts_str_new_lit(names[i]);
    memcpy(out->data + i * 8, &s, 8);
  }
  return out;
}

// `validateHeaderName` and `validateHeaderValue`, which answer nothing and
// throw where the argument is not one. The grammar is RFC 9110's: a name is a
// token, and a value carries no control character but a horizontal tab.
void ts_http_validate_header_name(TsString *name) {
  int64_t n = name ? name->len : 0;
  const char *p = n ? tsi_bytes(name) : "";
  int ok = n > 0;
  for (int64_t i = 0; ok && i < n; i++) {
    unsigned char c = (unsigned char)p[i];
    ok = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') ||
         (c >= 'A' && c <= 'Z') || strchr("!#$%&'*+-.^_`|~", (char)c) != NULL;
  }
  if (!ok) {
    char msg[160];
    snprintf(msg, sizeof msg,
             "Header name must be a valid HTTP token [\"%.*s\"]", (int)n, p);
    tsi_throw_named("TypeError", msg);
  }
}

void ts_http_validate_header_value(TsString *name, TsString *value) {
  int64_t n = value ? value->len : 0;
  const char *p = n ? tsi_bytes(value) : "";
  for (int64_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)p[i];
    if (c == 9 || (c >= 32 && c != 127)) continue;
    char msg[200];
    snprintf(msg, sizeof msg,
             "Invalid character in header content [\"%s\"]",
             name ? tsi_cstr(name) : "");
    tsi_throw_named("TypeError", msg);
  }
}

// `getHeaderNames`, which node answers folded because a field name is
// case-insensitive and the names of an object are not.
TsArray *ts_res_header_names(TsMessage *m) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  if (!m->headers) return out;
  for (int32_t i = 0; i < m->headers->n; i++) {
    TsString *s = header_name_of(&m->headers->rows[i]);
    memcpy(ts_array_push_slot(out), &s, 8);
  }
  return out;
}

// `getHeaders`, which is the same object `req.headers` is: node answers a
// plain object with folded names rather than a `Headers`.
TsMap *ts_msg_header_record(TsMessage *m);
TsMap *ts_res_headers(TsMessage *m) { return ts_msg_header_record(m); }

// `headersSent`, which is whether the head has gone.
//
// It is false until the response is finished here, and node's is false until
// the head is written. Those are the same moment for every response this
// server sends: nothing goes out before `end`, which is what makes one write
// per response possible, and `writeHead` therefore only records what to send.
int32_t ts_res_headers_sent(TsMessage *m) {
  SrvRes *r = m->srv;
  return r && (r->head_sent || r->ended);
}

// `writeHead` deciding the head, which is the moment node's `headersSent`
// becomes true. Nothing goes out here until `end`, so this records the
// decision rather than the send.
//
// It also decides the framing, and that is not bookkeeping. Node's head is on
// the wire by the time this returns, so a body whose length nobody declared
// can only be chunked; this server could still count the bytes at `end` and
// send a length, and then the same handler would put different bytes on the
// wire under the two. Called after the call's own headers are applied, so a
// `content-length` written in `writeHead` itself counts.
void ts_res_head_written(TsMessage *m) {
  SrvRes *r = srv_of(m);
  r->head_sent = 1;
  if (!m->headers || headers_find(m->headers, "content-length", 14) < 0) {
    r->chunked = 1;
  }
}

int32_t ts_res_writable_ended(TsMessage *m) {
  SrvRes *r = m->srv;
  return r && r->ended;
}

// `res.statusMessage`, which is the reason phrase on the status line. Node
// answers the empty string until something sets one and sends the status's own
// where none was set, which is what `tsi_status_text` is.
TsString *ts_res_status_message(TsMessage *m) {
  return ts_str_new_lit(m->status_text ? m->status_text : "");
}

void ts_res_set_status_message(TsMessage *m, TsString *text) {
  const char *t = text ? tsi_cstr(text) : "";
  tsi_msg_set_status_text(m, t, strlen(t));
}

void *ts_http_address_info(TsHttp *h, const TsElemOps *ops) {
  (void)ops;
  TsRecAddressInfo *r = ts_alloc((int64_t)sizeof(TsRecAddressInfo));
  r->address = ts_str_new_lit(h->local);
  r->family = ts_str_new_lit(strchr(h->local, ':') ? "IPv6" : "IPv4");
  r->port = (double)h->local_port;
  return r;
}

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
    if (fold_eq(name, (int32_t)n, first_wins[i], strlen(first_wins[i]))) {
      return NULL;
    }
  }
  if (fold_eq(name, (int32_t)n, "cookie", 6)) return "; ";
  return ", ";
}

TsMap *ts_msg_header_record(TsMessage *m) {
  TsMap *out = ts_map_new(1 /* keyed by string */, &ts_elem_str, &ts_elem_str);
  if (!m->headers) return out;
  for (int32_t i = 0; i < m->headers->n; i++) {
    const HeaderRow *row = &m->headers->rows[i];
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
      TsString *had = NULL;
      memcpy(&had, found, 8);
      size_t sn = strlen(sep);
      size_t total = (size_t)had->len + sn + (size_t)row->value_len;
      char *both = tsi_bump_k(total + 1, TS_K_STR_DATA);
      memcpy(both, tsi_bytes(had), (size_t)had->len);
      memcpy(both + had->len, sep, sn);
      memcpy(both + had->len + sn, row->value, (size_t)row->value_len);
      both[total] = '\0';
      TsString *joined = tsi_str_alloc(both, (int64_t)total);
      ts_str_drop(had);
      memcpy(found, &joined, 8);
      ts_str_drop(key);
      continue;
    }
    char *vbuf = tsi_bump_k((size_t)row->value_len + 1, TS_K_STR_DATA);
    memcpy(vbuf, row->value, (size_t)row->value_len);
    vbuf[row->value_len] = '\0';
    TsString *val = tsi_str_alloc(vbuf, row->value_len);
    uint64_t *slot = ts_map_insert(out, 0, key);
    memcpy(slot, &val, 8);
    ts_str_drop(key);
  }
  return out;
}
