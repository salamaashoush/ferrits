// `node:http2`'s client, over nghttp2 and the TLS layer beside it.
//
// HTTP/2 is HPACK, framing and flow control, which is a protocol rather than a
// binding: nghttp2 is what implements it, MIT licensed and 151,976 bytes
// linked, and `runtime/vendor/NOTICE` carries why that rather than writing one.
//
// The session runs over the socket the TLS layer already gives, so there is no
// second poller and no second read loop: a read is `ts_socket_read`'s promise,
// chained in C with `tsi_promise_continue`, and a write is
// `ts_socket_write`'s. That is the same machinery a program awaiting a socket
// uses, one turn at a time, and it is what keeps this file free of anything to
// do with readiness.
//
// A request answers a `Response`, which is the object `runtime/http.c` already
// has: one `Response` in this runtime, so `text()`, `json()` and `console.log`
// work on what a client got back without knowing where it came from.
#include "rt.h"
#include "async.h"
#include "collections.h"
#include "except.h"
#include "http.h"
#include "net.h"
#include "stream.h"
#include "text.h"

#include <nghttp2/nghttp2.h>

#include <stdio.h>
#include <string.h>

extern const TsElemOps ts_elem_watch;

// One request in flight: what it will answer with, and what has arrived.
typedef struct H2Stream {
  struct H2Stream *next;
  int32_t id;
  TsPromise *promise;
  int32_t status;
  // The response headers, gathered as they arrive. They go on the `Response`
  // in `stream_close` rather than one at a time, because a stream that is
  // reset before its END_STREAM answers nothing at all.
  TsMessage *res;
  // The body, grown as DATA frames arrive.
  char *body;
  size_t body_len, body_cap;
  // The body this side is sending, held for as long as nghttp2 may read from
  // it: a client's request body, or a server's response body.
  uint8_t *out;
  size_t out_len, out_off;
  int32_t failed;
  // The server's half of the same stream. A client fills the fields above and
  // a server these; nothing uses both, and one struct is what keeps
  // `stream_of` and `stream_free` single.
  char *method;
  char *path;
  // `:scheme` and `:authority`, which with the path are the absolute URL a
  // `Request` carries.
  char *scheme;
  char *authority;
  // The request body as it arrives, which is its own buffer because `body`
  // above is where a client puts the response's.
  char *in;
  size_t in_len, in_cap;
  // The response the handler answered, held until nghttp2 has read it out:
  // the header slices below point into it.
  TsMessage *answer;
  // A response whose body is a stream rather than bytes. `out` above is then
  // the chunk in hand rather than the whole body, and the three below are what
  // makes that work: the source, whether a chunk is being pulled from it, and
  // whether it has said there are no more.
  //
  // nghttp2 asks for data whenever it has room, which is more often than a
  // stream has any, so the read callback answers `NGHTTP2_ERR_DEFERRED` and
  // the chunk that arrives later is what resumes it. Without that a body of
  // unknown length could only be refused, which is what this used to do.
  TsStream *src;
  int32_t pulling;
  int32_t src_done;
} H2Stream;

typedef struct H2Server H2Server;
void ts_http2_server_dup(void *p);
void ts_http2_server_drop(void *p);

typedef struct TsHttp2 {
  int32_t rc;
  int32_t kind;
  nghttp2_session *session;
  // The socket underneath, which is a `TsWatch` with a record layer over it.
  void *watch;
  H2Stream *streams;
  // Whether a read or a write is outstanding, so the pump starts one of each
  // and no more: the socket layer allows one operation per direction and
  // refuses the second by name.
  int32_t reading;
  int32_t writing;
  int32_t closed;
  // The `:authority` every request on this session carries, which is the host
  // the connection was made to. A request naming another would be sent down
  // this connection regardless, so it is the session's and not a parameter.
  char authority[256];
  // What a read fills and what a write drains, both kept for the life of the
  // session so that a turn costs no allocation.
  TsArray *inbuf;
  TsArray *outbuf;
  // The server this connection belongs to, where it is one. A client session
  // has none.
  struct H2Server *server;
} TsHttp2;

void ts_http2_dup(void *p) {
  TsHttp2 *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("dup of a session whose count is already negative", h);
  if (h->kind != TS_OBJ_HTTP2)
    rc_fail("dup of a session with a corrupt kind, probably already freed", h);
#endif
  h->rc++;
}

static void stream_free(H2Stream *s) {
  if (s->promise) ts_promise_drop(s->promise);
  if (s->res) ts_msg_drop(s->res);
  if (s->answer) ts_msg_drop(s->answer);
  if (s->src) ts_stream_drop(s->src);
  free(s->body);
  free(s->out);
  free(s->method);
  free(s->path);
  free(s->scheme);
  free(s->authority);
  free(s->in);
  free(s);
}

void ts_http2_drop(void *p) {
  TsHttp2 *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("drop of a session whose count is already negative", h);
  if (h->kind != TS_OBJ_HTTP2)
    rc_fail("drop of a session with a corrupt kind, probably already freed", h);
#endif
  if (--h->rc > 0) return;
  while (h->streams) {
    H2Stream *s = h->streams;
    h->streams = s->next;
    stream_free(s);
  }
  if (h->session) nghttp2_session_del(h->session);
  if (h->watch) ts_watch_drop(h->watch);
  if (h->inbuf) ts_array_drop(h->inbuf);
  if (h->outbuf) ts_array_drop(h->outbuf);
  if (h->server) ts_http2_server_drop(h->server);
  ts_free(h, (int64_t)sizeof(TsHttp2));
}

TS_ELEM_OPS(ts_elem_http2, void, ts_http2_dup, ts_http2_drop);

static H2Stream *stream_of(TsHttp2 *h, int32_t id) {
  for (H2Stream *s = h->streams; s; s = s->next) {
    if (s->id == id) return s;
  }
  return NULL;
}

static void stream_unlink(TsHttp2 *h, H2Stream *want) {
  H2Stream **at = &h->streams;
  while (*at) {
    if (*at == want) {
      *at = want->next;
      return;
    }
    at = &(*at)->next;
  }
}

// ------------------------------------------------------------ the callbacks

static int on_header(nghttp2_session *session, const nghttp2_frame *frame,
                     const uint8_t *name, size_t namelen, const uint8_t *value,
                     size_t valuelen, uint8_t flags, void *user) {
  (void)session;
  (void)flags;
  TsHttp2 *h = user;
  if (frame->hd.type != NGHTTP2_HEADERS) return 0;
  H2Stream *s = stream_of(h, frame->hd.stream_id);
  if (!s) return 0;
  // `:status` is the only pseudo-header a response carries, and it is the
  // status rather than a header a program should see.
  if (namelen == 7 && memcmp(name, ":status", 7) == 0) {
    s->status = 0;
    for (size_t i = 0; i < valuelen; i++) s->status = s->status * 10 + (value[i] - '0');
    return 0;
  }
  if (namelen && name[0] == ':') return 0;
  if (!s->res) s->res = tsi_msg_new_response(200);
  tsi_msg_set_header(s->res, (const char *)name, namelen, (const char *)value,
                     valuelen);
  return 0;
}

static int on_data_chunk(nghttp2_session *session, uint8_t flags,
                         int32_t stream_id, const uint8_t *data, size_t len,
                         void *user) {
  (void)session;
  (void)flags;
  TsHttp2 *h = user;
  H2Stream *s = stream_of(h, stream_id);
  if (!s) return 0;
  if (s->body_len + len > s->body_cap) {
    size_t next = s->body_cap ? s->body_cap * 2 : 4096;
    while (next < s->body_len + len) next *= 2;
    char *p = realloc(s->body, next);
    if (!p) return NGHTTP2_ERR_CALLBACK_FAILURE;
    s->body = p;
    s->body_cap = next;
  }
  memcpy(s->body + s->body_len, data, len);
  s->body_len += len;
  return 0;
}

// The stream is over, however it ended. The promise settles here and nowhere
// else, so a reset and a clean end both reach whoever is waiting.
static int on_stream_close(nghttp2_session *session, int32_t stream_id,
                           uint32_t error_code, void *user) {
  (void)session;
  TsHttp2 *h = user;
  H2Stream *s = stream_of(h, stream_id);
  if (!s) return 0;
  stream_unlink(h, s);
  if (error_code != NGHTTP2_NO_ERROR || s->failed) {
    char msg[128];
    snprintf(msg, sizeof msg, "the stream was reset: %s",
             nghttp2_http2_strerror(error_code));
    tsi_promise_settle_error(s->promise, msg);
  } else {
    TsMessage *res = s->res ? s->res : tsi_msg_new_response(200);
    s->res = NULL;
    // The status the `:status` pseudo-header carried, and the body as the
    // bytes that arrived. Both belong to the response now.
    tsi_msg_set_wire_status(res, s->status ? s->status : 200);
    tsi_msg_take_body(res, s->body, (int64_t)s->body_len);
    s->body = NULL;
    s->body_len = 0;
    s->body_cap = 0;
    tsi_promise_settle_ptr(s->promise, res);
  }
  stream_free(s);
  return 0;
}

// The request body, which nghttp2 pulls rather than being handed.
static ssize_t body_read(nghttp2_session *session, int32_t stream_id, uint8_t *buf,
                         size_t length, uint32_t *data_flags,
                         nghttp2_data_source *source, void *user) {
  (void)session;
  (void)stream_id;
  (void)user;
  H2Stream *s = source->ptr;
  size_t left = s->out_len - s->out_off;
  size_t n = left < length ? left : length;
  memcpy(buf, s->out + s->out_off, n);
  s->out_off += n;
  if (s->out_off == s->out_len) *data_flags |= NGHTTP2_DATA_FLAG_EOF;
  return (ssize_t)n;
}

// -------------------------------------------------------------- the pump

static void pump(TsHttp2 *h);

typedef struct {
  TsHttp2 *h;
  TsPromise *p;
} Step;

static void step_drop(void *p) {
  Step *s = p;
  ts_promise_drop(s->p);
  ts_http2_drop(s->h);
  free(s);
}

// Everything in flight fails together, which is what a connection going away
// means: nothing else is going to settle these.
static void session_fail(TsHttp2 *h, const char *why) {
  h->closed = 1;
  while (h->streams) {
    H2Stream *s = h->streams;
    h->streams = s->next;
    tsi_promise_settle_error(s->promise, why);
    stream_free(s);
  }
}

static void chain(TsHttp2 *h, TsPromise *p, void (*resume)(void *)) {
  Step *s = malloc(sizeof *s);
  if (!s) trap("out of memory driving an HTTP/2 session");
  s->h = h;
  ts_http2_dup(h);
  s->p = p;
  ts_promise_dup(p);
  tsi_promise_continue(p, resume, s, step_drop);
}

static void read_settled(void *p) {
  Step *st = p;
  TsHttp2 *h = st->h;
  h->reading = 0;
  if (tsi_promise_state(st->p) == 2) {
    session_fail(h, "the connection closed");
    return;
  }
  uint64_t v = ts_promise_take_value(st->p);
  double got = 0;
  memcpy(&got, &v, sizeof got);
  if (got <= 0) {
    session_fail(h, "the peer closed the connection");
    return;
  }
  ssize_t used = nghttp2_session_mem_recv2(h->session,
                                           (const uint8_t *)h->inbuf->data,
                                           (size_t)got);
  if (used < 0) {
    session_fail(h, nghttp2_strerror((int)used));
    return;
  }
  pump(h);
}

static void write_settled(void *p) {
  Step *st = p;
  TsHttp2 *h = st->h;
  h->writing = 0;
  if (tsi_promise_state(st->p) == 2) {
    session_fail(h, "the connection closed");
    return;
  }
  pump(h);
}

// One turn: everything nghttp2 wants to send goes out, and a read is started
// if the session still wants one.
//
// The two directions are independent and each holds at most one operation,
// which is what the socket layer allows: a second read outstanding is refused
// by name there, so the flags here are the whole of the bookkeeping.
static void pump(TsHttp2 *h) {
  if (h->closed) return;
  if (!h->writing) {
    const uint8_t *data = NULL;
    ssize_t n = nghttp2_session_mem_send2(h->session, &data);
    if (n < 0) {
      session_fail(h, nghttp2_strerror((int)n));
      return;
    }
    if (n > 0) {
      if (h->outbuf->cap < n) {
        ts_array_drop(h->outbuf);
        h->outbuf = ts_array_new(1, n, NULL);
      }
      h->outbuf->len = n;
      memcpy(h->outbuf->data, data, (size_t)n);
      h->writing = 1;
      TsPromise *p = ts_socket_write(h->watch, h->outbuf);
      chain(h, p, write_settled);
      ts_promise_drop(p);
    }
  }
  if (!h->reading && nghttp2_session_want_read(h->session)) {
    h->reading = 1;
    TsPromise *p = ts_socket_read(h->watch, h->inbuf);
    chain(h, p, read_settled);
    ts_promise_drop(p);
  }
  // Nothing left either way and no stream open is a session that has said
  // everything it is going to.
  if (!h->reading && !h->writing && !nghttp2_session_want_read(h->session)
      && !nghttp2_session_want_write(h->session)) {
    session_fail(h, "the session is closed");
  }
}

// -------------------------------------------------------------- the entries

// The session over a socket the TLS layer negotiated. `h2` has to have been
// the protocol ALPN chose, and it is checked here rather than assumed: a
// server that answered `http/1.1` would otherwise be sent a client preface it
// cannot read.
void *ts_http2_new(void *watch, TsString *authority) {
  TsString *alpn = ts_tls_alpn(watch);
  int ok = alpn->len == 2 && memcmp(ts_str_flatten(alpn), "h2", 2) == 0;
  ts_str_drop(alpn);
  if (!ok) {
    tsi_throw_named("Error",
                    "the server did not choose HTTP/2: pass `ALPNProtocols: "
                    "[\"h2\"]` and check the peer speaks it");
  }
  nghttp2_session_callbacks *cb = NULL;
  if (nghttp2_session_callbacks_new(&cb) != 0) {
    tsi_throw_named("Error", "could not start an HTTP/2 session");
  }
  nghttp2_session_callbacks_set_on_header_callback(cb, on_header);
  nghttp2_session_callbacks_set_on_data_chunk_recv_callback(cb, on_data_chunk);
  nghttp2_session_callbacks_set_on_stream_close_callback(cb, on_stream_close);

  TsHttp2 *h = ts_alloc((int64_t)sizeof(TsHttp2));
  memset(h, 0, sizeof *h);
  h->rc = 1;
  h->kind = TS_OBJ_HTTP2;
  int rv = nghttp2_session_client_new(&h->session, cb, h);
  nghttp2_session_callbacks_del(cb);
  if (rv != 0) {
    ts_free(h, (int64_t)sizeof(TsHttp2));
    tsi_throw_named("Error", "could not start an HTTP/2 session");
  }
  h->watch = watch;
  ts_watch_dup(watch);
  snprintf(h->authority, sizeof h->authority, "%s", tsi_cstr(authority));
  h->inbuf = ts_array_new(1, 16384, NULL);
  h->outbuf = ts_array_new(1, 16384, NULL);
  // The client's own settings, which is the first thing on the wire after the
  // connection preface. nghttp2 writes both.
  nghttp2_settings_entry iv[] = {
      {NGHTTP2_SETTINGS_MAX_CONCURRENT_STREAMS, 100},
      {NGHTTP2_SETTINGS_INITIAL_WINDOW_SIZE, 1 << 20},
  };
  nghttp2_submit_settings(h->session, NGHTTP2_FLAG_NONE, iv, 2);
  pump(h);
  return h;
}

// One request. The promise settles with a `Response` when the stream ends,
// which is where every outcome meets: a reset, a refusal and a body are all
// the stream closing.
TsPromise *ts_http2_request(TsHttp2 *h, TsString *method, TsString *path,
                            TsArray *body) {
  TsPromise *p = tsi_promise_for(&ts_elem_msg);
  if (h->closed) {
    tsi_promise_settle_error(p, "the session is closed");
    return p;
  }
  H2Stream *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory starting a request");
  s->promise = p;
  ts_promise_dup(p);
  if (body && body->len > 0) {
    s->out = malloc((size_t)body->len);
    if (!s->out) trap("out of memory starting a request");
    memcpy(s->out, body->data, (size_t)body->len);
    s->out_len = (size_t)body->len;
  }
  const char *m = ts_str_flatten(method);
  const char *t = ts_str_flatten(path);
  const char *a = h->authority;
  size_t alen = strlen(a);
  nghttp2_nv nv[4] = {
      {(uint8_t *)(uintptr_t) ":method", (uint8_t *)(uintptr_t)m, 7,
       (size_t)method->len, NGHTTP2_NV_FLAG_NO_COPY_NAME},
      {(uint8_t *)(uintptr_t) ":scheme", (uint8_t *)(uintptr_t) "https", 7, 5,
       NGHTTP2_NV_FLAG_NO_COPY_NAME | NGHTTP2_NV_FLAG_NO_COPY_VALUE},
      {(uint8_t *)(uintptr_t) ":authority", (uint8_t *)(uintptr_t)a, 10, alen,
       NGHTTP2_NV_FLAG_NO_COPY_NAME},
      {(uint8_t *)(uintptr_t) ":path", (uint8_t *)(uintptr_t)t, 5,
       (size_t)path->len, NGHTTP2_NV_FLAG_NO_COPY_NAME},
  };
  nghttp2_data_provider2 provider;
  provider.source.ptr = s;
  provider.read_callback = body_read;
  int32_t id = nghttp2_submit_request2(h->session, NULL, nv, 4,
                                       s->out_len ? &provider : NULL, s);
  if (id < 0) {
    tsi_promise_settle_error(p, nghttp2_strerror(id));
    stream_free(s);
    return p;
  }
  s->id = id;
  s->next = h->streams;
  h->streams = s;
  pump(h);
  return p;
}

// `session.close()`, which sends a GOAWAY and lets what is in flight finish.
TsPromise *ts_http2_close(TsHttp2 *h) {
  TsPromise *p = tsi_promise_for_void();
  if (!h->closed) {
    nghttp2_submit_goaway(h->session, NGHTTP2_FLAG_NONE,
                          nghttp2_session_get_last_proc_stream_id(h->session),
                          NGHTTP2_NO_ERROR, NULL, 0);
    pump(h);
    h->closed = 1;
  }
  tsi_promise_settle_void(p);
  return p;
}

int32_t ts_http2_closed(TsHttp2 *h) { return h->closed; }

// What ALPN chose, which for a session that exists is always `h2`:
// `ts_http2_session_of` refuses anything else before one is made. Node has the
// name on its session too, and answers the same thing for the same reason.
TsString *ts_http2_alpn(TsHttp2 *h) {
  (void)h;
  return ts_str_new_lit("h2");
}

// The session, made once the handshake has finished. `http2.connect` is one
// operation to a program and two here: the socket and the session over it, and
// what it awaits is one promise rather than two.
typedef struct SessionCtx {
  TsPromise *out;
  TsPromise *sock;
  TsString *authority;
} SessionCtx;

static void session_ctx_free(void *p) {
  SessionCtx *c = p;
  ts_promise_drop(c->out);
  ts_promise_drop(c->sock);
  ts_str_drop(c->authority);
  free(c);
}

static void session_settled(void *p) {
  SessionCtx *c = p;
  if (tsi_promise_state(c->sock) == 2) {
    tsi_promise_reject_owned(c->out, ts_promise_take_error(c->sock));
    return;
  }
  uint64_t v = ts_promise_take_value(c->sock);
  void *watch = NULL;
  memcpy(&watch, &v, sizeof watch);
  // `ts_http2_new` raises where ALPN chose something else, and there is no
  // stack here to carry it: the promise rejects instead, which is what every
  // other completion in this runtime does with a failure.
  TsString *alpn = ts_tls_alpn(watch);
  int ok = alpn->len == 2 && memcmp(ts_str_flatten(alpn), "h2", 2) == 0;
  ts_str_drop(alpn);
  if (!ok) {
    ts_watch_drop(watch);
    tsi_promise_settle_error(c->out,
                             "the server did not choose HTTP/2 over ALPN");
    return;
  }
  void *h = ts_http2_new(watch, c->authority);
  ts_watch_drop(watch);
  tsi_promise_settle_ptr(c->out, h);
}

TsPromise *ts_http2_session_of(TsPromise *sock, TsString *authority) {
  TsPromise *out = tsi_promise_for(&ts_elem_http2);
  SessionCtx *c = malloc(sizeof *c);
  if (!c) trap("out of memory starting an HTTP/2 session");
  c->out = out;
  ts_promise_dup(out);
  c->sock = sock;
  ts_promise_dup(sock);
  c->authority = authority;
  ts_str_dup(authority);
  tsi_promise_continue(sock, session_settled, c, session_ctx_free);
  return out;
}

// ---------------------------------------------------------------- the server
//
// The server half is its own accept loop over the TLS listener rather than an
// arm of `runtime/http.c`'s connection machinery. There is nothing to share:
// that file's connection is an HTTP/1.1 parse buffer, a keep-alive rule and a
// chunked writer, none of which HTTP/2 has. What the two do share is the
// handler and the two objects it takes and answers, and those come through
// `http.h` so there is one `Request` and one `Response` in this runtime.

struct H2Server {
  int32_t rc;
  int32_t kind;
  // The listener and the context every connection it accepts is wrapped in.
  void *listener;
  void *ctx;
  // The handler, as the closure object rather than a copy of its fields: a
  // helper borrows its arguments and dups whatever it keeps.
  void *handler;
  TsPromise *done;
  int32_t closed;
};

void ts_http2_server_dup(void *p) {
  H2Server *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a server whose count is already negative", s);
  if (s->kind != TS_OBJ_HTTP2SRV)
    rc_fail("dup of a server with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_http2_server_drop(void *p) {
  H2Server *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a server whose count is already negative", s);
  if (s->kind != TS_OBJ_HTTP2SRV)
    rc_fail("drop of a server with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  if (s->listener) ts_watch_drop(s->listener);
  if (s->ctx) ts_tlsctx_drop(s->ctx);
  if (s->handler) ts_closure_drop(s->handler);
  if (s->done) ts_promise_drop(s->done);
  ts_free(s, (int64_t)sizeof(H2Server));
}

TS_ELEM_OPS(ts_elem_http2srv, void, ts_http2_server_dup, ts_http2_server_drop);

static H2Stream *stream_open(TsHttp2 *h, int32_t id) {
  H2Stream *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory accepting an HTTP/2 request");
  s->id = id;
  s->next = h->streams;
  h->streams = s;
  return s;
}

static int on_begin_headers(nghttp2_session *session,
                            const nghttp2_frame *frame, void *user) {
  (void)session;
  TsHttp2 *h = user;
  if (frame->hd.type != NGHTTP2_HEADERS
      || frame->headers.cat != NGHTTP2_HCAT_REQUEST) {
    return 0;
  }
  stream_open(h, frame->hd.stream_id);
  return 0;
}

static char *dup_bytes(const uint8_t *p, size_t n) {
  char *out = malloc(n + 1);
  if (!out) trap("out of memory reading an HTTP/2 request");
  memcpy(out, p, n);
  out[n] = 0;
  return out;
}

// `:method` and `:path` are what the `Request` is built from; everything else
// goes on it as a header, and the other pseudo-headers are the connection's
// rather than the request's.
static int on_request_header(nghttp2_session *session,
                             const nghttp2_frame *frame, const uint8_t *name,
                             size_t namelen, const uint8_t *value,
                             size_t valuelen, uint8_t flags, void *user) {
  (void)session;
  (void)flags;
  TsHttp2 *h = user;
  H2Stream *s = stream_of(h, frame->hd.stream_id);
  if (!s) return 0;
  if (namelen == 7 && memcmp(name, ":method", 7) == 0) {
    free(s->method);
    s->method = dup_bytes(value, valuelen);
    return 0;
  }
  if (namelen == 5 && memcmp(name, ":path", 5) == 0) {
    free(s->path);
    s->path = dup_bytes(value, valuelen);
    return 0;
  }
  if (namelen == 7 && memcmp(name, ":scheme", 7) == 0) {
    free(s->scheme);
    s->scheme = dup_bytes(value, valuelen);
    return 0;
  }
  if (namelen == 10 && memcmp(name, ":authority", 10) == 0) {
    free(s->authority);
    s->authority = dup_bytes(value, valuelen);
    return 0;
  }
  if (namelen && name[0] == ':') return 0;
  if (!s->res) s->res = tsi_msg_new_request("GET", 3, "/", 1);
  tsi_msg_set_header(s->res, (const char *)name, namelen, (const char *)value,
                     valuelen);
  return 0;
}

static int on_request_data(nghttp2_session *session, uint8_t flags,
                           int32_t stream_id, const uint8_t *data, size_t len,
                           void *user) {
  (void)session;
  (void)flags;
  TsHttp2 *h = user;
  H2Stream *s = stream_of(h, stream_id);
  if (!s) return 0;
  if (s->in_len + len > s->in_cap) {
    size_t next = s->in_cap ? s->in_cap * 2 : 4096;
    while (next < s->in_len + len) next *= 2;
    char *p = realloc(s->in, next);
    if (!p) return NGHTTP2_ERR_CALLBACK_FAILURE;
    s->in = p;
    s->in_cap = next;
  }
  memcpy(s->in + s->in_len, data, len);
  s->in_len += len;
  return 0;
}

// The response body, which nghttp2 pulls rather than being handed so that it
// can frame and flow-control it.
// One chunk of a streamed response body, pulled and handed to nghttp2 when it
// arrives. The stream is named by its id rather than held, because the client
// may reset it while the pull is out.
typedef struct {
  TsHttp2 *h;
  int32_t id;
  TsPromise *promise;
} Pulling;

static void pulling_drop(void *p) {
  Pulling *w = p;
  ts_promise_drop(w->promise);
  ts_http2_drop(w->h);
  free(w);
}

static void pull_settled(void *p);

// Asks the source for the next chunk, unless one is already outstanding. The
// next is asked for only when nghttp2 has run out, so a peer that reads slowly
// slows the source rather than filling this process with what it has not read:
// the flow-control window is what holds it back.
static void stream_pull(TsHttp2 *h, H2Stream *s) {
  if (!s->src || s->pulling || s->src_done) return;
  Pulling *w = calloc(1, sizeof *w);
  if (!w) trap("out of memory reading a response body");
  TsPromise *p = ts_stream_read(s->src);
  ts_http2_dup(h);
  w->h = h;
  w->id = s->id;
  w->promise = p;
  s->pulling = 1;
  tsi_promise_continue(p, pull_settled, w, pulling_drop);
}

static ssize_t answer_read(nghttp2_session *session, int32_t stream_id,
                           uint8_t *buf, size_t length, uint32_t *data_flags,
                           nghttp2_data_source *source, void *user) {
  (void)session;
  (void)stream_id;
  H2Stream *s = source->ptr;
  size_t left = s->out_len - s->out_off;
  size_t n = left < length ? left : length;
  if (n) memcpy(buf, s->out + s->out_off, n);
  s->out_off += n;
  if (s->out_off < s->out_len) return (ssize_t)n;
  // A body that was bytes is finished when its bytes are gone.
  if (!s->src) {
    *data_flags |= NGHTTP2_DATA_FLAG_EOF;
    return (ssize_t)n;
  }
  if (s->src_done) {
    *data_flags |= NGHTTP2_DATA_FLAG_EOF;
    return (ssize_t)n;
  }
  // Nothing in hand and more to come. Answering zero here would be read as the
  // end of the body, so the frame is deferred instead and the chunk that
  // arrives is what resumes it. Bytes already copied go out now.
  if (n) return (ssize_t)n;
  stream_pull(user, s);
  return NGHTTP2_ERR_DEFERRED;
}

static void pull_settled(void *p) {
  Pulling *w = p;
  TsHttp2 *h = w->h;
  H2Stream *s = stream_of(h, w->id);
  if (!s) return;
  s->pulling = 0;
  if (tsi_promise_state(w->promise) == 2) {
    // The source failed part way. The head has gone and no length was ever
    // declared, so there is no status left to change: resetting the stream is
    // what tells the peer the body it was reading is not all there.
    s->src_done = 1;
    nghttp2_submit_rst_stream(h->session, NGHTTP2_FLAG_NONE, s->id,
                              NGHTTP2_INTERNAL_ERROR);
    pump(h);
    return;
  }
  if (ts_stream_read_done(w->promise)) {
    s->src_done = 1;
  } else {
    uint64_t bits = ts_promise_take_value(w->promise);
    TsArray *a = NULL;
    memcpy(&a, &bits, sizeof a);
    if (!a) {
      s->src_done = 1;
    } else {
      free(s->out);
      s->out = malloc((size_t)a->len ? (size_t)a->len : 1);
      if (!s->out) trap("out of memory answering an HTTP/2 request");
      memcpy(s->out, a->data, (size_t)a->len);
      s->out_len = (size_t)a->len;
      s->out_off = 0;
      ts_array_drop(a);
    }
  }
  nghttp2_session_resume_data(h->session, s->id);
  pump(h);
}

// The answer on the wire: the status, whatever the handler set, and the body.
static void submit_answer(TsHttp2 *h, H2Stream *s, TsMessage *res) {
  char status[8];
  int slen = snprintf(status, sizeof status, "%d", tsi_msg_status(res));
  int32_t extra = tsi_msg_header_count(res);
  size_t nvn = 2 + (size_t)extra;
  nghttp2_nv *nv = calloc(nvn, sizeof *nv);
  if (!nv) trap("out of memory answering an HTTP/2 request");
  size_t at = 0;
  nv[at].name = (uint8_t *)(uintptr_t) ":status";
  nv[at].namelen = 7;
  nv[at].value = (uint8_t *)status;
  nv[at].valuelen = (size_t)slen;
  nv[at].flags = NGHTTP2_NV_FLAG_NO_COPY_NAME;
  at++;
  for (int32_t i = 0; i < extra; i++) {
    const char *n, *v;
    size_t nl, vl;
    tsi_msg_header_at(res, i, &n, &nl, &v, &vl);
    nv[at].name = (uint8_t *)(uintptr_t)n;
    nv[at].namelen = nl;
    nv[at].value = (uint8_t *)(uintptr_t)v;
    nv[at].valuelen = vl;
    nv[at].flags = NGHTTP2_NV_FLAG_NONE;
    at++;
  }
  size_t blen = 0;
  const char *body = tsi_msg_body(res, &blen);
  TsStream *src = tsi_msg_streamed(res) ? tsi_msg_stream(res) : NULL;
  char clen[24];
  // A stream declares no length, for the reason a chunked HTTP/1 answer does
  // not: nobody knows it yet. HTTP/2 needs no framing for that, the END_STREAM
  // flag being what says the body is over.
  if (!src) {
    int cl = snprintf(clen, sizeof clen, "%zu", blen);
    nv[at].name = (uint8_t *)(uintptr_t) "content-length";
    nv[at].namelen = 14;
    nv[at].value = (uint8_t *)clen;
    nv[at].valuelen = (size_t)cl;
    nv[at].flags = NGHTTP2_NV_FLAG_NO_COPY_NAME;
    at++;
  }

  if (!src && blen) {
    s->out = malloc(blen);
    if (!s->out) trap("out of memory answering an HTTP/2 request");
    memcpy(s->out, body, blen);
    s->out_len = blen;
    s->out_off = 0;
  }
  if (src) {
    ts_stream_dup(src);
    if (s->src) ts_stream_drop(s->src);
    s->src = src;
  }
  // Held until nghttp2 has read the body out, which is also what keeps the
  // header slices above valid: they point into this response.
  ts_msg_dup(res);
  if (s->answer) ts_msg_drop(s->answer);
  s->answer = res;
  nghttp2_data_provider2 provider;
  provider.source.ptr = s;
  provider.read_callback = answer_read;
  int has_body = src != NULL || blen != 0;
  nghttp2_submit_response2(h->session, s->id, nv, at, has_body ? &provider : NULL);
  free(nv);
  // The first chunk is asked for now rather than when nghttp2 first defers,
  // so the body starts arriving without waiting for a round trip.
  if (src) stream_pull(h, s);
  pump(h);
}

// A status and nothing else, for a handler that answered nothing this can
// send.
static void submit_status(TsHttp2 *h, H2Stream *s, int32_t status) {
  char code[8];
  int n = snprintf(code, sizeof code, "%d", status);
  nghttp2_nv nv = {(uint8_t *)(uintptr_t) ":status", (uint8_t *)code, 7,
                   (size_t)n, NGHTTP2_NV_FLAG_NO_COPY_NAME};
  nghttp2_submit_response2(h->session, s->id, &nv, 1, NULL);
  pump(h);
}

// What is put on the wire for whatever the handler answered.
static void answer_with(TsHttp2 *h, H2Stream *s, TsMessage *res) {
  if (!res) {
    submit_status(h, s, 500);
    return;
  }
  submit_answer(h, s, res);
}

// What a stream holds while it waits for a handler's promise. The stream is
// named by its id rather than held, because the client may reset it while the
// handler is out.
typedef struct {
  TsHttp2 *h;
  int32_t id;
  TsPromise *promise;
} Waiting;

static void waiting_drop(void *p) {
  Waiting *w = p;
  ts_promise_drop(w->promise);
  ts_http2_drop(w->h);
  free(w);
}

static void answer_settled(void *p) {
  Waiting *w = p;
  H2Stream *s = stream_of(w->h, w->id);
  if (!s) return;
  if (tsi_promise_state(w->promise) == 2) {
    // The reason is taken and let go: a handler that threw is a 500 and the
    // error itself has nowhere to go on this wire.
    void *err = ts_promise_take_error(w->promise);
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
    submit_status(w->h, s, 500);
    return;
  }
  uint64_t v = ts_promise_take_value(w->promise);
  TsMessage *res = NULL;
  memcpy(&res, &v, sizeof res);
  answer_with(w->h, s, res);
  if (res) ts_msg_drop(res);
}

// The request is complete. The handler runs here, and what it answers goes on
// the wire now or when its promise settles.
static void dispatch(TsHttp2 *h, H2Stream *s) {
  H2Server *srv = h->server;
  const TsClosureRef *fn = srv ? srv->handler : NULL;
  if (!fn) {
    submit_status(h, s, 500);
    return;
  }
  TsMessage *req = s->res;
  if (req) {
    ts_msg_dup(req);
  } else {
    req = tsi_msg_new_request("GET", 3, "/", 1);
  }
  const char *path = s->path ? s->path : "/";
  char *absolute = NULL;
  if (path[0] == '/' && s->authority) {
    const char *scheme = s->scheme ? s->scheme : "https";
    size_t n = strlen(scheme) + 3 + strlen(s->authority) + strlen(path);
    absolute = malloc(n + 1);
    if (absolute) snprintf(absolute, n + 1, "%s://%s%s", scheme, s->authority, path);
  }
  tsi_msg_set_line(req, s->method ? s->method : "GET", absolute ? absolute : path);
  free(absolute);
  if (s->in_len) {
    tsi_msg_take_body(req, s->in, (int64_t)s->in_len);
    s->in = NULL;
    s->in_len = 0;
    s->in_cap = 0;
  }
  void *(*f)(void *, void *, int64_t) = (void *(*)(void *, void *, int64_t))fn->code;
  void *answer = f(fn->env, req, 1);
  ts_msg_drop(req);
  if (!answer) {
    submit_status(h, s, 500);
    return;
  }
  if (((const TsCounted *)answer)->kind == TS_OBJ_PROMISE) {
    Waiting *w = malloc(sizeof *w);
    if (!w) trap("out of memory answering an HTTP/2 request");
    w->h = h;
    ts_http2_dup(h);
    w->id = s->id;
    w->promise = answer;
    tsi_promise_continue(answer, answer_settled, w, waiting_drop);
    return;
  }
  answer_with(h, s, answer);
  ts_msg_drop(answer);
}

static int on_frame_recv(nghttp2_session *session, const nghttp2_frame *frame,
                         void *user) {
  (void)session;
  TsHttp2 *h = user;
  if (frame->hd.type != NGHTTP2_HEADERS && frame->hd.type != NGHTTP2_DATA) {
    return 0;
  }
  if (!(frame->hd.flags & NGHTTP2_FLAG_END_STREAM)) return 0;
  H2Stream *s = stream_of(h, frame->hd.stream_id);
  if (s) dispatch(h, s);
  return 0;
}

// A server's stream close settles nothing: there is no promise waiting on it,
// only the state this side was keeping.
static int on_server_stream_close(nghttp2_session *session, int32_t stream_id,
                                  uint32_t error_code, void *user) {
  (void)session;
  (void)error_code;
  TsHttp2 *h = user;
  H2Stream *s = stream_of(h, stream_id);
  if (!s) return 0;
  stream_unlink(h, s);
  stream_free(s);
  return 0;
}

// One connection, once its handshake has chosen `h2`.
static void serve_connection(H2Server *srv, void *watch) {
  nghttp2_session_callbacks *cb = NULL;
  if (nghttp2_session_callbacks_new(&cb) != 0) return;
  nghttp2_session_callbacks_set_on_begin_headers_callback(cb, on_begin_headers);
  nghttp2_session_callbacks_set_on_header_callback(cb, on_request_header);
  nghttp2_session_callbacks_set_on_data_chunk_recv_callback(cb, on_request_data);
  nghttp2_session_callbacks_set_on_frame_recv_callback(cb, on_frame_recv);
  nghttp2_session_callbacks_set_on_stream_close_callback(cb,
                                                        on_server_stream_close);
  TsHttp2 *h = ts_alloc((int64_t)sizeof(TsHttp2));
  memset(h, 0, sizeof *h);
  h->rc = 1;
  h->kind = TS_OBJ_HTTP2;
  int rv = nghttp2_session_server_new(&h->session, cb, h);
  nghttp2_session_callbacks_del(cb);
  if (rv != 0) {
    ts_free(h, (int64_t)sizeof(TsHttp2));
    return;
  }
  h->watch = watch;
  ts_watch_dup(watch);
  h->server = srv;
  ts_http2_server_dup(srv);
  h->inbuf = ts_array_new(1, 16384, NULL);
  h->outbuf = ts_array_new(1, 16384, NULL);
  nghttp2_settings_entry iv[] = {
      {NGHTTP2_SETTINGS_MAX_CONCURRENT_STREAMS, 100},
      {NGHTTP2_SETTINGS_INITIAL_WINDOW_SIZE, 1 << 20},
  };
  nghttp2_submit_settings(h->session, NGHTTP2_FLAG_NONE, iv, 2);
  pump(h);
  // The read `pump` started holds the session up; this hands over the
  // reference that made it.
  ts_http2_drop(h);
}

// The accept loop: one connection taken, and the next started as soon as it
// has been.
typedef struct {
  H2Server *srv;
  TsPromise *p;
} Accepting;

static void accepting_drop(void *p) {
  Accepting *a = p;
  ts_promise_drop(a->p);
  ts_http2_server_drop(a->srv);
  free(a);
}

static void accept_next(H2Server *srv);

static void accepted(void *p) {
  Accepting *a = p;
  H2Server *srv = a->srv;
  if (srv->closed) return;
  if (tsi_promise_state(a->p) == 1) {
    uint64_t v = ts_promise_take_value(a->p);
    void *watch = NULL;
    memcpy(&watch, &v, sizeof watch);
    TsString *alpn = ts_tls_alpn(watch);
    int ok = alpn->len == 2 && memcmp(ts_str_flatten(alpn), "h2", 2) == 0;
    ts_str_drop(alpn);
    // A client that would not speak HTTP/2 gets nothing: there is no status
    // line to send down a connection that never agreed a protocol.
    if (ok) serve_connection(srv, watch);
    ts_watch_drop(watch);
  }
  // A failed handshake is one client's problem and not the server's, so the
  // next one is accepted either way.
  accept_next(srv);
}

static void accept_next(H2Server *srv) {
  if (srv->closed) return;
  TsPromise *p = ts_tls_accept(srv->listener, srv->ctx);
  Accepting *a = malloc(sizeof *a);
  if (!a) trap("out of memory accepting an HTTP/2 connection");
  a->srv = srv;
  ts_http2_server_dup(srv);
  a->p = p;
  ts_promise_dup(p);
  tsi_promise_continue(p, accepted, a, accepting_drop);
  ts_promise_drop(p);
}

// `http2.serve`, whose handler is `http.serve`'s: a request in, a response or
// a promise of one out. A program that serves HTTP/1.1 changes the import.
void *ts_http2_serve(void *listener, void *ctx, void *handler) {
  H2Server *srv = ts_alloc((int64_t)sizeof(H2Server));
  memset(srv, 0, sizeof *srv);
  srv->rc = 1;
  srv->kind = TS_OBJ_HTTP2SRV;
  srv->listener = listener;
  ts_watch_dup(listener);
  srv->ctx = ctx;
  ts_tlsctx_dup(ctx);
  if (handler) {
    ts_obj_dup(handler);
    srv->handler = handler;
  }
  srv->done = ts_promise_new_of(NULL);
  accept_next(srv);
  return srv;
}

// The promise a program awaits to stay up, which settles when the server is
// closed and never otherwise.
TsPromise *ts_http2_server_done(H2Server *srv) {
  ts_promise_dup(srv->done);
  return srv->done;
}

TsPromise *ts_http2_server_close(H2Server *srv) {
  TsPromise *p = tsi_promise_for_void();
  if (!srv->closed) {
    srv->closed = 1;
    TsPromise *shut = ts_socket_close(srv->listener);
    ts_promise_drop(shut);
    tsi_promise_settle_void(srv->done);
  }
  tsi_promise_settle_void(p);
  return p;
}

double ts_http2_server_port(H2Server *srv) {
  return ts_watch_port(srv->listener);
}

// `http2.getPackedSettings`, which is six bytes an entry: a big-endian id and
// a big-endian value.
//
// The entries are settled by the compiler, which reads the names where they
// are written and hands over one value per entry in id order, so there is no
// object to walk here and no name to recognise. What crosses with each value
// is the range node accepts for it and the name the program wrote, which is
// what the message needs; `crates/tsllvm/src/api/http2.rs` holds both, and holding them
// again here would be the second list that predicate exists to prevent.
TsArray *ts_http2_settings_new(double count) {
  return ts_array_new(1, (int64_t)count * 6, NULL);
}

void ts_http2_settings_put(TsArray *buf, double at, double id, double value,
                           double min, double max, TsString *name) {
  // Node truncates rather than rejecting a fraction: `{ headerTableSize: 1.5 }`
  // packs the one. The range is checked against the value as written, so 1.5
  // under a floor of 16384 is still out of range.
  if (!(value >= min) || !(value <= max)) {
    TsString *shown = ts_num_to_str(value);
    char msg[160];
    snprintf(msg, sizeof msg, "Invalid value for setting \"%s\": %s",
             tsi_bytes(name), tsi_bytes(shown));
    ts_str_drop(shown);
    tsi_throw_named("RangeError", msg);
  }
  uint8_t *p = (uint8_t *)buf->data + (size_t)at * 6;
  uint16_t i = (uint16_t)id;
  uint32_t v = (uint32_t)value;
  p[0] = (uint8_t)(i >> 8);
  p[1] = (uint8_t)i;
  p[2] = (uint8_t)(v >> 24);
  p[3] = (uint8_t)(v >> 16);
  p[4] = (uint8_t)(v >> 8);
  p[5] = (uint8_t)v;
}
