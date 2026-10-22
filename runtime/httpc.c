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
#include "emitter.h"
#include "except.h"
#include "http.h"
#include "message.h"
#include "net.h"
#include "stream.h"
#include "text.h"
#include "url.h"

#include "picohttpparser.h"

#include <math.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdio.h>
#include <sys/socket.h>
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
//
// Node's `http.Agent`: a set of idle connections keyed by origin, and the
// policy over them. `globalAgent` is the one every request shares, one per
// module the way node keeps two, and `new Agent({...})` makes another with
// node's defaults for one, which are not the global's: since node 19 the
// global keeps connections alive and a fresh agent does not.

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

// One origin's count of connections in use and the requests waiting for one,
// which is what `maxSockets` bounds.
typedef struct HcOrigin {
  struct HcOrigin *next;
  char *key;
  int32_t active;
  struct HcReq *queue_head;
  struct HcReq *queue_tail;
} HcOrigin;

typedef struct HcAgent {
  int32_t rc;
  int32_t kind;
  // Whether an idle connection is kept for the next request, and the TCP
  // keep-alive delay set on the ones that are.
  int32_t keep_alive;
  double keep_alive_msecs;
  // Bounds: connections in use per origin, idle ones kept in all, and in
  // use in all. Infinity is no bound, which is node's default for two.
  double max_sockets;
  double max_free;
  double max_total;
  // The idle time on a pooled connection, which `timeout` on a request
  // defaults to, and 0 for none.
  double timeout;
  // `lifo` takes the connection most recently returned, `fifo` the one idle
  // longest.
  int32_t fifo;
  int32_t secure;
  HcConn *idle;
  int32_t idle_n;
  int32_t active_n;
  HcOrigin *origins;
} HcAgent;

static void hc_shut(void *watch) {
  TsPromise *p = ts_socket_close(watch);
  ts_promise_drop(p);
  ts_watch_drop(watch);
}

void ts_agent_dup(void *p) {
  HcAgent *a = p;
  if (!a || a->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (a->rc < 0) rc_fail("dup of an Agent whose count is negative", a);
  if (a->kind != TS_OBJ_AGENT) rc_fail("dup of an Agent with a corrupt kind, probably freed", a);
#endif
  a->rc++;
}

static void hc_agent_free(HcAgent *a) {
  while (a->idle) {
    HcConn *c = a->idle;
    a->idle = c->next;
    hc_shut(c->watch);
    free(c->key);
    free(c);
  }
  while (a->origins) {
    HcOrigin *o = a->origins;
    a->origins = o->next;
    free(o->key);
    free(o);
  }
  free(a);
}

void ts_agent_drop(void *p) {
  HcAgent *a = p;
  if (!a || a->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (a->rc < 0) rc_fail("drop of an Agent whose count is negative", a);
  if (a->kind != TS_OBJ_AGENT) rc_fail("drop of an Agent with a corrupt kind, probably freed", a);
#endif
  if (--a->rc > 0) return;
  hc_agent_free(a);
}

TS_ELEM_OPS(ts_elem_agent, void, ts_agent_dup, ts_agent_drop);

static HcAgent *hc_agent_alloc(int32_t secure) {
  HcAgent *a = calloc(1, sizeof *a);
  if (!a) trap("out of memory making an Agent");
  a->rc = 1;
  a->kind = TS_OBJ_AGENT;
  a->keep_alive_msecs = 1000;
  a->max_sockets = (double)INFINITY;
  a->max_free = 256;
  a->max_total = (double)INFINITY;
  a->secure = secure;
  return a;
}

// `new Agent()`: node's defaults for one made by a program.
HcAgent *ts_agent_new(void) { return hc_agent_alloc(0); }

// `http.globalAgent` and `https.globalAgent`, made on first use and kept for
// the thread: node's keep connections alive, since 19. Each worker has its
// own, as each of node's has: one shared pool had two threads taking the same
// idle connection, whose socket was registered with the other's loop.
static _Thread_local HcAgent *hc_globals[2];
static _Thread_local void *hc_tls_ctx;

static void hc_thread_finish(void) {
  for (int k = 0; k < 2; k++) {
    if (hc_globals[k]) hc_agent_free(hc_globals[k]);
    hc_globals[k] = NULL;
  }
  if (hc_tls_ctx) ts_tlsctx_drop(hc_tls_ctx);
  hc_tls_ctx = NULL;
}

HcAgent *ts_agent_global(int32_t secure) {
  HcAgent *a = hc_globals[secure ? 1 : 0];
  if (!a) {
    tsi_thread_finisher(hc_thread_finish);
    a = hc_agent_alloc(secure);
    a->rc = TS_RC_PERSISTENT;
    a->keep_alive = 1;
    hc_globals[secure ? 1 : 0] = a;
  }
  return a;
}

int32_t ts_agent_keep_alive(HcAgent *a) { return a->keep_alive; }
void ts_agent_set_keep_alive(HcAgent *a, int32_t on) { a->keep_alive = on; }
double ts_agent_keep_alive_msecs(HcAgent *a) { return a->keep_alive_msecs; }
void ts_agent_set_keep_alive_msecs(HcAgent *a, double ms) { a->keep_alive_msecs = ms; }
double ts_agent_max_sockets(HcAgent *a) { return a->max_sockets; }
void ts_agent_set_max_sockets(HcAgent *a, double n) { a->max_sockets = n; }
double ts_agent_max_free(HcAgent *a) { return a->max_free; }
void ts_agent_set_max_free(HcAgent *a, double n) { a->max_free = n; }
double ts_agent_max_total(HcAgent *a) { return a->max_total; }
void ts_agent_set_max_total(HcAgent *a, double n) { a->max_total = n; }
double ts_agent_timeout(HcAgent *a) { return a->timeout; }
void ts_agent_set_timeout(HcAgent *a, double ms) { a->timeout = ms; }
TsString *ts_agent_scheduling(HcAgent *a) { return ts_str_new_lit(a->fifo ? "fifo" : "lifo"); }
TsString *ts_agent_protocol(HcAgent *a) { return ts_str_new_lit(a->secure ? "https:" : "http:"); }
double ts_agent_default_port(HcAgent *a) { return a->secure ? 443 : 80; }

void ts_agent_set_scheduling(HcAgent *a, TsString *which) {
  const char *w = tsi_cstr(which);
  if (strcmp(w, "fifo") == 0) a->fifo = 1;
  else if (strcmp(w, "lifo") == 0) a->fifo = 0;
  else tsi_throw_named("TypeError", "The \"scheduling\" option is one of \"lifo\" and \"fifo\"");
}

// `agent.destroy()`: the idle connections close now, and the ones in use are
// not kept once their request is done.
void ts_agent_destroy(HcAgent *a) {
  while (a->idle) {
    HcConn *c = a->idle;
    a->idle = c->next;
    hc_shut(c->watch);
    free(c->key);
    free(c);
  }
  a->idle_n = 0;
}

// A connection for this origin, or NULL. The reference travels to the caller.
static void *hc_take(HcAgent *a, const char *key) {
  HcConn **at = &a->idle;
  HcConn **found = NULL;
  while (*at) {
    if (strcmp((*at)->key, key) == 0) {
      found = at;
      // Most recently returned first unless `fifo` asked for the one that
      // has waited longest, which is the last on the list.
      if (!a->fifo) break;
    }
    at = &(*at)->next;
  }
  if (!found) return NULL;
  HcConn *c = *found;
  *found = c->next;
  a->idle_n--;
  void *w = c->watch;
  free(c->key);
  free(c);
  tsi_watch_unpark(w);
  return w;
}

// An idle connection's peer closed it, or said something nobody asked for,
// and either way it cannot carry another request: node's agent drops a free
// socket on its `close`. Without this a connection the server had closed
// stayed in the pool, a descriptor and its socket, until a request tried it
// or the program ended.
static void hc_idle_gone(void *ctx, TsWatch *w) {
  HcAgent *a = ctx;
  for (HcConn **at = &a->idle; *at; at = &(*at)->next) {
    HcConn *c = *at;
    if (c->watch != w) continue;
    *at = c->next;
    a->idle_n--;
    free(c->key);
    free(c);
    hc_shut(w);
    return;
  }
}

// Keeping a connection the server said it would hold open. The reference is
// handed over.
//
// An idle socket is parked rather than read, registered without keeping the
// loop up, so the pool does not keep a program alive and still hears its peer
// close. What it does keep is a descriptor, which is why there is a bound: a client talking to many origins would otherwise hold one per origin
// for as long as it ran.
static void hc_keep(HcAgent *a, const char *key, void *watch) {
  if (!a->keep_alive || !(a->max_free > 0)) {
    hc_shut(watch);
    return;
  }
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
  c->next = a->idle;
  a->idle = c;
  a->idle_n++;
  tsi_watch_park(watch, hc_idle_gone, a);
  while ((double)a->idle_n > a->max_free) {
    // The oldest, which is the one at the end.
    HcConn **at = &a->idle;
    while ((*at)->next) at = &(*at)->next;
    HcConn *old = *at;
    *at = NULL;
    a->idle_n--;
    hc_shut(old->watch);
    free(old->key);
    free(old);
  }
}

static HcOrigin *hc_origin(HcAgent *a, const char *key) {
  for (HcOrigin *o = a->origins; o; o = o->next) {
    if (strcmp(o->key, key) == 0) return o;
  }
  HcOrigin *o = calloc(1, sizeof *o);
  char *k = o ? strdup(key) : NULL;
  if (!o || !k) trap("out of memory keying a connection pool");
  o->key = k;
  o->next = a->origins;
  a->origins = o;
  return o;
}

// --------------------------------------------------------------- the request

// How a connection is opened, as a pointer rather than as a call by name. See
// the note at the top of this file.
typedef TsPromise *(*HcOpen)(const char *host, int32_t port, int32_t secure,
                             void *user);

typedef struct HcReq {
  int32_t rc;
  // Program-visible as `http.ClientRequest`, which is the same object under
  // node's own surface: `fetch` settles a promise and this emits, and nothing
  // else about it differs.
  int32_t kind;
  TsPromise *out;
  // Where the answer goes when it is not a promise. A request the program was
  // handed reports through these, and `hc_hand_over` and `hc_fail` are the two
  // places that choose.
  TsListener *on_response;
  TsListener *on_error;
  // Whether `end` has been called, so that a second is a no-op rather than a
  // second request.
  int32_t sent;
  // The body a program wrote with `write`, held until `end` sends it.
  TsArray *pending_body;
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
  // A body pulled a chunk at a time and framed as it goes, which is what makes
  // a large upload not a large allocation. One reference, held for as long as
  // there is more to send.
  TsStream *body_stream;
  // Whether the terminating chunk has gone, so the head is followed by reads
  // rather than by another pull.
  int32_t upload_done;
  // Whether the body carried a media type of its own, which only a
  // `URLSearchParams` does.
  int32_t form;
  // The signal that may cancel this, one reference, and whether it is being
  // watched. A request in flight is a chain of promise continuations rather
  // than a task, so the signal tells it rather than cancelling a frame.
  TsSignal *signal;
  int32_t watching;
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

  // The response, held for as long as this is still filling its body. It is
  // handed to the caller when the head parses, which is what node does: a
  // `fetch` settles on the head and the body arrives afterwards, so a program
  // that reads `res.body` sees the chunks as they land rather than a stream
  // over bytes that were all buffered first.
  //
  // The message holds this request as its filler, borrowed, and the reference
  // going the other way is the one that keeps both alive until the body ends.
  int32_t handed;
  // Whether the message is still pointing at this request as its filler.
  //
  // The hand-over takes a reference for that pointer and this is what says it
  // is still owed. Without it the request is freed the moment no chained step
  // holds one, which is exactly what a body the consumer has paused looks
  // like: nothing is outstanding, the request goes, its reference to the
  // message goes with it, and freeing the message detaches the stream from the
  // source that was about to fill it. What that produced was not a crash but a
  // silence, which is worse: the reads stopped and nothing ever restarted
  // them.
  int32_t filling;
  // The stream the program took, borrowed: the message owns it.
  TsStream *sink;
  // Whether the consumer has said it wants no more, and how much of the body
  // has been delivered.
  int32_t paused;
  // Whether a socket read is outstanding, so that one is started and no more.
  //
  // The socket layer allows one operation per direction and refuses the second
  // by name, and there are two places a read starts: after one settles, and
  // when a consumer that had stopped asks again. The second can fire from
  // inside the first, a queued chunk being handed straight to a waiting reader
  // while the settle is still on the stack, so without this the settle would
  // start a second read and get an error back. `runtime/http2.c` keeps the
  // same flag for the same reason.
  int32_t reading;
  int64_t got;
  // Whether a failure is reported in node's words or in this file's.
  //
  // Node's `fetch` rejects with `TypeError: fetch failed` whatever went wrong
  // and puts the detail on `cause`; node's `http.request` emits the real one,
  // `connect ECONNREFUSED 127.0.0.1:1`. A connection that could not be opened
  // carries the socket layer's error as that `cause`; a failure after it has
  // no error of its own to carry.
  int32_t wrapped;
  // Whether this connection came off the pool, which decides what an end of
  // stream before the head means: on a fresh connection the server hung up,
  // and on a reused one the keep-alive timer ran out between the last
  // response and this request, which is a retry rather than a failure.
  int32_t reused;
  // Where a redirect points, owned, or NULL.
  char *location;

  // Node's own client's options, each read where the request is made and
  // applied when it is sent. `agent` is the pool this request's connection
  // comes from and goes back to, one reference, or NULL for `agent: false`,
  // a connection of the request's own that the head says to `close`; `keep`
  // is whether the head says keep-alive at all, which is the agent's policy.
  // `counted` says the origin's count of connections in use includes this
  // request, and `queue_next` links a request waiting for one. `send_host`
  // is `setHost`. `auth` is the
  // `Authorization` field `options.auth` writes, owned. `timeout` is the idle
  // time after which `timeout` fires, and `timer` the one armed for it.
  HcAgent *agent;
  int32_t counted;
  char counted_key[320];
  // `destroy` was called, and `finish` has fired: the two readings node's
  // request has beside `sent`.
  int32_t destroyed;
  int32_t finished;
  // `setNoDelay` and `setSocketKeepAlive`, kept until the connection is
  // open where they were called before it was.
  int32_t no_delay_set;
  int32_t no_delay;
  int32_t keep_alive_set;
  int32_t keep_alive_on;
  double keep_alive_delay;
  int32_t queued;
  struct HcReq *queue_next;
  int32_t keep;
  int32_t send_host;
  // Whether the `Host` row in `headers` is the one this client added, so
  // `setHost: false` can take it out and a redirect can rewrite it.
  int32_t host_added;
  TsString *auth;
  double timeout;
  TsPromise *timer;
  TsListener *on_timeout;
  TsListener *on_close;
  TsListener *on_finish;
  // `https.request`'s own context and the name it verifies against, where the
  // options gave either; the shared client context otherwise. Owned.
  void *tls_ctx;
  TsString *servername;
  // A chunked body's trailer section, which the decoder leaves unconsumed,
  // gathered until its blank line so it is read into the response rather
  // than left on a connection the next request would read it off.
  char *trailer_buf;
  size_t trailer_len;
  int32_t trailing;
} HcReq;

static void hc_unwatch(HcReq *r) {
  if (!r->watching) return;
  r->watching = 0;
  tsi_signal_unwatch(r->signal, r);
}

static void hc_uncount(HcReq *r);

static void hc_timer_cancel(HcReq *r) {
  if (!r->timer) return;
  tsi_timer_cancel(r->timer);
  ts_promise_drop(r->timer);
  r->timer = NULL;
}

static void hc_req_free(HcReq *r) {
  tsi_listeners_free(&r->on_response);
  tsi_listeners_free(&r->on_error);
  tsi_listeners_free(&r->on_timeout);
  tsi_listeners_free(&r->on_close);
  tsi_listeners_free(&r->on_finish);
  hc_timer_cancel(r);
  hc_uncount(r);
  if (r->agent) ts_agent_drop(r->agent);
  if (r->auth) ts_str_drop(r->auth);
  if (r->tls_ctx) ts_tlsctx_drop(r->tls_ctx);
  if (r->servername) ts_str_drop(r->servername);
  if (r->pending_body) ts_array_drop(r->pending_body);
  hc_unwatch(r);
  if (r->signal) ts_signal_drop(r->signal);
  if (r->watch) ts_watch_drop(r->watch);
  if (r->out) ts_promise_drop(r->out);
  if (r->outbuf) ts_array_drop(r->outbuf);
  if (r->inbuf) ts_array_drop(r->inbuf);
  if (r->method) ts_str_drop(r->method);
  if (r->headers) ts_headers_drop(r->headers);
  if (r->body_str) ts_str_drop(r->body_str);
  if (r->body_bytes) ts_array_drop(r->body_bytes);
  if (r->body_stream) ts_stream_drop(r->body_stream);
  if (r->url) ts_str_drop(r->url);
  if (r->res) ts_msg_drop(r->res);
  free(r->buf);
  free(r->host);
  free(r->location);
  free(r->trailer_buf);
  free(r);
}

static void hc_dup(HcReq *r) { r->rc++; }

static void hc_drop(HcReq *r) {
  if (--r->rc > 0) return;
  hc_req_free(r);
}

static void hc_start(HcReq *r);
static void hc_use_agent(HcReq *r, HcAgent *a);
static void hc_apply_socket_options(HcReq *r);
static void hc_host_row(HcReq *r);

// A request that was waiting for a connection under `maxSockets` and is no
// longer waiting, because it got one or because it was given up on.
static void hc_unqueue(HcReq *r) {
  if (!r->queued || !r->agent) return;
  HcOrigin *o = hc_origin(r->agent, r->key);
  HcReq **at = &o->queue_head;
  while (*at && *at != r) at = &(*at)->queue_next;
  if (*at) {
    *at = r->queue_next;
    if (o->queue_tail == r) {
      o->queue_tail = NULL;
      for (HcReq *q = o->queue_head; q; q = q->queue_next) o->queue_tail = q;
    }
  }
  r->queued = 0;
  r->queue_next = NULL;
  hc_drop(r);
}

// The connection this request was counted under is no longer its own: the
// origin's count goes down and the request waiting longest for that origin,
// or for any origin where the bound was the total, starts.
static void hc_uncount(HcReq *r) {
  if (!r->counted) return;
  r->counted = 0;
  HcAgent *a = r->agent;
  if (!a) return;
  a->active_n--;
  HcOrigin *o = hc_origin(a, r->counted_key);
  if (o->active > 0) o->active--;
  HcReq *next = o->queue_head;
  if (!next) {
    for (HcOrigin *each = a->origins; each && !next; each = each->next) next = each->queue_head;
  }
  if (!next) return;
  hc_dup(next);
  hc_unqueue(next);
  hc_start(next);
  hc_drop(next);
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

// Whether this request still has anywhere to report to.
//
// Two answers rather than one, because the response is handed over before its
// body arrives: until then the caller's promise is what settles, and after it
// the body is. A request that has done both is finished and every callback
// still in flight for it returns at once.
static int hc_live(const HcReq *r) {
  return r->out != NULL || tsi_listening(r->on_response) ||
         tsi_listening(r->on_error) || (r->res != NULL && !r->body_done);
}

// The failure a caller sees, in the words the surface it was asked through
// would have used. See `wrapped` above.
//
// Where the response has already been handed over there is no promise left to
// reject, and the failure belongs to the body: whatever parked on it rejects
// and the stream it was feeding is told. A body that simply stopped is not a
// response that never came.
static void hc_fail(HcReq *r, const char *why);
static void hc_stop_filling(HcReq *r);
static void hc_listeners_done(HcReq *r);

// The signal fired. Everything in flight fails with the reason the program
// gave, which is the program's own `Error` rather than a message this file
// invents: `abort()` here requires a reason, because node's default and bun's
// disagree and there is no third that matches both.
static void hc_aborted(void *ctx) {
  HcReq *r = ctx;
  r->watching = 0;
  hc_unqueue(r);
  if (r->watch) {
    hc_shut(r->watch);
    r->watch = NULL;
  }
  hc_uncount(r);
  void *reason = ts_signal_reason(r->signal);
  if (r->out) {
    if (reason) {
      tsi_promise_reject_owned(r->out, reason);
    } else {
      tsi_promise_settle_error(r->out, "This operation was aborted");
    }
    ts_promise_drop(r->out);
    r->out = NULL;
    return;
  }
  // Node's own client reports it as an `error` carrying an `AbortError`: the
  // reason goes on that error's `cause` there, and there is no `cause` here,
  // so what the listener gets is the name and node's message.
  if (!r->wrapped && !r->handed && tsi_listening(r->on_error)) {
    if (reason && tsi_error_ops) tsi_error_ops->drop(reason);
    r->body_done = 1;
    hc_timer_cancel(r);
    tsi_emit_error(&r->on_error, tsi_error_named("AbortError", "The operation was aborted"));
    tsi_emit0(&r->on_close);
    hc_listeners_done(r);
    return;
  }
  // Past the hand-over, so the failure belongs to the body: whatever parked on
  // it rejects with the same reason, and the stream it was feeding is told.
  if (!r->res || r->body_done) {
    if (reason && tsi_error_ops) tsi_error_ops->drop(reason);
    return;
  }
  r->body_done = 1;
  TsStream *st = r->sink;
  r->sink = NULL;
  if (st) tsi_stream_fail(st, "This operation was aborted");
  TsMessage *res = r->res;
  r->res = NULL;
  tsi_msg_set_filler(res, NULL, NULL);
  if (reason) {
    tsi_msg_body_rejected(res, reason);
  } else {
    tsi_msg_body_failed(res, "This operation was aborted");
  }
  ts_msg_drop(res);
  hc_stop_filling(r);
}

// A request that has failed or finished is terminal, so the listeners go with
// it: a listener that captured the request it is on is a cycle, and this is
// what breaks it, exactly as a socket's `end` does.
static void hc_listeners_done(HcReq *r) {
  tsi_listeners_free(&r->on_response);
  tsi_listeners_free(&r->on_error);
  tsi_listeners_free(&r->on_timeout);
  tsi_listeners_free(&r->on_close);
  tsi_listeners_free(&r->on_finish);
}

static void hc_fail_caused(HcReq *r, const char *why, void *cause);

static void hc_fail(HcReq *r, const char *why) { hc_fail_caused(r, why, NULL); }

// `cause` is the error the socket layer made, handed over: `fetch` rejects
// with `fetch failed` and carries it as the `cause`, as node's does.
static void hc_fail_caused(HcReq *r, const char *why, void *cause) {
  hc_unwatch(r);
  hc_unqueue(r);
  if (r->watch) {
    hc_shut(r->watch);
    r->watch = NULL;
  }
  hc_uncount(r);
  if (r->out) {
    void *err = tsi_error_named("TypeError", r->wrapped ? "fetch failed" : why);
    if (err && cause) {
      tsi_error_set_cause(err, cause);
      cause = NULL;
    }
    if (cause && tsi_error_ops) tsi_error_ops->drop(cause);
    if (err) {
      tsi_promise_reject_owned(r->out, err);
    } else {
      tsi_promise_settle_error(r->out, why);
    }
    ts_promise_drop(r->out);
    r->out = NULL;
    return;
  }
  // Node's own surface reports a failure as an `error` event rather than as a
  // rejection, and a request that never got an answer has nothing else to
  // report through. A request whose response is already out is past this: its
  // failure belongs to the body below.
  if (cause && tsi_error_ops) tsi_error_ops->drop(cause);
  if (!r->handed && tsi_listening(r->on_error)) {
    r->body_done = 1;
    hc_timer_cancel(r);
    // The error is handed over rather than lent, which is what every other
    // emitter here does: `net.c` and `dgram.c` both pass `tsi_error_new`
    // straight in and let the listener keep what it wants. Dropping it after
    // releases a reference nobody took, which is a use after free the moment
    // a listener holds on to it.
    tsi_emit_error(&r->on_error, tsi_error_new(why));
    // `close` follows `error`, which is node's order for a request that
    // failed before it was answered.
    tsi_emit0(&r->on_close);
    hc_listeners_done(r);
    return;
  }
  if (!r->res || r->body_done) return;
  r->body_done = 1;
  TsStream *st = r->sink;
  r->sink = NULL;
  if (st) tsi_stream_fail(st, why);
  TsMessage *res = r->res;
  r->res = NULL;
  tsi_msg_set_filler(res, NULL, NULL);
  tsi_msg_body_failed(res, why);
  ts_msg_drop(res);
  // Last, because it may free `r`.
  hc_stop_filling(r);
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
    if (at) *at = tsi_utf8(r->body_str);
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
    // A stream declares no length, so one the caller wrote cannot agree with
    // it: node refuses the pair rather than choosing between them.
    if (r->body_stream && hc_fold_eq(name, nlen, "content-length")) {
      return "Request body length does not match content-length header";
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
// what `tests/extensions/fetch.ts` does.
static void hc_render(HcReq *r, const char *path, size_t path_len,
                      const char *query, size_t query_len) {
  TsArray *a = r->outbuf;
  a->len = 0;
  const char *m = tsi_bytes(r->method);
  hc_put(a, m, (size_t)r->method->len);
  hc_puts(a, " ");
  hc_put(a, path, path_len);
  if (query_len) hc_put(a, query, query_len);
  hc_puts(a, " HTTP/1.1\r\n");

  // The caller's `connection`, where they wrote one: `close` is how a program
  // asks for a socket that is not kept. Otherwise a `HEAD` gets `close`, which
  // is undici declining to keep a connection whose framing it never reads, and
  // everything else is kept.
  int32_t n = tsi_headers_count(r->headers);
  const char *conn = NULL;
  size_t conn_len = 0;
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(r->headers, i, &name, &nlen, &value, &vlen);
    if (hc_fold_eq(name, nlen, "connection")) {
      conn = value;
      conn_len = vlen;
    }
  }
  int head = r->method->len == 4 && memcmp(m, "HEAD", 4) == 0;
  const char *conn_text = conn ? NULL : (head || !r->keep ? "close" : "keep-alive");

  // `fetch` writes the connection's own fields before the program's, folded,
  // and `http.request` writes them after, capitalised. Neither order is
  // required by anything; both are what node does and both are visible to a
  // server that echoes what it was sent.
  if (r->wrapped) {
    hc_puts(a, "host: ");
    hc_puts(a, r->host);
    // The port only where it is not the scheme's, which is what the URL
    // serialisation drops and what node writes.
    if (r->port != (r->secure ? 443 : 80)) {
      hc_puts(a, ":");
      hc_put_uint(a, (uint64_t)r->port);
    }
    hc_puts(a, "\r\nconnection: ");
    if (conn_text) hc_puts(a, conn_text);
    else hc_put(a, conn, conn_len);
    hc_puts(a, "\r\n");
  }

  // Which of the four defaults below the program has already written. Node
  // sends the program's value for each and its own only where there is none,
  // so a request that asked for `accept: text/event-stream` carries that row
  // and not a second one saying `*/*`. Read off node 26 through a raw socket:
  // an `EventSource` is what a server sees two `accept` rows from otherwise.
  int wrote_accept = 0;
  int wrote_language = 0;
  int wrote_agent = 0;
  int wrote_encoding = 0;

  int typed = 0;
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(r->headers, i, &name, &nlen, &value, &vlen);
    // `fetch` writes `host` itself, first; node's client keeps the row where
    // the program or the call put it.
    if (r->wrapped ? hc_reserved(name, nlen)
                   : (hc_fold_eq(name, nlen, "connection") ||
                      hc_fold_eq(name, nlen, "content-length") ||
                      hc_fold_eq(name, nlen, "transfer-encoding"))) {
      continue;
    }
    if (hc_fold_eq(name, nlen, "content-type")) typed = 1;
    if (hc_fold_eq(name, nlen, "accept")) wrote_accept = 1;
    else if (hc_fold_eq(name, nlen, "accept-language")) wrote_language = 1;
    else if (hc_fold_eq(name, nlen, "user-agent")) wrote_agent = 1;
    else if (hc_fold_eq(name, nlen, "accept-encoding")) wrote_encoding = 1;
    hc_put(a, name, nlen);
    hc_puts(a, ": ");
    hc_put(a, value, vlen);
    hc_puts(a, "\r\n");
  }

  const char *body = NULL;
  int64_t body_len = hc_body_len(r, &body);

  if (r->wrapped) {
    // What the Fetch standard calls extracting a body, which gives each kind
    // its own media type: a string `text/plain;charset=UTF-8`, a
    // `URLSearchParams` the form encoding, and bytes and a stream none at all.
    // It goes on the list after whatever the program wrote, which is where
    // node puts it, and a program that wrote its own keeps it.
    if (!typed && r->form) {
      hc_puts(a,
              "content-type: application/x-www-form-urlencoded;charset=UTF-8\r\n");
    } else if (!typed && r->body_str) {
      hc_puts(a, "content-type: text/plain;charset=UTF-8\r\n");
    }
    // Four defaults and one that is always sent. Each of the four is skipped
    // where the program wrote its own, which is node's rule and not this
    // file's guess; `sec-fetch-mode` goes out either way, exactly as node's
    // does.
    if (!wrote_accept) hc_puts(a, "accept: */*\r\n");
    if (!wrote_language) hc_puts(a, "accept-language: *\r\n");
    hc_puts(a, "sec-fetch-mode: cors\r\n");
    if (!wrote_agent) hc_puts(a, "user-agent: node\r\n");
    if (!wrote_encoding) hc_puts(a, "accept-encoding: gzip, deflate\r\n");
  } else {
    // Node's own client adds none of the five above and no media type: a
    // request carries what the program set and nothing else. `Host` and an
    // `auth`'s `Authorization` are rows of the head already, written above
    // with the rest.
    hc_puts(a, "Connection: ");
    if (conn_text) hc_puts(a, conn_text);
    else hc_put(a, conn, conn_len);
    hc_puts(a, "\r\n");
  }

  // A stream has no length to declare, so it is framed a chunk at a time and
  // the head says so. Everything else has one.
  if (r->body_stream) {
    hc_puts(a, r->wrapped ? "transfer-encoding: chunked\r\n\r\n"
                          : "Transfer-Encoding: chunked\r\n\r\n");
    return;
  }
  // No field at all where there is no body, which is what node writes: a `GET`
  // carries neither the length nor a zero.
  if (body) {
    hc_puts(a, r->wrapped ? "content-length: " : "Content-Length: ");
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
  if (r->host_added) {
    TsString *name = ts_str_new_lit("host");
    ts_headers_delete(r->headers, name);
    ts_str_drop(name);
    r->host_added = 0;
    hc_host_row(r);
  }
  hc_render(r, parts->path, parts->path_len, parts->query, parts->query_len);
  tsi_url_parts_free(keep);
}

// ------------------------------------------------------- reading the answer

static void hc_written(void *p);
static void hc_read_settled(void *p);
static void hc_start(HcReq *r);
static void hc_finish(HcReq *r);
static void hc_redirect(HcReq *r);

// `timeout`: nothing has moved on the connection for the time the options
// gave. Node fires it and does nothing else, the request going on until the
// program destroys it, which is what a `timeout` listener is for.
static void hc_timed_out(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  if (r->timer != s->p) return;
  ts_promise_drop(r->timer);
  r->timer = NULL;
  if (!hc_live(r) || r->body_done) return;
  tsi_emit0(&r->on_timeout);
}

// Something moved, so the idle clock starts again. Node's socket timeout is
// exactly this: rearmed by every read and write, fired by their absence.
static void hc_activity(HcReq *r) {
  if (!(r->timeout > 0) || r->wrapped) return;
  hc_timer_cancel(r);
  TsPromise *t = ts_timer(r->timeout);
  r->timer = t;
  hc_chain(r, t, hc_timed_out);
}

static void hc_send(HcReq *r) {
  TsPromise *p = ts_socket_write(r->watch, r->outbuf);
  hc_chain(r, p, hc_written);
  ts_promise_drop(p);
}

static void hc_read(HcReq *r) {
  if (r->reading || !r->watch) return;
  r->reading = 1;
  TsPromise *p = ts_socket_read(r->watch, r->inbuf);
  hc_chain(r, p, hc_read_settled);
  ts_promise_drop(p);
}

// A pooled connection the peer had already closed. The request has not been
// answered and may be sent again, which is what keep-alive costs and what
// makes it safe: without the retry one request in a burst fails whenever a
// keep-alive timer runs out between two of them.
static int hc_retry(HcReq *r) {
  // A stream is read once, so a body that has already started going out cannot
  // be sent again. Node's own agent does not retry one either.
  if (r->body_stream) return 0;
  if (!r->reused) return 0;
  ts_watch_drop(r->watch);
  r->watch = NULL;
  r->reused = 0;
  // Counted still: the connection was this request's turn and the fresh one
  // is the same turn.
  hc_start(r);
  return 1;
}

// One chunk of a streaming body, framed and written.
//
// `<size in hex>\r\n<bytes>\r\n`, which is the framing a length nobody knew in
// advance needs, and `0\r\n\r\n` for the end. It is the same framing the server
// writes for a streamed response, from the other side of the wire.
static void hc_chunk_ready(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  if (!hc_live(r)) return;
  if (tsi_promise_state(s->p) == 2) {
    // The body failed part way. The head has gone and no length was declared,
    // so there is nothing left to say on this connection: it is closed without
    // the terminating chunk, which is what tells a server the body it was
    // reading is not all there.
    hc_fail(r, "the request body failed part way");
    return;
  }
  TsArray *a = NULL;
  int done = ts_stream_read_done(s->p);
  if (!done) {
    uint64_t bits = ts_promise_take_value(s->p);
    memcpy(&a, &bits, sizeof a);
    if (!a) done = 1;
  }
  TsArray *out = r->outbuf;
  out->len = 0;
  if (done) {
    r->upload_done = 1;
    hc_puts(out, "0\r\n\r\n");
  } else {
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
    hc_put(out, head, hn);
    hc_put(out, a->data, (size_t)a->len);
    hc_puts(out, "\r\n");
    ts_array_drop(a);
  }
  hc_send(r);
}

// The next chunk. Asked for only once the last one has gone, so a server that
// reads slowly slows the upload rather than filling this process with what it
// has not taken.
static void hc_pull(HcReq *r) {
  TsPromise *p = ts_stream_read(r->body_stream);
  hc_chain(r, p, hc_chunk_ready);
  ts_promise_drop(p);
}

static void hc_written(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  if (!hc_live(r)) return;
  if (tsi_promise_state(s->p) == 2) {
    if (hc_retry(r)) return;
    hc_fail(r, "the connection closed before the request could be sent");
    return;
  }
  // A body still being pulled. The head has gone and the chunks follow it, and
  // only when the last one has does the answer start being read.
  if (r->body_stream && !r->upload_done) {
    hc_pull(r);
    return;
  }
  hc_activity(r);
  // Node's `finish`: the request is on the wire, whatever comes back.
  if (!r->wrapped) {
    r->finished = 1;
    tsi_emit0(&r->on_finish);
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

// Whether everything the framing said would arrive has. `got` rather than what
// the buffer holds, because the buffer is emptied into the message as it goes.
static int hc_complete(const HcReq *r) {
  if (r->no_body) return 1;
  if (r->chunked) return r->body_done && !r->trailing;
  if (r->clen >= 0) return r->got >= r->clen;
  return 0;
}

// One pass of the chunked decoder over bytes that have just arrived.
//
// It rewrites in place, dropping the chunk framing, so what is left at `from`
// is the decoded bytes and `len` comes back to where they end. Answers zero
// where the body is malformed, which has already failed the request.
// The trailer section, or the part of it that has arrived, kept until the
// blank line that ends it; the response is not complete until then.
static int hc_trailers(HcReq *r, const char *p, size_t n) {
  if (r->trailer_len + n > 16384) {
    hc_fail(r, "the server's trailers are too long");
    return 0;
  }
  char *grown = realloc(r->trailer_buf, r->trailer_len + n + 1);
  if (!grown) trap("out of memory reading trailers");
  r->trailer_buf = grown;
  memcpy(r->trailer_buf + r->trailer_len, p, n);
  r->trailer_len += n;
  size_t section = 0;
  int scanned = tsi_trailers_scan(r->trailer_buf, r->trailer_len, &section);
  if (scanned < 0 || (scanned > 0 && !tsi_msg_take_trailers(r->res, r->trailer_buf, section))) {
    hc_fail(r, "the server's trailers are malformed");
    return 0;
  }
  if (scanned == 0) {
    r->trailing = 1;
    return 1;
  }
  r->trailing = 0;
  r->body_done = 1;
  // Whatever followed the section belongs to the next response on this
  // connection, which nothing here reads: node's parser discards it too.
  r->trailer_len = 0;
  return 1;
}

static int hc_dechunk(HcReq *r, size_t from) {
  if (r->trailing) {
    size_t n = r->len - from;
    r->len = from;
    return hc_trailers(r, r->buf + from, n);
  }
  size_t sz = r->len - from;
  ssize_t left = phr_decode_chunked(&r->dec, r->buf + from, &sz);
  if (left == -1) {
    hc_fail(r, "the server's chunked body is malformed");
    return 0;
  }
  r->len = from + sz;
  if (left >= 0) return hc_trailers(r, r->buf + from + sz, (size_t)left);
  return 1;
}

// The consumer's appetite, which for a client is whether to keep reading the
// socket. A stream that has filled its queue says stop, and the read starts
// again when it drains: that is the whole of the backpressure, and without it
// a slow consumer is a buffer that grows without bound.
static void hc_body_want(void *source, int on) {
  HcReq *r = source;
  int was = r->paused;
  r->paused = !on;
  if (was && on && r->res && !r->body_done && r->watch) hc_read(r);
}

// The consumer will not read the rest. Unlike a server, a client may simply
// stop: what is left on the wire belongs to a connection nobody is going to
// reuse, so it is closed rather than read past.
static TsPromise *hc_body_cancel(void *source) {
  HcReq *r = source;
  r->sink = NULL;
  r->keep_alive = 0;
  r->body_done = 1;
  if (r->watch) {
    hc_shut(r->watch);
    r->watch = NULL;
  }
  hc_uncount(r);
  hc_unwatch(r);
  if (r->res) {
    TsMessage *res = r->res;
    r->res = NULL;
    tsi_msg_set_filler(res, NULL, NULL);
    ts_msg_drop(res);
  }
  hc_stop_filling(r);
  // Nothing to wait for: the connection is closed rather than read past, which
  // a client may do and a server may not.
  return NULL;
}

static const TsStreamSource hc_body_source = {hc_body_want, hc_body_cancel};

// How much of a body may sit unread before the reads stop, which is the
// server's own mark: a consumer keeping up never reaches it.
#define HC_BODY_WATER (64 * 1024)

static void hc_client_await_body(void *owner, TsMessage *m, TsPromise *p,
                                 int32_t as) {
  (void)owner;
  tsi_msg_park_body(m, p, as);
}

static TsStream *hc_client_body_stream(void *owner, TsMessage *m) {
  HcReq *r = owner;
  TsStream *have = tsi_msg_stream(m);
  if (have) return have;
  TsStream *st = tsi_stream_new(r, &hc_body_source, HC_BODY_WATER);
  tsi_msg_set_stream(m, st);
  r->sink = st;
  // Whatever the message already accumulated goes in first, so a program that
  // asks for `res.body` a turn later sees the body from its first byte. The
  // message gives the bytes up rather than forgetting them: they are the
  // stream's from here and nobody else would free them.
  size_t n = 0;
  const char *had = tsi_msg_body(m, &n);
  if (n) {
    tsi_stream_push(st, had, (int64_t)n);
    tsi_msg_drop_body(m);
  }
  return st;
}

// `res.destroy()`: the rest of the body is not wanted and the connection
// goes with it, which is what cancelling the body stream does.
static void hc_client_destroy(void *owner, TsMessage *m) {
  HcReq *r = owner;
  (void)m;
  TsPromise *p = hc_body_cancel(r);
  if (p) ts_promise_drop(p);
}

static const TsBodyOps hc_body_ops = {hc_client_await_body,
                                      hc_client_body_stream,
                                      hc_client_destroy};

// The response, handed to whoever called `fetch`. From here the body is still
// arriving and the message says so, which is what lets `text()` park and
// `body` stream.
static void hc_hand_over(HcReq *r) {
  if (r->handed || (!r->out && !tsi_listening(r->on_response))) return;
  r->handed = 1;
  // A reference for the pointer the message is about to hold, released by
  // `hc_stop_filling`. See `filling` above for what its absence cost.
  r->filling = 1;
  hc_dup(r);
  tsi_msg_set_filler(r->res, r, &hc_body_ops);
  if (!r->out) {
    // Node's own surface, where the answer is an event rather than a value.
    // The listener registers for the body and returns, exactly as a request
    // listener on the server does, and the body is handed over after that.
    // `res.socket` is a view over the connection, closed with the response:
    // the connection may go back to the pool and serve another.
    TsMessage *res = r->res;
    if (r->watch && !res->socket) {
      res->socket = tsi_watch_view(tsi_watch_fd(r->watch));
      res->socket_drop = ts_watch_drop;
    }
    ts_msg_dup(res);
    tsi_emit1(&r->on_response, res);
    ts_msg_drop(res);
    return;
  }
  ts_msg_dup(r->res);
  tsi_promise_settle_ptr(r->out, r->res);
  ts_promise_drop(r->out);
  r->out = NULL;
}

// The reference the hand-over took for the pointer the message was holding.
//
// Clearing that pointer is the caller's, and has to happen while it still has
// the message: this only lets the reference go, and it may free `r`, so
// nothing may touch it afterwards. The two were one function for a commit and
// the message was then never told, so a `text()` asked afterwards parked on a
// body nothing was going to settle.
static void hc_stop_filling(HcReq *r) {
  if (!r->filling) return;
  r->filling = 0;
  hc_drop(r);
}

// Whatever the buffer holds, into the message or the stream it is feeding.
//
// The buffer is scratch from the head onwards: the chunk decoder rewrites it
// in place and this empties it, so a body is never held in two places and the
// message owns every byte of it from the moment it arrives.
static void hc_deliver(HcReq *r) {
  if (r->len == 0) return;
  // A coded body is inflated whole, so it stays here until the end.
  if (r->encoding) {
    r->got += (int64_t)r->len;
    return;
  }
  int want = tsi_msg_body_push(r->res, r->buf, (int64_t)r->len);
  r->got += (int64_t)r->len;
  r->len = 0;
  if (!want) r->paused = 1;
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
  tsi_msg_set_version(r->res, minor);
  // The reason phrase as it arrived rather than the one the status usually
  // has: a server is free to send its own and a program can read it back.
  if (msg_len) tsi_msg_set_status_text(r->res, msg, msg_len);
  if (r->redirects) tsi_msg_set_redirected(r->res);
  // `basic`, which is what a response a client fetched is: `default` is one
  // the program built and `error` is `Response.error()`.
  tsi_msg_set_type(r->res, 1);
  // `Response.url` is the one the chain ended at, which is not the one the
  // program asked for whenever a redirect was followed.
  tsi_msg_set_line(r->res, "", tsi_cstr(r->url));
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
  // alone. From here `buf` is scratch that the decoder rewrites and the body
  // is delivered out of it, so nothing accumulates twice.
  memmove(r->buf, r->buf + head_len, r->len - head_len);
  r->len -= head_len;
  if (r->chunked && !hc_dechunk(r, 0)) return 0;
  // The caller gets the response now, which is what node does: a `fetch`
  // settles on the head and the body arrives afterwards. A redirect being
  // followed is the one head nobody is handed, because the response the
  // program asked for is the one at the end of the chain.
  //
  // A content coding is the other: the whole body has to be inflated before
  // any of it means anything, so there is nothing to stream and handing the
  // response over early would only let a program read an empty one sooner.
  // `redirect: "error"`: the head is a redirect and the request was made
  // not to follow one, which node's `fetch` fails as `unexpected redirect`.
  if (r->location && r->follow == 2) {
    hc_fail(r, "unexpected redirect");
    return 0;
  }
  if (!(r->location && r->follow == 1 && r->redirects < HC_MAX_REDIRECTS) &&
      !r->encoding) {
    hc_hand_over(r);
  }
  hc_deliver(r);
  return 1;
}

static void hc_read_settled(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  r->reading = 0;
  if (!hc_live(r)) return;
  hc_activity(r);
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
  } else {
    if (r->chunked && !r->body_done && !hc_dechunk(r, before)) return;
    hc_deliver(r);
  }
  if (!hc_complete(r)) {
    // A consumer that has stopped reading stops the reads. `hc_body_want`
    // starts them again when its queue drains, which is what turns a slow
    // consumer into a slow reader rather than into a growing list.
    if (!r->paused) hc_read(r);
    return;
  }
  if (r->location && r->follow == 1 && r->redirects < HC_MAX_REDIRECTS) {
    hc_redirect(r);
    return;
  }
  hc_finish(r);
}

// --------------------------------------------------------------- the answer

static void hc_finish(HcReq *r) {
  // A coded body was held whole, because none of it means anything until all
  // of it is there. Inflating it here is the one place a body is copied.
  if (r->encoding && r->len) {
    size_t body_len = r->len;
    if (r->clen >= 0 && !r->chunked && (int64_t)body_len > r->clen) {
      body_len = (size_t)r->clen;
    }
    void *out = NULL;
    size_t out_len = 0;
    char err[160];
    if (!tsi_inflate(r->buf, body_len, r->encoding == 1, &out, &out_len, err,
                     sizeof err)) {
      hc_fail(r, err);
      return;
    }
    // The block itself, so the inflated bytes are never copied again.
    tsi_msg_take_body(r->res, out, (int64_t)out_len);
    r->len = 0;
  } else {
    // A `content-length` that undershot what arrived: only what was declared
    // is the body, and the rest belongs to nothing.
    if (r->clen >= 0 && !r->chunked && r->got > r->clen) {
      tsi_msg_trim_body(r->res, r->clen);
    }
  }
  r->body_done = 1;
  hc_timer_cancel(r);

  if (r->watch) {
    if (r->keep_alive && r->keep && r->agent) {
      hc_keep(r->agent, r->key, r->watch);
    } else {
      hc_shut(r->watch);
    }
    r->watch = NULL;
  }
  hc_uncount(r);

  // The head may not have been handed over yet: a coded body is held until it
  // is whole, and so is a response nothing has settled because the head and
  // the body arrived in one read.
  hc_unwatch(r);
  r->sink = NULL;
  hc_hand_over(r);
  TsMessage *res = r->res;
  r->res = NULL;
  tsi_msg_set_filler(res, NULL, NULL);
  if (res->socket) tsi_watch_view_closed(res->socket);
  tsi_msg_body_done(res);
  // Node's own surface reads a body through `data` and `end`, and the
  // listeners were registered when `response` fired. This is the same handover
  // the server does after its request listener returns.
  // The listener may have been a `once`, which is what a callback written
  // at the call is, so what says node's surface took the answer is that it
  // was handed over with no promise to settle.
  if (!r->wrapped && r->handed) {
    tsi_msg_deliver_body(res, 1);
  }
  ts_msg_drop(res);
  // The request is over on node's surface: `close` is its last event, and
  // the listeners go with it for the reason `hc_fail` frees them.
  if (!r->wrapped) {
    tsi_emit0(&r->on_close);
    hc_listeners_done(r);
  }
  hc_stop_filling(r);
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
    if (keep_it && r->agent) {
      hc_keep(r->agent, was, r->watch);
    } else {
      hc_shut(r->watch);
    }
    r->watch = NULL;
    hc_uncount(r);
  }
  hc_start(r);
}

// ------------------------------------------------------------- the sequence

static void hc_connected(void *p) {
  HcStep *s = p;
  HcReq *r = s->r;
  if (!hc_live(r)) return;
  if (tsi_promise_state(s->p) == 2) {
    // The socket layer's message is node's for `http.request`, which is what
    // that surface reports: `connect ECONNREFUSED 127.0.0.1:1` says what
    // happened and where. `fetch` says `fetch failed` instead, so the error
    // already made is dropped rather than forwarded.
    void *err = ts_promise_take_error(s->p);
    if (err && !r->wrapped) {
      if (r->out) {
        tsi_promise_reject_owned(r->out, err);
        ts_promise_drop(r->out);
        r->out = NULL;
        return;
      }
      if (tsi_listening(r->on_error)) {
        r->body_done = 1;
        hc_timer_cancel(r);
        tsi_emit_error(&r->on_error, err);
        tsi_emit0(&r->on_close);
        hc_listeners_done(r);
        return;
      }
    }
    hc_fail_caused(r, "the connection could not be opened", err);
    return;
  }
  uint64_t bits = ts_promise_take_value(s->p);
  void *w = NULL;
  memcpy(&w, &bits, sizeof w);
  r->watch = w;
  hc_apply_socket_options(r);
  hc_send(r);
}

// Take a connection from the pool or open one, then write.
// The Fetch Standard's bad ports, which `fetch` refuses to connect to
// whatever answers there: node's list, read off its undici.
static int hc_bad_port(int32_t port) {
  static const int32_t BAD[] = {
      1,    7,    9,    11,   13,   15,   17,   19,   20,   21,   22,   23,   25,   37,
      42,   43,   53,   69,   77,   79,   87,   95,   101,  102,  103,  104,  109,  110,
      111,  113,  115,  117,  119,  123,  135,  137,  139,  143,  161,  179,  389,  427,
      465,  512,  513,  514,  515,  526,  530,  531,  532,  540,  548,  554,  556,  563,
      587,  601,  636,  989,  990,  993,  995,  1719, 1720, 1723, 2049, 3659, 4045, 4190,
      5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
  };
  for (size_t i = 0; i < sizeof BAD / sizeof *BAD; i++) {
    if (BAD[i] == port) return 1;
  }
  return 0;
}

static void hc_start(HcReq *r) {
  if (r->wrapped && hc_bad_port(r->port)) {
    hc_fail_caused(r, "bad port", tsi_error_new("bad port"));
    return;
  }
  hc_activity(r);
  HcAgent *a = r->agent;
  if (a && !r->counted) {
    // `maxSockets` and `maxTotalSockets`: a request past either waits its
    // turn, and `hc_uncount` is what gives it one.
    HcOrigin *o = hc_origin(a, r->key);
    if ((double)o->active >= a->max_sockets || (double)a->active_n >= a->max_total) {
      if (!r->queued) {
        r->queued = 1;
        r->queue_next = NULL;
        hc_dup(r);
        if (o->queue_tail) o->queue_tail->queue_next = r;
        else o->queue_head = r;
        o->queue_tail = r;
      }
      return;
    }
    o->active++;
    a->active_n++;
    r->counted = 1;
    snprintf(r->counted_key, sizeof r->counted_key, "%s", r->key);
  }
  if (!r->watch && a) {
    void *pooled = hc_take(a, r->key);
    if (pooled) {
      r->watch = pooled;
      r->reused = 1;
    }
  }
  if (r->watch) {
    hc_apply_socket_options(r);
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
                             void *body_stream, int32_t form, int32_t follow,
                             void *signal, HcOpen open, void *user,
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
  r->send_host = 1;
  hc_use_agent(r, ts_agent_global(1));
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
  if (body_stream) {
    r->body_stream = body_stream;
    ts_stream_dup(body_stream);
  }
  r->form = form;
  if (signal) {
    r->signal = signal;
    ts_signal_dup(signal);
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
  // A signal already aborted is a request that never starts, which is what the
  // standard says and what node does: the promise rejects and no connection is
  // opened.
  if (r->signal) {
    if (tsi_signal_watch(r->signal, hc_aborted, r)) {
      hc_aborted(r);
      hc_drop(r);
      return out;
    }
    r->watching = 1;
  }
  hc_start(r);
  // The sequence holds what it needs; this reference is the caller's answer.
  hc_drop(r);
  return out;
}

// ------------------------------------------------- node's own client surface
//
// `http.request` hands the program a request rather than a promise: it is
// written into, ended, and answers through a `response` event. The object is
// the same `HcReq` `fetch` drives, so the writer, the parser, the pool and the
// redirect handling are all the one implementation and only the report differs.

void ts_creq_dup(void *p) {
  HcReq *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("dup of a ClientRequest whose count is negative", r);
  if (r->kind != TS_OBJ_CREQ)
    rc_fail("dup of a ClientRequest with a corrupt kind, probably freed", r);
#endif
  r->rc++;
}

void ts_creq_drop(void *p) {
  HcReq *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("drop of a ClientRequest whose count is negative", r);
  if (r->kind != TS_OBJ_CREQ)
    rc_fail("drop of a ClientRequest with a corrupt kind, probably freed", r);
#endif
  hc_drop(r);
}

TS_ELEM_OPS(ts_elem_creq, void, ts_creq_dup, ts_creq_drop);

// Node's `Host` row, written into the head rows when the request is made so
// that `getHeaders` and `hasHeader` see it, as node's do: after the rows the
// options gave and before anything set later. A program that wrote its own
// keeps it.
static void hc_host_row(HcReq *r) {
  if (r->host_added || !r->send_host || !r->url) return;
  if (tsi_headers_find(r->headers, "host", 4) >= 0) return;
  TsUrlParts parts;
  TsUrl *keep = NULL;
  if (tsi_url_parts(r->url, NULL, &parts, &keep) != 1) {
    if (keep) tsi_url_parts_free(keep);
    return;
  }
  char value[300];
  int v6 = memchr(parts.host, ':', parts.host_len) != NULL;
  if (parts.port != (parts.secure ? 443 : 80)) {
    snprintf(value, sizeof value, "%s%.*s%s:%d", v6 ? "[" : "", (int)parts.host_len, parts.host,
             v6 ? "]" : "", parts.port);
  } else {
    snprintf(value, sizeof value, "%s%.*s%s", v6 ? "[" : "", (int)parts.host_len, parts.host,
             v6 ? "]" : "");
  }
  tsi_url_parts_free(keep);
  TsString *name = ts_str_new_lit("Host");
  TsString *val = ts_str_new_lit(value);
  ts_headers_append(r->headers, name, val);
  ts_str_drop(name);
  ts_str_drop(val);
  r->host_added = 1;
}

// The request as it is being built, before anything is sent. Nothing is opened
// here: `end` is what starts it, which is node's, and it is what lets a
// program set a header on the line after the call.
static HcReq *creq_new(TsString *url, TsString *method, void *headers,
                       int32_t follow, HcOpen open, int32_t allow_tls) {
  HcReq *r = calloc(1, sizeof *r);
  if (!r) trap("out of memory starting an HTTP request");
  r->rc = 1;
  r->kind = TS_OBJ_CREQ;
  r->open = open;
  r->follow = follow;
  r->clen = -1;
  r->secure = allow_tls;
  r->method = method ? method : ts_str_new_lit("GET");
  if (method) ts_str_dup(method);
  r->headers = ts_headers_copy(headers);
  r->url = url;
  ts_str_dup(url);
  r->outbuf = ts_array_new(1, 0, NULL);
  r->inbuf = ts_array_new(1, HC_READ, NULL);
  r->send_host = 1;
  hc_use_agent(r, ts_agent_global(allow_tls));
  hc_host_row(r);
  return r;
}

TsHeaders *ts_creq_headers(HcReq *r) {
  ts_headers_dup(r->headers);
  return r->headers;
}

void ts_creq_write(HcReq *r, TsString *chunk) {
  if (!chunk || chunk->len == 0) return;
  if (!r->pending_body) r->pending_body = ts_array_new(1, 0, NULL);
  hc_put(r->pending_body, tsi_utf8(chunk), (size_t)chunk->len);
}

void ts_creq_write_bytes(HcReq *r, TsArray *chunk) {
  if (!chunk || chunk->len == 0) return;
  if (!r->pending_body) r->pending_body = ts_array_new(1, 0, NULL);
  hc_put(r->pending_body, chunk->data, (size_t)chunk->len);
}

// `end`, which is what sends. A second is a no-op rather than a second
// request, which is node's: a request is ended once.
void ts_creq_end(HcReq *r) {
  if (r->sent) return;
  r->sent = 1;
  if (r->pending_body) {
    r->body_bytes = r->pending_body;
    r->pending_body = NULL;
  }
  TsUrlParts parts;
  TsUrl *keep = NULL;
  int32_t ok = tsi_url_parts(r->url, NULL, &parts, &keep);
  if (ok != 1 || (parts.secure && !r->secure)) {
    if (keep) tsi_url_parts_free(keep);
    hc_fail(r, ok != 1 ? "the URL could not be parsed"
                       : "this request cannot be made over https");
    return;
  }
  hc_adopt(r, &parts, keep);
  // A signal already aborted is a request that never starts, as on `fetch`.
  if (r->signal) {
    if (tsi_signal_watch(r->signal, hc_aborted, r)) {
      hc_aborted(r);
      return;
    }
    r->watching = 1;
  }
  hc_start(r);
}

void ts_creq_end_str(HcReq *r, TsString *chunk) {
  ts_creq_write(r, chunk);
  ts_creq_end(r);
}

void ts_creq_end_bytes(HcReq *r, TsArray *chunk) {
  ts_creq_write_bytes(r, chunk);
  ts_creq_end(r);
}

// The program giving up on a request in flight, which node calls `destroy`,
// and `abort` before that. The request answers itself, so calls chain.
HcReq *ts_creq_destroy(HcReq *r) {
  hc_dup(r);
  r->destroyed = 1;
  if (r->body_done && !r->out) return r;
  hc_fail(r, "socket hang up");
  return r;
}

void ts_creq_abort(HcReq *r) {
  HcReq *kept = ts_creq_destroy(r);
  hc_drop(kept);
}

// The socket options, kept until the connection is open and applied then,
// and applied now to one that already is.
static void hc_apply_socket_options(HcReq *r) {
  if (!r->watch) return;
  int fd = tsi_watch_fd(r->watch);
  if (fd < 0) return;
  if (r->no_delay_set) {
    int v = r->no_delay ? 1 : 0;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &v, sizeof v);
  }
  if (r->keep_alive_set) {
    int v = r->keep_alive_on ? 1 : 0;
    setsockopt(fd, SOL_SOCKET, SO_KEEPALIVE, &v, sizeof v);
#ifdef TCP_KEEPIDLE
    if (v && r->keep_alive_delay > 0) {
      int secs = (int)(r->keep_alive_delay / 1000);
      if (secs < 1) secs = 1;
      setsockopt(fd, IPPROTO_TCP, TCP_KEEPIDLE, &secs, sizeof secs);
    }
#endif
  }
}

void ts_creq_set_no_delay(HcReq *r, int32_t on) {
  r->no_delay_set = 1;
  r->no_delay = on;
  hc_apply_socket_options(r);
}

void ts_creq_set_keep_alive(HcReq *r, int32_t on, double delay) {
  r->keep_alive_set = 1;
  r->keep_alive_on = on;
  r->keep_alive_delay = delay;
  hc_apply_socket_options(r);
}

// What the request was made to, as node spells it: the target with its
// query, the method, the host with its port where it is not the scheme's,
// and the scheme with its colon. Read off the URL, which `end` resolves the
// options into, so before `end` they are what the call gave.
static TsString *hc_url_part(HcReq *r, int which) {
  TsUrlParts parts;
  TsUrl *keep = NULL;
  if (!r->url || tsi_url_parts(r->url, NULL, &parts, &keep) != 1) {
    return ts_str_new_lit(which == 0 ? "/" : "");
  }
  TsString *out;
  if (which == 0) {
    char *buf = malloc(parts.path_len + parts.query_len + 1);
    if (!buf) trap("out of memory reading a request's path");
    memcpy(buf, parts.path, parts.path_len);
    memcpy(buf + parts.path_len, parts.query, parts.query_len);
    buf[parts.path_len + parts.query_len] = '\0';
    out = ts_str_new_lit(buf);
    free(buf);
  } else if (which == 1) {
    char *buf = malloc(parts.host_len + 1);
    if (!buf) trap("out of memory reading a request's host");
    memcpy(buf, parts.host, parts.host_len);
    buf[parts.host_len] = '\0';
    out = ts_str_new_lit(buf);
    free(buf);
  } else {
    out = ts_str_new_lit(parts.secure ? "https:" : "http:");
  }
  tsi_url_parts_free(keep);
  return out;
}

TsString *ts_creq_path(HcReq *r) { return hc_url_part(r, 0); }
TsString *ts_creq_host(HcReq *r) { return hc_url_part(r, 1); }
TsString *ts_creq_protocol(HcReq *r) { return hc_url_part(r, 2); }
TsString *ts_creq_method(HcReq *r) {
  ts_str_dup(r->method);
  return r->method;
}

int32_t ts_creq_sent(HcReq *r) { return r->sent; }
int32_t ts_creq_finished(HcReq *r) { return r->finished; }
int32_t ts_creq_destroyed(HcReq *r) { return r->destroyed; }
int32_t ts_creq_reused(HcReq *r) { return r->reused; }

// `getHeaders` and `getHeaderNames`, over the same rows `headers` holds,
// folded the way node folds them.
TsMap *ts_creq_header_record(HcReq *r) {
  TsMap *out = ts_map_new(1, &ts_elem_str, &ts_elem_str);
  int32_t n = tsi_headers_count(r->headers);
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(r->headers, i, &name, &nlen, &value, &vlen);
    char lower[128];
    if (nlen >= sizeof lower) nlen = sizeof lower - 1;
    for (size_t j = 0; j < nlen; j++) {
      char ch = name[j];
      lower[j] = (ch >= 'A' && ch <= 'Z') ? (char)(ch - 'A' + 'a') : ch;
    }
    lower[nlen] = '\0';
    TsString *key = ts_str_new_lit(lower);
    char *vbuf = malloc(vlen + 1);
    if (!vbuf) trap("out of memory reading a request's headers");
    memcpy(vbuf, value, vlen);
    vbuf[vlen] = '\0';
    TsString *val = ts_str_new_lit(vbuf);
    free(vbuf);
    uint64_t *slot = ts_map_insert(out, 0, key);
    *slot = tsi_ptr_word(val);
    ts_str_drop(key);
  }
  return out;
}

TsArray *ts_creq_header_names(HcReq *r) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  int32_t n = tsi_headers_count(r->headers);
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(r->headers, i, &name, &nlen, &value, &vlen);
    char lower[128];
    if (nlen >= sizeof lower) nlen = sizeof lower - 1;
    for (size_t j = 0; j < nlen; j++) {
      char ch = name[j];
      lower[j] = (ch >= 'A' && ch <= 'Z') ? (char)(ch - 'A' + 'a') : ch;
    }
    lower[nlen] = '\0';
    ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit(lower));
  }
  return out;
}

#define TS_CREQ_ON(fn, slot)                                                 \
  void fn(HcReq *r, void *cb, double mode, const TsElemOps *ops) {           \
    (void)ops;                                                               \
    tsi_listen(&r->slot, cb, (int32_t)mode);                                 \
  }

TS_CREQ_ON(ts_creq_on_response, on_response)
TS_CREQ_ON(ts_creq_on_error, on_error)
TS_CREQ_ON(ts_creq_on_timeout, on_timeout)
TS_CREQ_ON(ts_creq_on_close, on_close)
TS_CREQ_ON(ts_creq_on_finish, on_finish)

// ------------------------------------------------- node's request options
//
// Each is read where the request is written, checked by the compiler, and
// applied here before `end` sends anything.

// `timeout`, and `req.setTimeout(ms)`: the idle time after which `timeout`
// fires. A request already on the wire starts the clock now.
void ts_creq_set_timeout(HcReq *r, double ms) {
  r->timeout = ms;
  if (r->sent) hc_activity(r);
}

// `signal`: watched from `end`, because a signal aborted before the request
// is sent is a request that never goes.
void ts_creq_set_signal(HcReq *r, TsSignal *signal) {
  if (r->signal) {
    hc_unwatch(r);
    ts_signal_drop(r->signal);
  }
  r->signal = signal;
  if (signal) ts_signal_dup(signal);
}

// Which pool, and so whether the head says keep-alive: node's rule is that
// a pool that neither keeps idle connections nor bounds them will never
// reuse one, so the head says `close`.
static void hc_use_agent(HcReq *r, HcAgent *a) {
  if (r->agent) ts_agent_drop(r->agent);
  r->agent = a;
  if (a) ts_agent_dup(a);
  r->keep = a && (a->keep_alive || !isinf(a->max_sockets));
}

// `agent: false` is a connection of this request's own closed after it;
// an `Agent` is the pool it names. `is_agent` says which, the pointer being
// whatever the option's word held where it was the boolean.
void ts_creq_set_agent(HcReq *r, HcAgent *agent, bool is_agent) {
  hc_use_agent(r, is_agent ? agent : NULL);
}

// `setHost: false`: no `Host` field, for a program writing its own.
void ts_creq_set_host(HcReq *r, int32_t send) {
  r->send_host = send;
  if (!send && r->host_added) {
    TsString *name = ts_str_new_lit("host");
    ts_headers_delete(r->headers, name);
    ts_str_drop(name);
    r->host_added = 0;
  }
}

// `auth`: `user:password`, which goes over as a Basic `Authorization`, a
// row of the head where the program wrote none.
void ts_creq_set_auth(HcReq *r, TsString *auth) {
  if (r->auth) ts_str_drop(r->auth);
  r->auth = auth;
  if (auth) ts_str_dup(auth);
  if (!auth || tsi_headers_find(r->headers, "authorization", 13) >= 0) return;
  size_t alen = (size_t)auth->len;
  char *enc = malloc((alen + 2) / 3 * 4 + 7);
  if (!enc) trap("out of memory starting an HTTP request");
  memcpy(enc, "Basic ", 6);
  tsi_base64_bytes((const unsigned char *)tsi_bytes(auth), alen, enc + 6);
  TsString *name = ts_str_new_lit("Authorization");
  TsString *val = ts_str_new_lit(enc);
  free(enc);
  ts_headers_append(r->headers, name, val);
  ts_str_drop(name);
  ts_str_drop(val);
}

// `options.hostname`, `port`, `path` and `protocol`, over the URL the call
// gave where it gave one: node reads the URL into the same names and then
// the options over them, so a part written out wins.
//
// `port` is NaN where none was written and `default_port` the module's own
// where `defaultPort` was not. A protocol that is not the module's is what
// node throws for, synchronously, with its message.
TsString *ts_http_url_from(TsString *url, TsString *protocol, TsString *host,
                           double port, TsString *path, double default_port,
                           int32_t secure) {
  const char *scheme = secure ? "https:" : "http:";
  char *base_host = NULL;
  char *base_path = NULL;
  int32_t base_port = -1;
  if (url) {
    TsUrlParts parts;
    TsUrl *keep = NULL;
    int32_t ok = tsi_url_parts(url, NULL, &parts, &keep);
    if (ok != 1) {
      if (keep) tsi_url_parts_free(keep);
      tsi_throw_named("TypeError", "Invalid URL");
    }
    base_host = strndup(parts.host, parts.host_len);
    base_path = malloc(parts.path_len + parts.query_len + 1);
    if (!base_host || !base_path) trap("out of memory starting an HTTP request");
    memcpy(base_path, parts.path, parts.path_len);
    memcpy(base_path + parts.path_len, parts.query, parts.query_len);
    base_path[parts.path_len + parts.query_len] = '\0';
    base_port = parts.port;
    if (parts.secure != secure) {
      tsi_url_parts_free(keep);
      free(base_host);
      free(base_path);
      tsi_throw_named("TypeError", secure
          ? "Protocol \"http:\" not supported. Expected \"https:\""
          : "Protocol \"https:\" not supported. Expected \"http:\"");
    }
    tsi_url_parts_free(keep);
  }
  if (protocol) {
    const char *p = tsi_bytes(protocol);
    if (strcmp(p, scheme) != 0) {
      char msg[96];
      snprintf(msg, sizeof msg, "Protocol \"%s\" not supported. Expected \"%s\"",
               p, scheme);
      free(base_host);
      free(base_path);
      tsi_throw_named("TypeError", msg);
    }
  }
  const char *h = host ? tsi_bytes(host) : base_host ? base_host : "localhost";
  int32_t pt = port == port ? (int32_t)port
               : base_port > 0 ? base_port
               : default_port == default_port ? (int32_t)default_port
               : secure ? 443 : 80;
  const char *pa = path ? tsi_bytes(path) : base_path ? base_path : "/";
  // A literal IPv6 address is bracketed in a URL and bare in an option.
  int v6 = strchr(h, ':') != NULL && h[0] != '[';
  size_t cap = strlen(scheme) + 2 + strlen(h) + 2 + 16 + strlen(pa) + 2;
  char *out = malloc(cap);
  if (!out) trap("out of memory starting an HTTP request");
  snprintf(out, cap, "%s//%s%s%s:%d%s%s", scheme, v6 ? "[" : "", h, v6 ? "]" : "",
           pt, pa[0] == '/' ? "" : "/", pa);
  free(base_host);
  free(base_path);
  TsString *s = ts_str_new_lit(out);
  free(out);
  return s;
}

// ------------------------------------------------------------- the entries

// `http.request` and `http.get`, which are plaintext by definition: `https:`
// is `node:https` and a different entry, so nothing here reaches `tls.c`.
// `http.request(url, options?)`, which is plaintext by definition: node's
// `https` half is a different module and is the entry below.
//
// Nothing is opened here. The program is handed a request to write into and
// `end` is what sends it, which is node's shape and what lets a header be set
// on the line after the call.
HcReq *ts_http_request(TsString *url, TsString *method, void *headers) {
  return creq_new(url, method, headers, 0, hc_open_plain, 0);
}

// The TLS connector, and **the one function in this file that names anything
// in `tls.c`**.
//
// One context for every request a thread makes, which is what node's global
// agent is: the trust anchors are the platform's and are read once, and
// building a second would read them again. A worker's is released with the
// thread, beside its agents.
//
// Declared here rather than in a header so that the reference is visible where
// the rule about it is written.
void *ts_tlsctx_new(TsString *cert, TsString *key, TsString *ca, TsString *alpn,
                    int32_t reject_unauthorized, int32_t server);
TsPromise *ts_tls_connect(TsString *host, double port, void *ctx,
                          TsString *servername);

// `user` is the request, whose own context and server name stand in for the
// shared ones where the options gave either.
static TsPromise *hc_open_tls(const char *host, int32_t port, int32_t secure,
                              void *user) {
  HcReq *r = user;
  if (!secure) return hc_open_plain(host, port, secure, NULL);
  void *ctx = r && r->tls_ctx ? r->tls_ctx : NULL;
  if (!ctx) {
    if (!hc_tls_ctx) {
      tsi_thread_finisher(hc_thread_finish);
      TsString *alpn = ts_str_new_lit("http/1.1");
      hc_tls_ctx = ts_tlsctx_new(NULL, NULL, NULL, alpn, 1, 0);
      ts_str_drop(alpn);
    }
    ctx = hc_tls_ctx;
  }
  TsString *h = ts_str_new_lit(host);
  // The name SNI carries and the certificate is checked against, which for a
  // client is the host it asked for unless `servername` said otherwise.
  TsString *name = r && r->servername ? r->servername : h;
  TsPromise *p = ts_tls_connect(h, (double)port, ctx, name);
  ts_str_drop(h);
  return p;
}

// `https.request`'s `ca`, `cert`, `key`, `rejectUnauthorized`, `servername`
// and `secureContext`: a context of this request's own, taking the reference,
// and the name to verify against.
void ts_creq_set_tls(HcReq *r, void *ctx, TsString *servername) {
  if (r->tls_ctx) ts_tlsctx_drop(r->tls_ctx);
  r->tls_ctx = ctx;
  if (ctx) ts_tlsctx_dup(ctx);
  if (r->servername) ts_str_drop(r->servername);
  r->servername = servername;
  if (servername) ts_str_dup(servername);
}

// `fetch(request)`, where the program built the request rather than writing an
// init at the call.
//
// Everything is read off the message, which is what makes this one function
// rather than a second client: a `Request` holds a method, a target, a header
// set and a body, and those are the four `hc_request` takes. The header set
// already carries whatever media type extracting the body gave it, so nothing
// here adds one.
TsPromise *ts_fetch_request(TsMessage *req, int32_t follow, void *signal) {
  // The init's, where the call gave one; the request's own otherwise.
  if (follow < 0) follow = tsi_msg_redirect_mode(req);
  if (!signal) signal = tsi_msg_signal(req);
  TsString *url = ts_msg_url(req);
  TsString *method = ts_msg_method(req);
  TsHeaders *headers = ts_msg_headers(req);
  size_t n = 0;
  const char *b = tsi_msg_body(req, &n);
  TsArray *bytes = NULL;
  if (b && n) {
    bytes = ts_array_new(1, (int64_t)n, NULL);
    memcpy(bytes->data, b, n);
  }
  TsStream *stream = bytes ? NULL : tsi_msg_take_stream(req);
  TsPromise *p =
      hc_request(url, method, headers, NULL, bytes, stream, 0, follow, signal,
                 hc_open_tls, NULL, 1, 1);
  ts_str_drop(url);
  ts_str_drop(method);
  ts_headers_drop(headers);
  if (bytes) ts_array_drop(bytes);
  if (stream) ts_stream_drop(stream);
  return p;
}

// `fetch(input, init)`.
//
// Either scheme, because the URL says which at run time and a client that
// refused one of them would not be `fetch`. That is why this is the function
// that links the record layer: a program that calls it gets BoringSSL and a
// program that calls `http.request` does not.
// `https.request`, which is the same request with the record layer under it.
// It is the second function in this file that names `tls.c`, and it is only
// reached by a program that asks for it.
HcReq *ts_https_request(TsString *url, TsString *method, void *headers) {
  HcReq *r = creq_new(url, method, headers, 0, hc_open_tls, 1);
  r->open_user = r;
  return r;
}

TsPromise *ts_fetch(TsString *url, TsString *method, void *headers,
                    TsString *body_str, TsArray *body_bytes, void *body_stream,
                    int32_t follow, int32_t form, void *signal) {
  return hc_request(url, method, headers, body_str, body_bytes, body_stream,
                    form, follow, signal, hc_open_tls, NULL, 1, 1);
}
