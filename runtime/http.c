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
#include "http.h"

#include "async.h"
#include "collections.h"
#include "encoding.h"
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
// `snprintf` for a content length is a surprising fraction of a small response.
static size_t put_uint(char *out, uint64_t v) {
  char tmp[20];
  size_t n = 0;
  do {
    tmp[n++] = (char)('0' + (v % 10));
    v /= 10;
  } while (v);
  for (size_t i = 0; i < n; i++) out[i] = tmp[n - 1 - i];
  return n;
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
  memset(h, 0, sizeof *h);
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
// comparison is what folds, and `want` is lower case.
static int fold_eq(const char *p, int32_t n, const char *want, size_t wn) {
  if ((size_t)n != wn) return 0;
  for (size_t i = 0; i < wn; i++) {
    char a = p[i];
    if (a >= 'A' && a <= 'Z') a = (char)(a + 32);
    if (a != want[i]) return 0;
  }
  return 1;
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

// `Headers.get`, which answers `null` rather than `undefined` when there is no
// such field. That is the whole reason the runtime is handed the program's null
// singleton at startup: a null pointer already means `undefined`.
void *ts_headers_get(TsHeaders *h, TsString *name) {
  const char *n = tsi_cstr(name);
  int32_t at = headers_find(h, n, strlen(n));
  if (at < 0) return tsi_null;
  return str_of(h->rows[at].value, (size_t)h->rows[at].value_len);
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

void ts_headers_delete(TsHeaders *h, TsString *name) {
  const char *n = tsi_cstr(name);
  int32_t at = headers_find(h, n, strlen(n));
  if (at < 0) return;
  if (h->owned) {
    free((void *)(uintptr_t)h->rows[at].name);
    free((void *)(uintptr_t)h->rows[at].value);
  }
  for (int32_t i = at; i + 1 < h->n; i++) h->rows[i] = h->rows[i + 1];
  h->n--;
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
  // Whether the body has been read. A body is a stream in the standard and
  // reading one disturbs it, so the second `text()` or `bytes()` answers a
  // rejected promise rather than the bytes again. A message with no body at
  // all is never disturbed, which is why `new Response().text()` may be called
  // twice and `new Response("").text()` may not.
  int32_t body_used;
  // `req.body`, made on the first read of it and the same object after. A
  // request nobody streams never has one.
  TsStream *stream;
  // The connection still filling this body, borrowed and cleared the moment
  // the body is complete. It is what `text()` needs to answer a promise that
  // settles later rather than a wrong answer now, and what `body` needs to
  // hand the stream a source. A message whose body arrived whole never has
  // one, which is every request a client sent in one go.
  TsHttp *conn;
  TsHeaders *headers;
} TsMessage;

// A body still arriving belongs to the connection reading it, and these are
// the two things a message needs from one. They are defined with the
// connection rather than here because that is where the state they touch is;
// what a message knows is only that it has one.
static void conn_await_body(TsMessage *m, TsPromise *p, int bytes);
static TsStream *conn_body_stream(TsMessage *m);

static TsMessage *msg_new(void) {
  TsMessage *m = ts_alloc((int64_t)sizeof(TsMessage));
  memset(m, 0, sizeof *m);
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
  if (m->stream) {
    // The connection is what fills it and the connection is going, so the
    // stream is told before it is dropped: a stream still expecting bytes
    // would otherwise cancel a source that no longer exists.
    tsi_stream_detach(m->stream);
    ts_stream_drop(m->stream);
  }
  if (m->body) ts_str_drop(m->body);
  if (m->headers) ts_headers_drop(m->headers);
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

static int body_taken(TsMessage *m) {
  if (!m->body && !m->raw && !m->stream) return 0;
  if (body_disturbed(m)) return 1;
  m->body_used = 1;
  return 0;
}

int32_t ts_msg_body_used(TsMessage *m) { return body_disturbed(m); }

TsPromise *ts_msg_text(TsMessage *m) {
  TsPromise *p = tsi_promise_for_str();
  if (body_taken(m)) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
    return p;
  }
  // The bytes are going to a stream somebody else is holding, so there is
  // nothing left here to answer with. The standard would drain that stream
  // instead; refusing is the honest half of that until something does.
  if (m->stream && m->conn) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
    return p;
  }
  // Still arriving, so this settles when it has. That is what a promise is for
  // and it is why the handler was allowed to run before the body was here.
  if (m->conn) {
    conn_await_body(m, p, 0);
    return p;
  }
  TsString *s;
  if (!m->body && !m->raw && m->stream) {
    int64_t n = 0;
    char *all = tsi_stream_take_all(m->stream, &n);
    if (!all) {
      tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
      return p;
    }
    TsString *got = str_utf8(all, (size_t)n);
    free(all);
    tsi_promise_settle_str(p, got);
    return p;
  }
  if (m->body) {
    ts_str_dup(m->body);
    s = m->body;
  } else if (m->raw) {
    s = str_utf8(m->raw, (size_t)m->raw_len);
  } else {
    s = ts_str_new_lit("");
  }
  tsi_promise_settle_str(p, s);
  return p;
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
  if (m->conn) {
    TsStream *live = conn_body_stream(m);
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

TsPromise *ts_msg_bytes(TsMessage *m) {
  TsPromise *p = tsi_promise_for_array();
  if (body_taken(m)) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
    return p;
  }
  if (m->stream && m->conn) {
    tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
    return p;
  }
  if (m->conn) {
    conn_await_body(m, p, 1);
    return p;
  }
  TsArray *a;
  if (!m->body && !m->raw && m->stream) {
    int64_t n = 0;
    char *all = tsi_stream_take_all(m->stream, &n);
    if (!all) {
      tsi_promise_settle_error(p, "Body is unusable: Body has already been read");
      return p;
    }
    a = ts_array_new(1, n, NULL);
    if (n) memcpy(a->data, all, (size_t)n);
    free(all);
    tsi_promise_settle_array(p, a);
    return p;
  }
  if (m->body) {
    a = ts_encode_utf8(m->body);
  } else {
    int64_t n = m->raw ? m->raw_len : 0;
    a = ts_array_new(1, n, NULL);
    if (n) memcpy(a->data, m->raw, (size_t)n);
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

  // A listener. The handler is the closure object rather than a copy of its
  // fields, because keeping it means keeping a reference: a helper borrows its
  // arguments and dups whatever it holds on to, which is what `ts_set_timeout`
  // does with the callback it keeps. Copying the struct out took the
  // environment without counting it, and the release pass then freed it under
  // the server.
  void *handler;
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
  // A `text()` or `bytes()` asked for before the body was all here.
  TsPromise *body_promise;
  int32_t body_promise_bytes;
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
  memset(h, 0, sizeof *h);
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

static void conn_await_body(TsMessage *m, TsPromise *p, int bytes) {
  m->conn->body_promise = p;
  m->conn->body_promise_bytes = bytes;
  ts_promise_dup(p);
}

// How much of a body may sit unread before the reads stop. A consumer keeping
// up never reaches it and one that has stopped reaches it within a read or
// two, which is what turns a slow consumer into a slow reader rather than into
// a growing list.
#define BODY_WATER (64 * 1024)

static TsStream *conn_body_stream(TsMessage *m) {
  TsHttp *c = m->conn;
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
    ssize_t n = send(c->fd, data + off, len - off, TS_SEND_FLAGS);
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

static const char *status_text(int32_t code) {
  switch (code) {
    case 200: return "OK";
    case 201: return "Created";
    case 202: return "Accepted";
    case 204: return "No Content";
    case 301: return "Moved Permanently";
    case 302: return "Found";
    case 304: return "Not Modified";
    case 307: return "Temporary Redirect";
    case 308: return "Permanent Redirect";
    case 400: return "Bad Request";
    case 401: return "Unauthorized";
    case 403: return "Forbidden";
    case 404: return "Not Found";
    case 405: return "Method Not Allowed";
    case 408: return "Request Timeout";
    case 409: return "Conflict";
    case 413: return "Payload Too Large";
    case 415: return "Unsupported Media Type";
    case 417: return "Expectation Failed";
    case 429: return "Too Many Requests";
    case 431: return "Request Header Fields Too Large";
    case 500: return "Internal Server Error";
    case 501: return "Not Implemented";
    case 503: return "Service Unavailable";
    default: return "Unknown";
  }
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
  // A string body has a media type and a byte body has none, which is what the
  // specification gives each of them: extracting a body from a string sets
  // `text/plain;charset=UTF-8` and extracting one from a `BufferSource` sets
  // nothing at all.
  int text_body = 0;
  // A body that is a stream has no length to declare, so it goes out chunked
  // and a chunk at a time. That is the only body this does not write here.
  int streamed = !res->body && !res->raw && res->stream;
  if (res->body) {
    body = ts_str_flatten(res->body);
    body_len = (size_t)res->body->len;
    text_body = 1;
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
  // The status line, the date, a content type and a content length, plus what
  // the handler set. The body is decided separately below, because it is the
  // one part with no bound: a page is routinely larger than this whole buffer
  // and copying it through would answer 500 to anything over sixteen
  // kilobytes, which is what this used to do.
  size_t head = 64 + date_len + custom;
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
  const char *text = status_text(res->status);
  cork_put(text, strlen(text));
  CORK_LIT("\r\n");
  cork_put(date_line, date_len);
  // A string body's media type, which is what the specification gives a
  // `Response` built from one. A handler that set its own wins.
  if (text_body && (!h || headers_find(h, "content-type", 12) < 0)) {
    CORK_LIT("content-type: text/plain;charset=UTF-8\r\n");
  }
  if (streamed) {
    CORK_LIT("transfer-encoding: chunked\r\n");
  } else if (!h || headers_find(h, "content-length", 14) < 0) {
    CORK_LIT("content-length: ");
    cork_used += put_uint(shared_cork + cork_used, body_len);
    CORK_LIT("\r\n");
  }
  if (!keep_alive) CORK_LIT("connection: close\r\n");
  if (h) {
    for (int32_t i = 0; i < h->n; i++) {
      cork_put(h->rows[i].name, (size_t)h->rows[i].name_len);
      CORK_LIT(": ");
      cork_put(h->rows[i].value, (size_t)h->rows[i].value_len);
      CORK_LIT("\r\n");
    }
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
  if (ts_promise_settled(w->promise) == 2) {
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
// one: `Awaitable<Response>` in `src/api/http.rs` is what accepts both, and the
// kind word in the first eight bytes is what tells them apart here. Nothing had
// to be passed alongside to say which.
static void *call_handler(TsHttp *c, TsMessage *req) {
  const TsClosureRef *h = c->server->handler;
  if (!h) return NULL;
  void *(*f)(void *, void *) = (void *(*)(void *, void *))h->code;
  return f(h->env, req);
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
    send_error(c, 500);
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
  req->method = method;
  req->method_len = (int32_t)method_len;
  req->url = path;
  req->url_len = (int32_t)path_len;
  if (!req->headers) req->headers = headers_new(0);
  for (size_t i = 0; i < nrows; i++) {
    headers_borrow(req->headers, rows[i].name, rows[i].name_len, rows[i].value,
                   rows[i].value_len);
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
    req->conn = c;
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
    req->conn = c;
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
    req->conn = NULL;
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
  // A `text()` or `bytes()` that asked before the bytes were here.
  if (c->body_promise) {
    TsPromise *p = c->body_promise;
    c->body_promise = NULL;
    if (c->body_promise_bytes) {
      int64_t n = req && req->raw ? req->raw_len : 0;
      TsArray *a = ts_array_new(1, n, NULL);
      if (n) memcpy(a->data, req->raw, (size_t)n);
      tsi_promise_settle_array(p, a);
    } else {
      TsString *str = req && req->raw ? str_utf8(req->raw, (size_t)req->raw_len)
                                      : ts_str_new_lit("");
      tsi_promise_settle_str(p, str);
    }
    ts_promise_drop(p);
  }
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

static void conn_readable(TsHttp *c) {
  for (;;) {
    size_t pre = c->partial_len - c->partial_off;
    if (pre >= MAX_HEADER_BYTES) {
      send_error(c, 431);
      return;
    }
    if (pre) memcpy(shared_recv, c->partial + c->partial_off, pre);
    ssize_t got = recv(c->fd, shared_recv + pre, RECV_LEN - pre, 0);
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
  if (ts_promise_settled(w->promise) == 2) {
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
  // The promise hands the server over; the reference `serve` took for the bind
  // is the one that travels.
  tsi_promise_settle_ptr(opened, s);
}

TsPromise *ts_serve(TsString *host, double port, void *handler) {
  TsHttp *s = http_new(-1, ROLE_LISTEN);
  if (handler) {
    ts_obj_dup(handler);
    s->handler = handler;
  }
  s->done = ts_promise_new_of(NULL);
  // `tsi_http_listening` takes the reference this holds, whichever way the bind
  // turns out.
  return tsi_http_bind(host, port, s);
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
