// The HTTP/1.1 client: a request writer, a response parser and a pool.
//
// It is the mirror of `runtime/http.c` and shares that file's objects rather
// than its code. What a request answers is the `TsMessage` laid out there, so
// `status`, `headers`, `text()` and `bytes()` all work on what a client got
// back without knowing where it came from, and the parse is picohttpparser,
// which is already vendored and is what the server reads requests with.
//
// The socket underneath is a `TsWatch` driven one operation at a time, exactly
// as `runtime/http2.c` drives its session: a read is `ts_socket_read`'s
// promise chained in C, a write is `ts_socket_write`'s, and this file has
// nothing to do with readiness. That is what makes it work over TLS unchanged,
// the record layer being a table on the watcher rather than a second socket.
//
// **Nothing here may name anything in `tls.c` except `ts_fetch`.** `tls.c`
// reaches BoringSSL's SSL layer, which is 1.2 MB, and a program that only ever
// speaks plain HTTP must not link it. The connector is a pointer on the
// request, exactly as `TsHttp` holds `ctx_wrap`, and `ts_fetch` is the one
// function that fills in the TLS one, because a scheme it learns at run time
// can be either. That is the same split `ts_serve` and `ts_serve_tls` are.
#include "rt.h"

#include "async.h"
#include "collections.h"
#include "except.h"
#include "http.h"
#include "net.h"
#include "text.h"
#include "url.h"

#include "picohttpparser.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// The most headers a response may carry, which is picohttpparser's array and
// not a limit anyone should reach: node's own is eighty by default and a
// server sending more than this is misbehaving rather than unusual.
#define HC_MAX_HEADERS 100
// One read. The same window `http2.c` uses, and large enough that a small
// response arrives head and body together.
#define HC_READ 16384
// What the Fetch standard says and what every engine settled on.
#define HC_MAX_REDIRECTS 20
// Idle connections kept across requests, which is node's `maxFreeSockets`.
#define HC_MAX_IDLE 256

// The one-shot inflate, in `zlib.c` beside the library it is over. It is named
// here rather than included because `zlib.h` is that file's business; the
// declaration is the whole of what this needs.
int32_t tsi_inflate(const void *in, size_t in_len, int32_t gzip, void **out,
                    size_t *out_len, char *err, size_t err_cap);

// ------------------------------------------------------------------ the pool

// One connection nobody is using, waiting for the next request to the same
// origin.
//
// The key carries the scheme as well as the host and the port, because a TLS
// connection and a plain one to the same address are not interchangeable and
// telling them apart by the port alone is a coincidence rather than a rule.
typedef struct HcConn {
  struct HcConn *next;
  void *watch;
  char *key;
} HcConn;

// Most recently returned first, so a burst reuses the connection whose
// keep-alive timer has the longest left to run.
static HcConn *hc_idle;
static int32_t hc_idle_n;

static void hc_shut(void *watch) {
  TsPromise *p = ts_socket_close(watch);
  ts_promise_drop(p);
  ts_watch_drop(watch);
}

// A connection for this origin, or NULL. The reference travels to the caller.
static void *hc_take(const char *key) {
  HcConn **at = &hc_idle;
  while (*at) {
    HcConn *c = *at;
    if (strcmp(c->key, key) == 0) {
      *at = c->next;
      hc_idle_n--;
      void *w = c->watch;
      free(c->key);
      free(c);
      return w;
    }
    at = &c->next;
  }
  return NULL;
}

// Keeping a connection the server said it would hold open. The reference is
// handed over.
//
// An idle socket registers nothing with the poller, its interest having
// dropped to zero when its last read settled, so the pool does not keep a
// program alive. What it does keep is a descriptor, which is why there is a
// bound: a client talking to many origins would otherwise hold one per origin
// for as long as it ran.
static void hc_keep(const char *key, void *watch) {
  HcConn *c = malloc(sizeof *c);
  char *k = c ? strdup(key) : NULL;
  if (!c || !k) {
    free(c);
    free(k);
    hc_shut(watch);
    return;
  }
  c->watch = watch;
  c->key = k;
  c->next = hc_idle;
  hc_idle = c;
  hc_idle_n++;
  while (hc_idle_n > HC_MAX_IDLE) {
    // The oldest, which is the one at the end.
    HcConn **at = &hc_idle;
    while ((*at)->next) at = &(*at)->next;
    HcConn *old = *at;
    *at = NULL;
    hc_idle_n--;
    hc_shut(old->watch);
    free(old->key);
    free(old);
  }
}

// --------------------------------------------------------------- the request

// How a connection is opened, as a pointer rather than as a call by name. See
// the note at the top of this file.
typedef TsPromise *(*HcOpen)(const char *host, int32_t port, int32_t secure,
                             void *user);

typedef struct HcReq {
  int32_t rc;
  TsPromise *out;
  // The socket, one reference, or NULL before it is opened.
  void *watch;

  // The origin, and the key the pool is read with.
  char *host;
  int32_t port;
  int32_t secure;
  char key[320];
  HcOpen open;
  void *open_user;

  // The request bytes, whole, so that a pooled connection the peer closed
  // before it answered can be written again on a fresh one.
  TsArray *outbuf;
  TsArray *inbuf;

  // What a redirect rebuilds the next request from. Each is a reference this
  // holds, because a redirect happens turns after the call that made them.
  TsString *method;
  void *headers;
  TsString *body_str;
  TsArray *body_bytes;
  // Where this request went, which is what a relative `location` resolves
  // against.
  TsString *url;
  int32_t redirects;
  int32_t follow;

  // The response as it arrives. `buf` holds the head until it has parsed and
  // the body alone after that.
  char *buf;
  size_t len;
  size_t cap;
  TsMessage *res;
  int32_t status;

  // The framing, of which exactly one is in force.
  int64_t clen;
  int32_t chunked;
  int32_t close_delimited;
  int32_t no_body;
  int32_t body_done;
  int32_t keep_alive;
  struct phr_chunked_decoder dec;
  // `content-encoding`: 1 gzip, 2 deflate, 0 neither.
  int32_t encoding;

  // Whether a failure is reported in node's words or in this file's.
  //
  // Node's `fetch` rejects with `TypeError: fetch failed` whatever went wrong
  // and puts the detail on `cause`; node's `http.request` emits the real one,
  // `connect ECONNREFUSED 127.0.0.1:1`. There is one `Error` here and it has
  // no `cause`, so matching the first means the detail is lost: that is a
  // divergence either way and `ROADMAP.md` names the one this takes, which is
  // node's own message, because a program reading `e.message` is what the
  // contract is about.
  int32_t wrapped;
  // Whether this connection came off the pool, which decides what an end of
  // stream before the head means: on a fresh connection the server hung up,
  // and on a reused one the keep-alive timer ran out between the last
  // response and this request, which is a retry rather than a failure.
  int32_t reused;
  // Where a redirect points, owned, or NULL.
  char *location;
} HcReq;

static void hc_req_free(HcReq *r) {
  if (r->watch) ts_watch_drop(r->watch);
  if (r->out) ts_promise_drop(r->out);
  if (r->outbuf) ts_array_drop(r->outbuf);
  if (r->inbuf) ts_array_drop(r->inbuf);
  if (r->method) ts_str_drop(r->method);
  if (r->headers) ts_headers_drop(r->headers);
  if (r->body_str) ts_str_drop(r->body_str);
  if (r->body_bytes) ts_array_drop(r->body_bytes);
  if (r->url) ts_str_drop(r->url);
  if (r->res) ts_msg_drop(r->res);
  free(r->buf);
  free(r->host);
  free(r->location);
  free(r);
}

static void hc_dup(HcReq *r) { r->rc++; }

static void hc_drop(HcReq *r) {
  if (--r->rc > 0) return;
  hc_req_free(r);
}

// One step of the sequence, holding the request and the promise it waits on.
// The shape is `http2.c`'s `chain` and for the same reason: a resume runs in a
// turn of its own, so what it reads has to be held until then.
typedef struct HcStep {
  HcReq *r;
  TsPromise *p;
} HcStep;

static void hc_step_drop(void *p) {
  HcStep *s = p;
  ts_promise_drop(s->p);
  hc_drop(s->r);
  free(s);
}

static void hc_chain(HcReq *r, TsPromise *p, void (*resume)(void *)) {
  HcStep *s = malloc(sizeof *s);
  if (!s) trap("out of memory driving an HTTP request");
  s->r = r;
  hc_dup(r);
  s->p = p;
  ts_promise_dup(p);
  tsi_promise_continue(p, resume, s, hc_step_drop);
}

// The failure a caller sees, in the words the surface it was asked through
// would have used. See `wrapped` above.
static void hc_fail(HcReq *r, const char *why) {
  if (!r->out) return;
  void *err = tsi_error_named("TypeError", r->wrapped ? "fetch failed" : why);
  if (err) {
    tsi_promise_reject_owned(r->out, err);
  } else {
    tsi_promise_settle_error(r->out, why);
  }
  ts_promise_drop(r->out);
  r->out = NULL;
  if (r->watch) {
    hc_shut(r->watch);
    r->watch = NULL;
  }
}

// ------------------------------------------------------------- what is sent

// A growing byte buffer over the `TsArray` the socket layer writes from.
//
// Through `tsi_array_reserve` rather than `realloc`: the payload came from the
// runtime's allocator and is freed with a size it counted, so growing it any
// other way makes `--stats` report a live count that has underflowed.
static void hc_put(TsArray *a, const void *p, size_t n) {
  tsi_array_reserve(a, a->len + (int64_t)n);
  memcpy(a->data + a->len, p, n);
  a->len += (int64_t)n;
}

static void hc_puts(TsArray *a, const char *s) { hc_put(a, s, strlen(s)); }

static void hc_put_uint(TsArray *a, uint64_t v) {
  char tmp[24];
  size_t n = (size_t)tsi_uint_to_buf(v, tmp);
  hc_put(a, tmp, n);
}

static int hc_fold_eq(const char *p, size_t n, const char *want) {
  size_t wn = strlen(want);
  if (n != wn) return 0;
  for (size_t i = 0; i < wn; i++) {
    char a = p[i];
    if (a >= 'A' && a <= 'Z') a = (char)(a + 32);
    if (a != want[i]) return 0;
  }
  return 1;
}

// Whether a field is one this file writes rather than the caller.
//
// The three are not one rule, and which is which was read off node rather than
// reasoned about. `host` names the connection that was actually opened, so a
// program writing another one is ignored. `content-length` and
// `transfer-encoding` frame the body, so a program writing either is describing
// the message and node refuses the request rather than sending two framings;
// `hc_framing_error` is where that is decided. `connection` is the caller's
// where they wrote one, which is how a program asks for a socket that is not
// kept.
static int hc_reserved(const char *n, size_t len) {
  return hc_fold_eq(n, len, "host") || hc_fold_eq(n, len, "connection") ||
         hc_fold_eq(n, len, "content-length") ||
         hc_fold_eq(n, len, "transfer-encoding");
}

// How long the body is, in the one place both the framing check and the
// rendering read it.
static int64_t hc_body_len(const HcReq *r, const char **at) {
  if (r->body_str) {
    if (at) *at = tsi_bytes(r->body_str);
    return r->body_str->len;
  }
  if (r->body_bytes) {
    if (at) *at = r->body_bytes->data;
    return r->body_bytes->len;
  }
  if (at) *at = NULL;
  return 0;
}

// What node refuses before it opens a connection, in node's words.
//
// A `content-length` that disagrees with the body would put two answers to one
// question on the wire, and a `transfer-encoding` the caller wrote is a second
// framing beside the one this file decides. Both are a mistake in the program
// rather than something a server should have to sort out, and node names them;
// answering the request anyway is the divergence.
static const char *hc_framing_error(const HcReq *r) {
  int32_t n = tsi_headers_count(r->headers);
  int64_t have = hc_body_len(r, NULL);
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(r->headers, i, &name, &nlen, &value, &vlen);
    if (hc_fold_eq(name, nlen, "transfer-encoding")) {
      return "invalid transfer-encoding header";
    }
    if (!hc_fold_eq(name, nlen, "content-length")) continue;
    int64_t said = 0;
    for (size_t k = 0; k < vlen; k++) {
      if (value[k] < '0' || value[k] > '9') {
        said = -1;
        break;
      }
      said = said * 10 + (value[k] - '0');
    }
    if (said != have) {
      return "Request body length does not match content-length header";
    }
  }
  return NULL;
}

// The request bytes, which are node's own down to the order of the fields.
//
// The set and the order were read off node 26 through a raw socket rather than
// out of its documentation: `host` and `connection` first, then whatever the
// program wrote, then the five `fetch` adds, then `content-length` last. A
// server that echoes what it was sent is what makes that observable, which is
// what `examples/extensions/fetch.ts` does.
static void hc_render(HcReq *r, const char *path, size_t path_len,
                      const char *query, size_t query_len) {
  TsArray *a = r->outbuf;
  a->len = 0;
  const char *m = tsi_bytes(r->method);
  hc_put(a, m, (size_t)r->method->len);
  hc_puts(a, " ");
  hc_put(a, path, path_len);
  if (query_len) hc_put(a, query, query_len);
  hc_puts(a, " HTTP/1.1\r\nhost: ");
  hc_puts(a, r->host);
  // The port only where it is not the scheme's, which is what the URL
  // serialisation drops and what node writes.
  if (r->port != (r->secure ? 443 : 80)) {
    hc_puts(a, ":");
    hc_put_uint(a, (uint64_t)r->port);
  }
  // The caller's, where they wrote one: `connection: close` is how a program
  // asks for a socket that is not kept, and node sends it. Otherwise a `HEAD`
  // gets `close`, which is undici declining to keep a connection whose framing
  // it never reads, and everything else is kept.
  int32_t n = tsi_headers_count(r->headers);
  const char *conn = NULL;
  size_t conn_len = 0;
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(r->headers, i, &name, &nlen, &value, &vlen);
    if (!hc_fold_eq(name, nlen, "connection")) continue;
    conn = value;
    conn_len = vlen;
  }
  int head = r->method->len == 4 && memcmp(m, "HEAD", 4) == 0;
  hc_puts(a, "\r\nconnection: ");
  if (conn) {
    hc_put(a, conn, conn_len);
  } else {
    hc_puts(a, head ? "close" : "keep-alive");
  }
  hc_puts(a, "\r\n");

  int typed = 0;
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(r->headers, i, &name, &nlen, &value, &vlen);
    if (hc_reserved(name, nlen)) continue;
    if (hc_fold_eq(name, nlen, "content-type")) typed = 1;
    hc_put(a, name, nlen);
    hc_puts(a, ": ");
    hc_put(a, value, vlen);
    hc_puts(a, "\r\n");
  }
  // What the Fetch standard calls extracting a body: a `string` carries a type
  // and bytes do not, and it goes on the list after whatever the program
  // wrote, which is where node puts it. A program that wrote its own is
  // describing the message it wants and keeps it.
  if (r->body_str && !typed) {
    hc_puts(a, "content-type: text/plain;charset=UTF-8\r\n");
  }

  hc_puts(a,
          "accept: */*\r\n"
          "accept-language: *\r\n"
          "sec-fetch-mode: cors\r\n"
          "user-agent: node\r\n"
          "accept-encoding: gzip, deflate\r\n");

  const char *body = NULL;
  int64_t body_len = hc_body_len(r, &body);
  // No field at all where there is no body, which is what node writes: a `GET`
  // carries neither the length nor a zero.
  if (body) {
    hc_puts(a, "content-length: ");
    hc_put_uint(a, (uint64_t)body_len);
    hc_puts(a, "\r\n");
  }
  hc_puts(a, "\r\n");
  if (body && body_len) hc_put(a, body, (size_t)body_len);
}

// Where this request is going, and the bytes that say so.
//
// Takes the parsed URL and gives it back, the slices in `parts` pointing into
// it: everything read out of them is copied here, so nothing outlives the
// call.
static void hc_adopt(HcReq *r, const TsUrlParts *parts, TsUrl *keep) {
  free(r->host);
  r->host = malloc(parts->host_len + 1);
  if (!r->host) trap("out of memory starting an HTTP request");
  memcpy(r->host, parts->host, parts->host_len);
  r->host[parts->host_len] = '\0';
  r->port = parts->port;
  r->secure = parts->secure;
  snprintf(r->key, sizeof r->key, "%c|%s|%d", parts->secure ? 's' : 'p',
           r->host, r->port);
  if (r->url) ts_str_drop(r->url);
  r->url = tsi_url_parts_href(keep);
  hc_render(r, parts->path, parts->path_len, parts->query, parts->query_len);
  tsi_url_parts_free(keep);
}

// ------------------------------------------------------- reading the answer

static void hc_written(void *p);
static void hc_read_settled(void *p);
static void hc_start(HcReq *r);
static void hc_finish(HcReq *r);
static void hc_redirect(HcReq *r);

static void hc_send(HcReq *r) {
  TsPromise *p = ts_socket_write(r->watch, r->outbuf);
  hc_chain(r, p, hc_written);
  ts_promise_drop(p);
}

static void hc_read(HcReq *r) {
  TsPromise *p = ts_socket_read(r->watch, r->inbuf);
  hc_chain(r, p, hc_read_settled);
  ts_promise_drop(p);
}

// A pooled connection the peer had already closed. The request has not been
// answered and may be sent again, which is what keep-alive costs and what
// makes it safe: without the retry one request in a burst fails whenever a
// keep-alive timer runs out between two of them.
static int hc_retry(HcReq *r) {
  if (!r->reused) return 0;
  ts_watch_drop(r->watch);
  r->watch = NULL;
  r->reused = 0;
  hc_start(r);
  return 1;
}

static void hc_written(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  if (!r->out) return;
  if (tsi_promise_state(s->p) == 2) {
    if (hc_retry(r)) return;
    hc_fail(r, "the connection closed before the request could be sent");
    return;
  }
  hc_read(r);
}

// Room for `n` more bytes past what has arrived.
static void hc_room(HcReq *r, size_t n) {
  if (r->len + n <= r->cap) return;
  size_t want = r->cap ? r->cap : HC_READ;
  while (want < r->len + n) want *= 2;
  char *grown = realloc(r->buf, want);
  if (!grown) trap("out of memory reading an HTTP response");
  r->buf = grown;
  r->cap = want;
}

// Whether everything the framing said would arrive has.
static int hc_complete(const HcReq *r) {
  if (r->no_body) return 1;
  if (r->chunked) return r->body_done;
  if (r->clen >= 0) return (int64_t)r->len >= r->clen;
  return 0;
}

// One pass of the chunked decoder over bytes that have just arrived.
//
// It rewrites in place, dropping the chunk framing, so what is left at `from`
// is the decoded bytes and `len` comes back to where they end. Answers zero
// where the body is malformed, which has already failed the request.
static int hc_dechunk(HcReq *r, size_t from) {
  size_t sz = r->len - from;
  ssize_t left = phr_decode_chunked(&r->dec, r->buf + from, &sz);
  if (left == -1) {
    hc_fail(r, "the server's chunked body is malformed");
    return 0;
  }
  r->len = from + sz;
  if (left >= 0) r->body_done = 1;
  return 1;
}

// The head, once picohttpparser can see all of it.
//
// Everything that decides how the body is framed is settled here, and the
// order the tests are written in is the standard's: a status that cannot have
// a body beats both framings, `transfer-encoding` beats `content-length`, and
// what is left ends when the connection does.
static int hc_take_head(HcReq *r, size_t before) {
  int minor = 0, status = 0;
  const char *msg = NULL;
  size_t msg_len = 0;
  struct phr_header hdrs[HC_MAX_HEADERS];
  size_t nhdr = HC_MAX_HEADERS;
  int rv = phr_parse_response(r->buf, r->len, &minor, &status, &msg, &msg_len,
                              hdrs, &nhdr, before);
  if (rv == -2) return 1;
  if (rv < 0) {
    hc_fail(r, "the server's answer is not an HTTP response");
    return 0;
  }
  size_t head_len = (size_t)rv;
  r->status = status;
  r->res = tsi_msg_new_response(status);
  r->clen = -1;
  // HTTP/1.0 has no keep-alive unless the server asks for it; 1.1 has it
  // unless the server declines.
  r->keep_alive = minor >= 1;
  for (size_t i = 0; i < nhdr; i++) {
    const char *n = hdrs[i].name;
    size_t nl = hdrs[i].name_len;
    const char *v = hdrs[i].value;
    size_t vl = hdrs[i].value_len;
    // Node's `Headers` hold what they were given in lower case, and a program
    // reading one back sees that rather than what the wire said.
    char lower[80];
    if (nl < sizeof lower) {
      for (size_t k = 0; k < nl; k++) {
        char c = n[k];
        lower[k] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
      }
      n = lower;
    }
    if (hc_fold_eq(n, nl, "transfer-encoding")) {
      // Any coding at all means the body is framed by the last of them, and
      // the last of them is chunked in every message a compliant server sends.
      r->chunked = 1;
    } else if (hc_fold_eq(n, nl, "content-length")) {
      int64_t got = 0;
      for (size_t k = 0; k < vl; k++) {
        if (v[k] < '0' || v[k] > '9') {
          got = -1;
          break;
        }
        got = got * 10 + (v[k] - '0');
      }
      r->clen = got;
    } else if (hc_fold_eq(n, nl, "content-encoding")) {
      if (hc_fold_eq(v, vl, "gzip") || hc_fold_eq(v, vl, "x-gzip")) {
        r->encoding = 1;
      } else if (hc_fold_eq(v, vl, "deflate")) {
        r->encoding = 2;
      }
    } else if (hc_fold_eq(n, nl, "connection")) {
      if (hc_fold_eq(v, vl, "close")) r->keep_alive = 0;
      if (hc_fold_eq(v, vl, "keep-alive")) r->keep_alive = 1;
    } else if (hc_fold_eq(n, nl, "location") && !r->location) {
      char *loc = malloc(vl + 1);
      if (loc) {
        memcpy(loc, v, vl);
        loc[vl] = '\0';
        r->location = loc;
      }
    }
    tsi_msg_append_header(r->res, n, nl, v, vl);
  }
  // The statuses that carry no body whatever the fields say, and the request
  // method that is the fourth of them.
  if (status == 204 || status == 304 || (status >= 100 && status < 200) ||
      (r->method->len == 4 && memcmp(tsi_bytes(r->method), "HEAD", 4) == 0)) {
    r->no_body = 1;
    r->chunked = 0;
    r->clen = 0;
  } else if (!r->chunked && r->clen < 0) {
    // Neither framing, so the body is whatever arrives before the connection
    // ends, and the connection cannot then be kept.
    r->close_delimited = 1;
    r->keep_alive = 0;
  }
  // The head is dropped from the buffer so that what is left is the body
  // alone: `tsi_msg_take_body` is handed the block itself rather than a copy
  // of part of it, which is what keeps a body from being copied at all.
  memmove(r->buf, r->buf + head_len, r->len - head_len);
  r->len -= head_len;
  if (r->chunked && !hc_dechunk(r, 0)) return 0;
  return 1;
}

static void hc_read_settled(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  if (!r->out) return;
  if (tsi_promise_state(s->p) == 2) {
    if (!r->res && hc_retry(r)) return;
    hc_fail(r, "the connection closed before the response was complete");
    return;
  }
  uint64_t bits = ts_promise_take_value(s->p);
  double got = 0;
  memcpy(&got, &bits, sizeof got);
  if (got <= 0) {
    // The end of the stream, which three things can mean.
    if (!r->res) {
      if (hc_retry(r)) return;
      hc_fail(r, "the server closed the connection without answering");
      return;
    }
    if (r->close_delimited) {
      hc_finish(r);
      return;
    }
    hc_fail(r, "the connection closed before the response was complete");
    return;
  }
  size_t before = r->len;
  hc_room(r, (size_t)got);
  memcpy(r->buf + r->len, r->inbuf->data, (size_t)got);
  r->len += (size_t)got;
  if (!r->res) {
    if (!hc_take_head(r, before)) return;
    if (!r->res) {
      // Still partial: picohttpparser wants more of the head.
      hc_read(r);
      return;
    }
  } else if (r->chunked && !r->body_done) {
    if (!hc_dechunk(r, before)) return;
  }
  if (!hc_complete(r)) {
    hc_read(r);
    return;
  }
  if (r->location && r->follow && r->redirects < HC_MAX_REDIRECTS) {
    hc_redirect(r);
    return;
  }
  hc_finish(r);
}

// --------------------------------------------------------------- the answer

static void hc_finish(HcReq *r) {
  size_t body_len = r->len;
  if (r->clen >= 0 && !r->chunked && (int64_t)body_len > r->clen) {
    body_len = (size_t)r->clen;
  }
  if (r->encoding && body_len) {
    void *out = NULL;
    size_t out_len = 0;
    char err[160];
    if (!tsi_inflate(r->buf, body_len, r->encoding == 1, &out, &out_len, err,
                     sizeof err)) {
      hc_fail(r, err);
      return;
    }
    free(r->buf);
    r->buf = out;
    r->cap = out_len;
    body_len = out_len;
  }
  // The block itself, so a body is never copied out of the buffer it arrived
  // in. A response with nothing in it is handed a null, which is what a 204
  // has and what `text()` answers the empty string for.
  if (body_len) {
    tsi_msg_take_body(r->res, r->buf, (int64_t)body_len);
  } else {
    free(r->buf);
  }
  r->buf = NULL;
  r->len = r->cap = 0;

  if (r->watch) {
    if (r->keep_alive) {
      hc_keep(r->key, r->watch);
    } else {
      hc_shut(r->watch);
    }
    r->watch = NULL;
  }

  TsMessage *res = r->res;
  r->res = NULL;
  tsi_promise_settle_ptr(r->out, res);
  ts_promise_drop(r->out);
  r->out = NULL;
}

// --------------------------------------------------------------- a redirect

// What a redirect does to the method and the body, which the Fetch standard
// writes out per status and every engine follows.
//
// 303 always becomes a `GET` with nothing to send; 301 and 302 do the same for
// a `POST` alone, which is the rule browsers settled on and the specification
// then wrote down. 307 and 308 change neither, which is what they are for.
static void hc_redirect(HcReq *r) {
  char *loc = r->location;
  r->location = NULL;
  int32_t st = r->status;
  const char *m = tsi_bytes(r->method);
  int post = r->method->len == 4 && memcmp(m, "POST", 4) == 0;
  if (st == 303 || ((st == 301 || st == 302) && post)) {
    ts_str_drop(r->method);
    r->method = ts_str_new_lit("GET");
    if (r->body_str) {
      ts_str_drop(r->body_str);
      r->body_str = NULL;
    }
    if (r->body_bytes) {
      ts_array_drop(r->body_bytes);
      r->body_bytes = NULL;
    }
  }
  // Resolved against where this request went, which is what makes a relative
  // `Location` work at all.
  TsString *next = ts_str_new_lit(loc);
  free(loc);
  TsUrlParts parts;
  TsUrl *keep = NULL;
  int32_t ok = tsi_url_parts(next, r->url, &parts, &keep);
  ts_str_drop(next);
  if (ok != 1) {
    if (keep) tsi_url_parts_free(keep);
    hc_fail(r, "the server redirected somewhere this cannot follow");
    return;
  }
  r->redirects++;
  ts_msg_drop(r->res);
  r->res = NULL;
  r->status = 0;
  r->clen = -1;
  r->chunked = 0;
  r->no_body = 0;
  r->body_done = 0;
  r->close_delimited = 0;
  r->encoding = 0;
  memset(&r->dec, 0, sizeof r->dec);
  free(r->buf);
  r->buf = NULL;
  r->len = r->cap = 0;

  // A redirect to another origin needs another connection, so the one in hand
  // goes back to the pool or is closed on the rule the finished response would
  // have used.
  char was[320];
  int keep_it = r->keep_alive;
  snprintf(was, sizeof was, "%s", r->key);
  hc_adopt(r, &parts, keep);
  if (r->watch && strcmp(was, r->key) != 0) {
    if (keep_it) {
      hc_keep(was, r->watch);
    } else {
      hc_shut(r->watch);
    }
    r->watch = NULL;
  }
  hc_start(r);
}

// ------------------------------------------------------------- the sequence

static void hc_connected(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  if (!r->out) return;
  if (tsi_promise_state(s->p) == 2) {
    // The socket layer's message is node's for `http.request`, which is what
    // that surface emits: `connect ECONNREFUSED 127.0.0.1:1` says what
    // happened and where. `fetch` says `fetch failed` instead, so the error
    // already made is dropped rather than forwarded.
    void *err = ts_promise_take_error(s->p);
    if (err && !r->wrapped) {
      tsi_promise_reject_owned(r->out, err);
      ts_promise_drop(r->out);
      r->out = NULL;
      return;
    }
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
    hc_fail(r, "the connection could not be opened");
    return;
  }
  uint64_t bits = ts_promise_take_value(s->p);
  void *w = NULL;
  memcpy(&w, &bits, sizeof w);
  r->watch = w;
  hc_send(r);
}

// Take a connection from the pool or open one, then write.
static void hc_start(HcReq *r) {
  if (!r->watch) {
    void *pooled = hc_take(r->key);
    if (pooled) {
      r->watch = pooled;
      r->reused = 1;
    }
  }
  if (r->watch) {
    hc_send(r);
    return;
  }
  TsPromise *p = r->open(r->host, r->port, r->secure, r->open_user);
  hc_chain(r, p, hc_connected);
  ts_promise_drop(p);
}

// The plain connector, which is the socket layer's and nothing more.
static TsPromise *hc_open_plain(const char *host, int32_t port, int32_t secure,
                                void *user) {
  (void)secure;
  (void)user;
  TsString *h = ts_str_new_lit(host);
  TsPromise *p = ts_connect_async(h, (double)port);
  ts_str_drop(h);
  return p;
}

// One request, whatever opened its connection.
//
// A helper borrows its arguments, so everything kept past the call is duped
// here: the method, the headers and the body all outlive it, a redirect being
// turns away.
static TsPromise *hc_request(TsString *url, TsString *method, void *headers,
                             TsString *body_str, TsArray *body_bytes,
                             int32_t follow, HcOpen open, void *user,
                             int32_t allow_tls, int32_t wrapped) {
  TsPromise *out = tsi_promise_for(&ts_elem_msg);
  TsUrlParts parts;
  TsUrl *keep = NULL;
  int32_t ok = tsi_url_parts(url, NULL, &parts, &keep);
  if (ok != 1 || (parts.secure && !allow_tls)) {
    if (keep) tsi_url_parts_free(keep);
    // The one failure node words differently: a URL that will not parse is
    // named at the point of the call rather than wrapped, because nothing was
    // fetched for it to have failed at, and node quotes the input back.
    char msg[320];
    if (ok != 1) {
      snprintf(msg, sizeof msg, "Failed to parse URL from %s",
               url ? tsi_cstr(url) : "");
    } else {
      snprintf(msg, sizeof msg, "this request cannot be made over https");
    }
    void *err = tsi_error_named("TypeError", msg);
    if (err) {
      tsi_promise_reject_owned(out, err);
    } else {
      tsi_promise_settle_error(out, msg);
    }
    return out;
  }
  HcReq *r = calloc(1, sizeof *r);
  if (!r) trap("out of memory starting an HTTP request");
  r->rc = 1;
  r->out = out;
  ts_promise_dup(out);
  r->wrapped = wrapped;
  r->open = open;
  r->open_user = user;
  r->follow = follow;
  r->clen = -1;
  r->method = method;
  ts_str_dup(method);
  if (headers) {
    r->headers = headers;
    ts_headers_dup(headers);
  }
  if (body_str) {
    r->body_str = body_str;
    ts_str_dup(body_str);
  }
  if (body_bytes) {
    r->body_bytes = body_bytes;
    ts_array_dup(body_bytes);
  }
  r->outbuf = ts_array_new(1, 0, NULL);
  r->inbuf = ts_array_new(1, HC_READ, NULL);
  // Before anything is opened, which is where node decides it too: a request
  // whose framing contradicts itself never reaches a server.
  const char *bad = hc_framing_error(r);
  if (bad) {
    tsi_url_parts_free(keep);
    hc_fail(r, bad);
    hc_drop(r);
    return out;
  }
  hc_adopt(r, &parts, keep);
  hc_start(r);
  // The sequence holds what it needs; this reference is the caller's answer.
  hc_drop(r);
  return out;
}

// ------------------------------------------------------------- the entries

// `http.request` and `http.get`, which are plaintext by definition: `https:`
// is `node:https` and a different entry, so nothing here reaches `tls.c`.
TsPromise *ts_http_client_request(TsString *url, TsString *method,
                                  void *headers, TsString *body_str,
                                  TsArray *body_bytes) {
  return hc_request(url, method, headers, body_str, body_bytes, 0,
                    hc_open_plain, NULL, 0, 0);
}

// The TLS connector, and **the one function in this file that names anything
// in `tls.c`**.
//
// One context for every request a program makes, which is what node's global
// agent is: the trust anchors are the platform's and are read once, and
// building a second would read them again. It is never released, being the
// process's for as long as it runs.
//
// Declared here rather than in a header so that the reference is visible where
// the rule about it is written.
void *ts_tlsctx_new(TsString *cert, TsString *key, TsString *ca, TsString *alpn,
                    int32_t reject_unauthorized, int32_t server);
TsPromise *ts_tls_connect(TsString *host, double port, void *ctx,
                          TsString *servername);

static void *hc_tls_ctx;

static TsPromise *hc_open_tls(const char *host, int32_t port, int32_t secure,
                              void *user) {
  (void)user;
  if (!secure) return hc_open_plain(host, port, secure, NULL);
  if (!hc_tls_ctx) {
    TsString *alpn = ts_str_new_lit("http/1.1");
    hc_tls_ctx = ts_tlsctx_new(NULL, NULL, NULL, alpn, 1, 0);
    ts_str_drop(alpn);
  }
  TsString *h = ts_str_new_lit(host);
  // The name SNI carries and the certificate is checked against, which for a
  // client is the host it asked for.
  TsPromise *p = ts_tls_connect(h, (double)port, hc_tls_ctx, h);
  ts_str_drop(h);
  return p;
}

// `fetch(input, init)`.
//
// Either scheme, because the URL says which at run time and a client that
// refused one of them would not be `fetch`. That is why this is the function
// that links the record layer: a program that calls it gets BoringSSL and a
// program that calls `http.request` does not.
TsPromise *ts_fetch(TsString *url, TsString *method, void *headers,
                    TsString *body_str, TsArray *body_bytes,
                    int32_t follow) {
  return hc_request(url, method, headers, body_str, body_bytes, follow,
                    hc_open_tls, NULL, 1, 1);
}
