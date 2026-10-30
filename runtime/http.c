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
#include "message.h"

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

// A WebAssembly build without threads links no `worker.c`, so
// `serve({ workers })` has no second thread to start or to hand a connection
// to, and answers on this one.
#if defined(__wasi__) && !defined(__wasm_atomics__)
#define SERVE_THREADS 0
#else
#define SERVE_THREADS 1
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

// Per thread, as the loop serving the connections is: a server in each of two
// workers would otherwise parse into one buffer.
static _Thread_local char *shared_recv;
static _Thread_local char *shared_cork;
static _Thread_local size_t cork_used;
// `Date`, which every HTTP server sends and which nothing needs to be right to
// the millisecond. Rebuilt once a second, from a clock read taken once per
// batch of requests rather than once per request.
static _Thread_local char date_line[48];
static _Thread_local size_t date_len;
static _Thread_local int64_t date_second = -1;

static void shared_finish(void) {
  free(shared_recv);
  free(shared_cork);
  shared_recv = NULL;
  shared_cork = NULL;
  cork_used = 0;
}

static int shared_ready(void) {
  if (shared_recv) return 1;
  tsi_thread_finisher(shared_finish);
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
                              "Date: %s, %02d %s %d %02d:%02d:%02d GMT\r\n",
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
  // `serve({ workers })`: how many more threads to start once the socket is
  // listening, the file they run, and the workers once started.
  int32_t spawn;
  void (*spawn_entry)(void);
  void (*spawn_end)(void);
  void **threads;
  int32_t nthreads;
  int32_t next_thread;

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
  // Node's four timeouts, on a listener, in milliseconds with 0 for none:
  // how long an idle keep-alive connection is kept, how long a busy one may
  // go without a byte moving before `timeout` fires, and how long a request
  // may take to arrive, its head and the whole of it. Enforced by a sweep a
  // second while any connection is open, which `sweep` is the timer for,
  // rather than by a timer per connection: a timer armed per request is an
  // allocation on the path every request takes, and a second's slack on a
  // five-second timeout is what node's own timers have too.
  double keep_alive_timeout;
  double timeout;
  double headers_timeout;
  double request_timeout;
  TsPromise *sweep;
  TsListener *on_timeout;
  TsListener *on_connection;
  // On a connection: when a byte last moved either way, when the request
  // now arriving started, 0 between requests, and whether a response has
  // gone out on it, which is what makes an idle one a keep-alive one.
  double last_active;
  double request_started;
  int32_t served;
  // On a listener: node's `close` was called, so no connection is accepted,
  // the idle ones were closed and the busy ones close as they finish, and the
  // last one to go is what fires `close` and settles `done`.
  int32_t draining;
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
  // Set while `http_shut` takes the connection down, for what it settles
  // on the way: a parked handler's wait must not serve a connection going.
  int32_t shutting;
  // The promise a parked dispatch waits on, borrowed from that wait: settled
  // when the connection goes, since a response the handler let go of
  // unfinished never will be, and the wait holds this connection.
  TsPromise *parked;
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
  // A `request` listener has returned while the body was still arriving, so
  // its `data` and `end` wait for `body_finished` rather than going out empty.
  int32_t deliver_pending;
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
  // A chunked request whose last chunk has arrived and whose trailer section
  // has not all: the bytes of it so far, gathered until the blank line that
  // ends it. The decoder leaves the section unconsumed, so this is where it
  // is read rather than parsed as the next request.
  char *trailer_buf;
  size_t trailer_len;
  int32_t trailing;
  // The messages that point at this connection through `TsMessage::conn`,
  // which is every request it has handed over that is still alive, and the
  // view `req.socket` answers for it, built once the first time a program
  // asks and closed with the connection.
  TsMessage *messages;
  void *socket_view;
};

static void http_shut(TsHttp *h);
static void held_leave(TsHttp *h);
static void sweep_cancel(TsHttp *s);
static int conn_idle(const TsHttp *c);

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
#if SERVE_THREADS
  for (int32_t i = 0; i < h->nthreads; i++) ts_worker_drop(h->threads[i]);
#endif
  free(h->threads);
  if (h->server) ts_http_drop(h->server);
  if (h->req) ts_msg_drop(h->req);
  sweep_cancel(h);
  free(h->partial);
  free(h->pending);
  free(h->body_buf);
  free(h->trailer_buf);
  ts_free(h, (int64_t)sizeof(TsHttp));
}

TS_ELEM_OPS(ts_elem_http, void, ts_http_dup, ts_http_drop);

static void sweep_cancel(TsHttp *s);
static void sweep_arm(TsHttp *s);

// The coarse monotonic clock where the platform has one: a sweep compares
// stamps a second apart and the read is on the path every request takes.
static double http_now_ms(void) {
  struct timespec t;
#ifdef CLOCK_MONOTONIC_COARSE
  clock_gettime(CLOCK_MONOTONIC_COARSE, &t);
#else
  clock_gettime(CLOCK_MONOTONIC, &t);
#endif
  return (double)t.tv_sec * 1000.0 + (double)t.tv_nsec / 1e6;
}

static TsHttp *http_new(int fd, int32_t role) {
  TsHttp *h = ts_alloc((int64_t)sizeof(TsHttp));
  h->rc = 1;
  h->kind = TS_OBJ_HTTP;
  h->fd = fd;
  h->role = role;
  if (role == ROLE_LISTEN) {
    // Node's defaults: five seconds idle, no busy timeout, a minute for a
    // head and five minutes for a request.
    h->keep_alive_timeout = 5000;
    h->headers_timeout = 60000;
    h->request_timeout = 300000;
  } else {
    h->last_active = http_now_ms();
  }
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

static void http_closed(TsHttp *s);

static void conn_unlink_all(TsHttp *c);
static void conn_link(TsHttp *c, TsMessage *m);
static int trailer_gather(TsHttp *c, const char *p, size_t n);

static void http_shut(TsHttp *h) {
  held_leave(h);
  h->shutting = 1;
  if (h->role == ROLE_CONN) conn_unlink_all(h);
  if (h->conn_at) {
    *h->conn_at = h->conn_next;
    if (h->conn_next) h->conn_next->conn_at = h->conn_at;
    h->conn_at = NULL;
    h->conn_next = NULL;
    if (h->server && h->server->draining && !h->server->conns) {
      http_closed(h->server);
    }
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
  // Last, with a reference held across it: settling ends the wait, and the
  // wait's release may be the connection's last.
  if (h->parked) {
    TsPromise *p = h->parked;
    h->parked = NULL;
    ts_http_dup(h);
    if (!ts_promise_settled(p)) tsi_promise_settle_void(p);
    ts_http_drop(h);
  }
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

static const TsBodyOps server_body_ops = {server_await_body, server_body_stream, NULL};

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
static _Thread_local TsHttp *held_head;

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
    body = tsi_utf8(res->body);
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
  // Informational responses the handler wrote ahead, in front of the answer.
  if (res->srv && res->srv->early_len) {
    if (!cork_room(res->srv->early_len)) {
      if (!flush(c)) return -1;
      if (!cork_room(res->srv->early_len + head)) return 0;
    }
    cork_put(res->srv->early, res->srv->early_len);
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
  // order it set them, and then the four it decides itself, capitalised.
  // All of that is visible to anything reading the bytes, which is what
  // `tests/extensions/` compares, and none of it was.
  if (h) {
    for (int32_t i = 0; i < h->n; i++) {
      cork_put(h->rows[i].name, (size_t)h->rows[i].name_len);
      CORK_LIT(": ");
      cork_put(h->rows[i].value, (size_t)h->rows[i].value_len);
      CORK_LIT("\r\n");
    }
  }
  if (!res->srv || !res->srv->no_date) cork_put(date_line, date_len);
  if (keep_alive) {
    // The seconds node advertises are `keepAliveTimeout`'s, and none where
    // it is off, which is what node writes then.
    CORK_LIT("Connection: keep-alive\r\n");
    double secs = c->server ? c->server->keep_alive_timeout / 1000 : 5;
    if (secs > 0) {
      CORK_LIT("Keep-Alive: timeout=");
      cork_used += put_uint(shared_cork + cork_used, (uint64_t)secs);
      CORK_LIT("\r\n");
    }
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
  } else if (!h || tsi_headers_find(h, "content-length", 14) < 0) {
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
    TsMessage *res = tsi_msg_new();
    conn_link(c, res);
    SrvRes *r = srv_of(res);
    r->done = ts_promise_new_of(s->msg_ops);
    ts_msg_dup(req);
    r->req = req;
    // One for the promise this answers with, one for the listener's argument.
    ts_promise_dup(r->done);
    TsPromise *answer = r->done;
    ts_msg_dup(req);
    void *args[2] = { req, res };
    tsi_emit(&s->on_request, args, 2);
    // After the listener has returned and not during it, which is the whole of
    // what an event surface promises: a handler registers for the body on the
    // line after it was handed the request, and a body delivered inside the
    // emit would arrive before anything had asked for it. A body whose head
    // came in one read and whose bytes are still coming waits for them.
    if (c->collecting) c->deliver_pending = 1;
    else tsi_msg_deliver_body(req, 0);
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
        if (f->expect < 0 && tsi_header_name_is(r, "expect", 6)) f->expect = i;
        break;
      case 10:
        if (f->connection < 0 && tsi_header_name_is(r, "connection", 10)) f->connection = i;
        break;
      case 14:
        if (tsi_header_name_is(r, "content-length", 14)) {
          if (f->cl < 0) f->cl = i;
          else if (f->cl_again < 0) f->cl_again = i;
        }
        break;
      case 17:
        if (f->te < 0 && tsi_header_name_is(r, "transfer-encoding", 17)) f->te = i;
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
    if (!tsi_header_fold_eq(h->rows[f->te].value, h->rows[f->te].value_len, "chunked", 7))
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
// The view `req.socket` answers, one per connection so that every request on
// it and its response answer the same object, as node's do.
// `destroy` on the view: the connection goes, and the poller's next word
// about it is what frees the rest.
static void conn_view_destroy(void *p) {
  TsHttp *c = p;
  ts_http_dup(c);
  http_shut(c);
  ts_http_drop(c);
}

static void *conn_socket(void *p, TsMessage *m) {
  TsHttp *c = p;
  (void)m;
  if (!c->socket_view) {
    c->socket_view = tsi_watch_view(c->fd);
    tsi_watch_view_owner(c->socket_view, c, conn_view_destroy);
  }
  ts_watch_dup(c->socket_view);
  return c->socket_view;
}

static void conn_forget(void *p, TsMessage *m) {
  TsHttp *c = p;
  TsMessage **at = &c->messages;
  while (*at && *at != m) at = &(*at)->conn_next;
  if (*at) *at = m->conn_next;
  m->conn = NULL;
  m->conn_ops = NULL;
  m->conn_next = NULL;
}

// `req.destroy()` and `res.destroy()`: the connection goes, and the peer
// reads a reset where the rest of the answer would have been.
static void conn_destroy(void *p, TsMessage *m) {
  TsHttp *c = p;
  (void)m;
  ts_http_dup(c);
  http_shut(c);
  ts_http_drop(c);
}

static int32_t conn_secure(void *p) {
  TsHttp *c = p;
  return c->tls != NULL || (c->server && c->server->tls != NULL);
}

static const TsConnOps conn_ops = {conn_socket, conn_forget, conn_destroy, conn_secure};

static void conn_link(TsHttp *c, TsMessage *m) {
  if (m->conn == c) return;
  if (m->conn) m->conn_ops->forget(m->conn, m);
  m->conn = c;
  m->conn_ops = &conn_ops;
  m->conn_next = c->messages;
  c->messages = m;
}

// The connection is closing: nothing may reach it through a message any
// more, and the view a program holds hears `close`.
static void conn_unlink_all(TsHttp *c) {
  while (c->messages) {
    TsMessage *m = c->messages;
    c->messages = m->conn_next;
    m->conn = NULL;
    m->conn_ops = NULL;
    m->conn_next = NULL;
    // A request still arriving was cut short, and a response not yet sent
    // closes without its `finish`; both are what node's messages report
    // when the peer goes. The message may be freed by its last listener
    // going, so it is held across the emit.
    ts_msg_dup(m);
    if (m->srv || m->complete) tsi_msg_closed(m);
    else tsi_msg_aborted(m);
    // A response the handler never finished still owes the promise its
    // dispatch is parked on, and that wait holds the connection: a request
    // left unanswered when its socket timed out kept the connection, the
    // request and the response alive for the life of the process. Settled
    // here, the wait finds the connection gone and lets go of it.
    if (m->srv) {
      SrvRes *r = srv_of(m);
      if (r->done) {
        TsPromise *p = r->done;
        r->done = NULL;
        ts_msg_dup(m);
        tsi_promise_settle_ptr(p, m);
        ts_promise_drop(p);
      }
    }
    ts_msg_drop(m);
  }
  if (c->socket_view) {
    tsi_watch_view_closed(c->socket_view);
    ts_watch_drop(c->socket_view);
    c->socket_view = NULL;
  }
}

// `req.socket` and `res.socket`, and `req.connection`, which node keeps as
// the older name for the same thing.
void *ts_msg_socket(TsMessage *m) {
  if (!m->socket) {
    // A message with no connection behind it, which is one a program built
    // or one whose connection has gone: a view with nothing in it, the way
    // node answers a destroyed socket.
    m->socket = m->conn ? m->conn_ops->socket(m->conn, m) : tsi_watch_view(-1);
    m->socket_drop = ts_watch_drop;
  }
  ts_watch_dup(m->socket);
  return m->socket;
}

static TsMessage *take_req(TsHttp *c) {
  // The last request's body buffer, given back now rather than held for the
  // life of the connection. Nothing points into it any more: a request that
  // was kept had it copied when it completed.
  body_release(c);
  c->body_len = 0;
  TsMessage *req = c->req;
  if (!req || req->rc != 1) {
    if (req) ts_msg_drop(req);
    req = tsi_msg_new();
    c->req = req;
    conn_link(c, req);
    return req;
  }
  tsi_msg_forget_line(req);
  tsi_msg_line_free(req);
  if (req->raw_owned) free((void *)(uintptr_t)req->raw);
  req->raw = NULL;
  req->raw_len = 0;
  req->raw_owned = 0;
  req->body_used = 0;
  req->closed = 0;
  req->was_aborted = 0;
  if (req->trailers) {
    ts_headers_drop(req->trailers);
    req->trailers = NULL;
  }
  if (req->stream) {
    tsi_stream_detach(req->stream);
    ts_stream_drop(req->stream);
    req->stream = NULL;
  }
  if (req->headers && req->headers->rc == 1) {
    tsi_headers_clear(req->headers);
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
  if (req->rc > 1 || is_promise) tsi_msg_detach(req);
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
    c->parked = answer;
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
    if (tsi_header_fold_eq(r->value + start, end - start, want, wn)) return 1;
  }
  return 0;
}

// Every subprotocol a client offered, as the array a `handleProtocols` hook is
// handed. `ws` passes a `Set`; an array of strings is the same thing a program
// iterates and one allocation fewer, and the field's grammar forbids a repeat
// anyway.
static TsArray *upgrade_protocols(const HeaderRow *r) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  int32_t i = 0;
  while (i < r->value_len) {
    while (i < r->value_len && (r->value[i] == ' ' || r->value[i] == ',')) i++;
    int32_t start = i;
    while (i < r->value_len && r->value[i] != ',') i++;
    int32_t end = i;
    while (end > start && r->value[end - 1] == ' ') end--;
    if (end <= start) continue;
    TsString *one = tsi_msg_str_of(r->value + start, (size_t)(end - start));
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
// The handshake's checks and what the owner agrees to, for any request that
// asked for a WebSocket: this server's own, and one a TypeScript
// `http.Server` read and handed over with its socket. Answers 0 where the
// request is no upgrade, 400 where it asked and is refused, and 1 with the
// key's row and the chosen protocol and extensions where it is taken.
int tsi_http_ws_check(void *owner, const TsUpgradeHooks *hooks, TsMessage *req, TsWsOffer *o) {
  int32_t up = tsi_headers_find(req->headers, "upgrade", 7);
  if (up < 0 || !tsi_header_fold_eq(req->headers->rows[up].value,
                         req->headers->rows[up].value_len, "websocket", 9)) {
    return 0;
  }
  int32_t conn = tsi_headers_find(req->headers, "connection", 10);
  int32_t key = tsi_headers_find(req->headers, "sec-websocket-key", 17);
  int32_t ver = tsi_headers_find(req->headers, "sec-websocket-version", 21);
  int ok = conn >= 0 && has_token(&req->headers->rows[conn], "upgrade", 7)
           && key >= 0 && req->headers->rows[key].value_len > 0 && ver >= 0
           && tsi_header_fold_eq(req->headers->rows[ver].value,
                      req->headers->rows[ver].value_len, "13", 2)
           && req->method_len == 3 && tsi_header_fold_eq(req->method, 3, "get", 3);
  if (!ok) return 400;
  // Which targets this server takes, which is `ws`'s `path` option. A request
  // for another one is answered 400 before anything is handed over, so a
  // target nothing serves costs the parse and no socket at all.
  if (hooks && hooks->accepts
      && !hooks->accepts(owner, req->url, (size_t)req->url_len, req)) {
    return 400;
  }
  o->key_row = key;
  o->proto_len = 0;
  o->ext_len = 0;
  int32_t proto = tsi_headers_find(req->headers, "sec-websocket-protocol", 22);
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
    if (end > start && (size_t)(end - start) < sizeof o->proto) {
      memcpy(o->proto, r->value + start, (size_t)(end - start));
      o->proto_len = (size_t)(end - start);
    }
    if (hooks && hooks->protocol) {
      TsArray *offered = upgrade_protocols(r);
      size_t chosen = 0;
      hooks->protocol(owner, offered, req, o->proto, sizeof o->proto, &chosen);
      ts_array_drop(offered);
      // The empty string is what `handleProtocols` returning `false` means: no
      // `Sec-WebSocket-Protocol` field at all rather than an empty one.
      o->proto_len = chosen;
    }
  }
  // What the two ends agree to speak on top of the framing, which today is
  // `permessage-deflate` or nothing.
  int32_t ext = tsi_headers_find(req->headers, "sec-websocket-extensions", 24);
  if (ext >= 0 && hooks && hooks->extensions) {
    const HeaderRow *r = &req->headers->rows[ext];
    size_t chosen = 0;
    hooks->extensions(owner, r->value, (size_t)r->value_len, o->ext, sizeof o->ext, &chosen);
    o->ext_len = chosen;
  }
  return 1;
}

// The key a checked handshake carries, which the accept answer is made from.
const char *tsi_http_ws_key(TsMessage *req, const TsWsOffer *o, size_t *len) {
  *len = (size_t)req->headers->rows[o->key_row].value_len;
  return req->headers->rows[o->key_row].value;
}

static int try_upgrade(TsHttp *c, TsMessage *req, char *buf, size_t len,
                       size_t used) {
  TsWsOffer o;
  int checked = tsi_http_ws_check(c->server->up_owner, c->server->up_hooks, req, &o);
  if (checked == 0) return 0;
  if (checked == 400) {
    send_error(c, 400);
    return 1;
  }
  int32_t key = o.key_row;
  const char *pname = o.proto_len ? o.proto : NULL;
  size_t pn = o.proto_len;
  const char *ename = o.ext_len ? o.ext : NULL;
  size_t en = o.ext_len;

  // The headers and the target are borrowed out of the read buffer, which is
  // about to belong to somebody else.
  tsi_msg_detach(req);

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
  if (!req->headers) req->headers = tsi_headers_new(0);
  for (size_t i = 0; i < nrows; i++) {
    tsi_headers_borrow(req->headers, rows[i].name, rows[i].name_len, rows[i].value,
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
    if (!tsi_header_fold_eq(r->value, r->value_len, "100-continue", 12)) {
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
    tsi_msg_detach(req);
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
      // declared one is. What it leaves is the trailer section, which ends
      // with a blank line: read here where all of it is, and gathered across
      // reads where it is not.
      req->raw = buf + used;
      req->raw_len = (int64_t)decoded;
      const char *tail = buf + used + decoded;
      size_t section = 0;
      int scanned = tsi_trailers_scan(tail, (size_t)left, &section);
      if (scanned < 0 || (scanned > 0 && !tsi_msg_take_trailers(req, tail, section))) {
        send_error(c, 400);
        return -1;
      }
      if (scanned == 0) {
        if (!trailer_gather(c, tail, (size_t)left)) return -1;
        c->trailing = 1;
        c->chunked = 1;
        c->collecting = 1;
        tsi_msg_detach(req);
        if (!dispatch(c, req, keep, parked)) return -1;
        return (int)len;
      }
      if (!dispatch(c, req, keep, parked)) return -1;
      return used + (int)(after - (size_t)left) + (int)section;
    }
    tsi_msg_detach(req);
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
// Bytes of a trailer section that is still arriving. Bounded, because the
// peer decides how long it is: node's `maxHeaderSize` is the same bound on
// the head.
static int trailer_gather(TsHttp *c, const char *p, size_t n) {
  if (c->trailer_len + n > 16384) {
    send_error(c, 431);
    return 0;
  }
  char *grown = realloc(c->trailer_buf, c->trailer_len + n + 1);
  if (!grown) {
    send_error(c, 500);
    return 0;
  }
  c->trailer_buf = grown;
  memcpy(c->trailer_buf + c->trailer_len, p, n);
  c->trailer_len += n;
  return 1;
}

static void body_finished(TsHttp *c) {
  c->collecting = 0;
  c->trailing = 0;
  c->trailer_len = 0;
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
      if (req->rc > 1) tsi_msg_detach(req);
    }
  }
  // A `text()`, `bytes()`, `json()` or `arrayBuffer()` that asked before the
  // bytes were here.
  if (req) tsi_msg_body_settled(req);
  if (req && c->deliver_pending) {
    c->deliver_pending = 0;
    tsi_msg_deliver_body(req, 0);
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
  if (c->trailing) {
    // The last chunk has arrived; what is arriving now is the trailer
    // section, up to its blank line.
    if (!trailer_gather(c, buf, len)) return -1;
    size_t section = 0;
    int scanned = tsi_trailers_scan(c->trailer_buf, c->trailer_len, &section);
    if (scanned < 0 || (scanned > 0 && !tsi_msg_take_trailers(c->req, c->trailer_buf, section))) {
      send_error(c, 400);
      return -1;
    }
    if (scanned == 0) return (int)len;
    consumed = len - (c->trailer_len - section);
    c->trailing = 0;
    c->trailer_len = 0;
  } else if (c->chunked) {
    size_t decoded = len;
    ssize_t left = phr_decode_chunked(&c->chunk, buf, &decoded);
    if (left == -1) {
      send_error(c, 400);
      return -1;
    }
    if (!body_take(c, buf, decoded)) return -1;
    if (left < 0) return (int)len;
    // The trailer section follows the last chunk, whole or not yet.
    const char *tail = buf + (len - (size_t)left);
    size_t section = 0;
    int scanned = tsi_trailers_scan(tail, (size_t)left, &section);
    if (scanned < 0 || (scanned > 0 && !tsi_msg_take_trailers(c->req, tail, section))) {
      send_error(c, 400);
      return -1;
    }
    if (scanned == 0) {
      if (!trailer_gather(c, tail, (size_t)left)) return -1;
      c->trailing = 1;
      return (int)len;
    }
    consumed = len - (size_t)left + section;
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
    c->last_active = http_now_ms();
    if (c->request_started == 0) c->request_started = c->last_active;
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
  c->parked = NULL;
  if (c->fd < 0 || c->shutting) return;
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
  c->last_active = http_now_ms();
  c->request_started = 0;
  c->served = 1;
  // Node's order once the response has left for the socket, which is now:
  // the callbacks `end` was given, `finish`, the request's `close` and then
  // the response's. From node 26.9 a request that arrived whole is destroyed
  // at once rather than a tick later, so its `close` comes first.
  if (ok > 0 && res->srv) {
    res->srv->finished = 1;
    tsi_emit0(&res->srv->end_callbacks);
    tsi_listeners_free(&res->srv->end_callbacks);
    tsi_emit0(&res->on_finish);
    if (res->srv->req) tsi_msg_closed(res->srv->req);
    tsi_msg_closed(res);
  }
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

static void adopt_conn(TsHttp *s, int fd);

#if SERVE_THREADS
// A connection accepted here and answered on another thread.
typedef struct Handoff {
  TsWork work;
  // Written by `tsi_worker_hand` before it posts the work, under the lock
  // the other thread takes to run it: written after, the thread could run
  // the work first and read nothing here.
  void *server;
  int fd;
} Handoff;

static void handoff_done(TsWork *w) {
  Handoff *h = tsi_work_record(Handoff, w);
  if (h->server && shared_ready()) adopt_conn((TsHttp *)h->server, h->fd);
  else close(h->fd);
  free(h);
}

// The threads of `serve({ workers })` take connections in turn, this one
// among them, so each answers its share on its own loop. One accepting for
// all is what keeps that even: several threads woken by one listening socket
// race for it, and the one that wins takes every connection waiting.
static int hand_off(TsHttp *s, int fd) {
  int32_t pick = s->next_thread % (s->nthreads + 1);
  s->next_thread++;
  if (pick == 0) return 0;
  Handoff *h = malloc(sizeof *h);
  if (!h) return 0;
  memset(h, 0, sizeof *h);
  h->work.done = handoff_done;
  h->fd = fd;
  if (!tsi_worker_hand(s->threads[pick - 1], &h->work, &h->server)) {
    free(h);
    return 0;
  }
  return 1;
}
#endif

static void listener_readable(TsHttp *s) {
  for (;;) {
    int fd = accept(s->fd, NULL, NULL);
    if (fd < 0) {
      if (errno == EINTR) continue;
      return;
    }
    tsi_socket_prepare(fd);
#if SERVE_THREADS
    if (s->nthreads > 0 && hand_off(s, fd)) continue;
#endif
    adopt_conn(s, fd);
  }
}

static void adopt_conn(TsHttp *s, int fd) {
  {
    TsHttp *c = http_new(fd, ROLE_CONN);
    if (s->tls) {
      c->tls = s->ctx_wrap(s->tls, fd, &c->tls_ops);
      if (!c->tls) {
        http_shut(c);
        ts_http_drop(c);
        return;
      }
    }
    ts_http_dup(s);
    c->server = s;
    c->conn_next = s->conns;
    if (c->conn_next) c->conn_next->conn_at = &c->conn_next;
    s->conns = c;
    c->conn_at = &s->conns;
    sweep_arm(s);
    // Registered for reading once, for the life of the connection. A server
    // always has somewhere to put the next request, so unlike a plain socket
    // there is nothing to disarm between two of them.
    if (!http_arm(c, TS_POLL_READ)) {
      http_shut(c);
    }
    // Node's `connection`, handed the socket: the same view `req.socket`
    // answers, built now only because something asked to be told.
    if (tsi_listening(s->on_connection) && c->fd >= 0) {
      void *view = conn_socket(c, NULL);
      tsi_emit1(&s->on_connection, view);
      // The listener took whatever reference it wanted; this one was ours.
      ts_watch_drop(view);
    }
    ts_http_drop(c);
  }
}

// ------------------------------------------------------------- the sweep

typedef struct SweepWait {
  TsHttp *s;
  TsPromise *p;
} SweepWait;

static void sweep_wait_drop(void *p) {
  SweepWait *w = p;
  ts_promise_drop(w->p);
  ts_http_drop(w->s);
  free(w);
}

static void sweep_cancel(TsHttp *s) {
  if (!s->sweep) return;
  tsi_timer_cancel(s->sweep);
  ts_promise_drop(s->sweep);
  s->sweep = NULL;
}

static void sweep_tick(void *p);

// One tick a second while any connection is open. The timer holds the
// listener, which is what a server with connections is entitled to anyway.
static void sweep_arm(TsHttp *s) {
  if (s->sweep || !s->conns) return;
  if (!(s->keep_alive_timeout > 0) && !(s->timeout > 0) && !(s->headers_timeout > 0) &&
      !(s->request_timeout > 0)) {
    return;
  }
  TsPromise *t = ts_timer(1000);
  s->sweep = t;
  SweepWait *w = malloc(sizeof *w);
  if (!w) trap("out of memory arming a server's sweep");
  w->s = s;
  ts_http_dup(s);
  w->p = t;
  ts_promise_dup(t);
  tsi_promise_continue(t, sweep_tick, w, sweep_wait_drop);
}

// What the sweep does to a connection that has run out a timeout, which is
// node's socket timer read off `_http_server.js`: a connection idle after a
// response is given `keepAliveTimeout` and node's second of slack, one that
// is busy or arriving is given `timeout`, and either running out is the
// server's `timeout` event with the socket, or the connection closed where
// nothing listens. A request whose head or whole has taken longer than
// `headersTimeout` or `requestTimeout` is answered 408 and closed.
static void sweep_tick(void *p) {
  SweepWait *w = p;
  TsHttp *s = w->s;
  if (s->sweep != w->p) return;
  ts_promise_drop(s->sweep);
  s->sweep = NULL;
  if (s->fd < 0 && !s->draining) return;
  double now = http_now_ms();
  TsHttp *c = s->conns;
  while (c) {
    TsHttp *next = c->conn_next;
    ts_http_dup(c);
    int idle = conn_idle(c);
    int arriving = c->request_started > 0 && !c->waiting;
    double limit = idle ? (c->served && s->keep_alive_timeout > 0 ? s->keep_alive_timeout + 1000 : 0)
                        : s->timeout;
    // Each timer's own deadline, and the earliest that has passed is the
    // one that fires: node's are separate timers and a second's sweep sees
    // two at once.
    double at_quiet = limit > 0 ? c->last_active + limit : 0;
    double at_head = arriving && s->headers_timeout > 0 && c->partial_len > c->partial_off &&
                             !c->collecting
                         ? c->request_started + s->headers_timeout
                         : 0;
    double at_request = arriving && s->request_timeout > 0 && c->collecting
                            ? c->request_started + s->request_timeout
                            : 0;
    double due = 0;
    int what = 0;
    if (at_quiet > 0 && at_quiet <= now) { due = at_quiet; what = 1; }
    if (at_head > 0 && at_head <= now && (!due || at_head < due)) { due = at_head; what = 2; }
    if (at_request > 0 && at_request <= now && (!due || at_request < due)) { what = 2; }
    if (what == 2) {
      send_error(c, 408);
    } else if (what == 1) {
      c->last_active = now;
      if (tsi_listening(s->on_timeout)) {
        void *view = conn_socket(c, NULL);
        tsi_emit1(&s->on_timeout, view);
        ts_watch_drop(view);
      } else {
        http_shut(c);
      }
    }
    ts_http_drop(c);
    c = next;
  }
  sweep_arm(s);
}

// Node's four, readable and writable; `setTimeout(ms[, callback])` is the
// second with the callback a `timeout` listener.
double ts_http_keep_alive_timeout(TsHttp *h) { return h->keep_alive_timeout; }
void ts_http_set_keep_alive_timeout(TsHttp *h, double ms) {
  h->keep_alive_timeout = ms > 0 ? ms : 0;
  sweep_arm(h);
}
double ts_http_timeout(TsHttp *h) { return h->timeout; }
void ts_http_set_timeout(TsHttp *h, double ms) {
  h->timeout = ms > 0 ? ms : 0;
  sweep_arm(h);
}
double ts_http_headers_timeout(TsHttp *h) { return h->headers_timeout; }
void ts_http_set_headers_timeout(TsHttp *h, double ms) {
  h->headers_timeout = ms > 0 ? ms : 0;
  sweep_arm(h);
}
double ts_http_request_timeout(TsHttp *h) { return h->request_timeout; }
void ts_http_set_request_timeout(TsHttp *h, double ms) {
  h->request_timeout = ms > 0 ? ms : 0;
  sweep_arm(h);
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

#if SERVE_THREADS
// The rest of the threads `serve({ workers })` asked for, each handed its own
// copy of the listening socket: the kernel wakes whichever is waiting when a
// connection arrives, and each thread then answers it on its own loop with
// its own instance of every module, so nothing is shared and nothing locks.
static void serve_spawn(TsHttp *s) {
  int32_t n = s->spawn;
  s->spawn = 0;
  s->threads = calloc((size_t)n, sizeof *s->threads);
  if (!s->threads) return;
  for (int32_t i = 0; i < n; i++) {
    TsServeJoin join;
    memset(&join, 0, sizeof join);
    join.wanted = 1;
    join.port = s->local_port;
    snprintf(join.address, sizeof join.address, "%s", s->local);
    void *w = tsi_worker_serving(s->spawn_entry, s->spawn_end, &join);
    if (!w) break;
    s->threads[s->nthreads++] = w;
  }
}
#endif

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
#if SERVE_THREADS
  if (s->spawn > 0) serve_spawn(s);
#endif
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

// `serve({ workers })`. The first thread binds and starts the rest once the
// socket is listening; each of those runs the file that called `serve` up to
// this call, which joins the socket it was handed and answers a promise that
// never settles, so what the file does after `serve` is the first thread's
// alone.
TsPromise *ts_serve_workers(TsString *host, double port, void *handler, double workers,
                            void (*entry)(void), void (*end)(void)) {
#if SERVE_THREADS
  TsServeJoin *join = tsi_serve_join;
  if (join && join->wanted) {
    tsi_serve_join = NULL;
    join->wanted = 0;
    // A server with no socket of its own: the first thread accepts, and
    // hands this one its share of the connections.
    TsHttp *s = http_new(-1, ROLE_LISTEN);
    if (handler) {
      ts_obj_dup(handler);
      s->handler = handler;
    }
    s->done = ts_promise_new_of(NULL);
    s->local_port = join->port;
    snprintf(s->local, sizeof s->local, "%s", join->address);
    if (shared_ready()) tsi_serve_joined(join, s, tsi_loop_queue());
    tsi_serve_forever();
  }
#endif
  if (!(workers >= 1) || workers != (double)(int32_t)workers) {
    tsi_throw_named("RangeError", "serve's `workers` is a whole number of threads, one or more");
  }
#if !SERVE_THREADS
  if (workers > 1) {
    tsi_throw_named("RangeError", "serve's `workers` above one needs threads, and this build carries none; "
                                  "`wasm32-wasip1-threads` does");
  }
#endif
  TsHttp *s = http_new(-1, ROLE_LISTEN);
  if (handler) {
    ts_obj_dup(handler);
    s->handler = handler;
  }
  s->done = ts_promise_new_of(NULL);
  s->spawn = (int32_t)workers - 1;
  s->spawn_entry = entry;
  s->spawn_end = end;
  return tsi_http_bind(host, port, s);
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
  // The other threads close what they have open by ending, which is what
  // terminating one does: its loop stops at the next turn.
#if SERVE_THREADS
  for (int32_t i = 0; i < h->nthreads; i++) ts_promise_drop(ts_worker_terminate(h->threads[i]));
#endif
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

// A connection with nothing in flight: no handler waiting to answer, no body
// arriving, no request half read and nothing rendered and unsent. Node's
// `closeIdleConnections` reads the same state off its parser.
static int conn_idle(const TsHttp *c) {
  return !c->waiting && !c->collecting && !c->held &&
         c->partial_len == c->partial_off && c->pending_len == c->pending_off;
}

// The last connection has gone from a server that was closing: `close` is
// its last event, and the listeners go with it for the reason a socket's do
// at its end.
static void http_closed(TsHttp *s) {
  s->draining = 0;
  sweep_cancel(s);
  if (s->done && !ts_promise_settled(s->done)) tsi_promise_settle_void(s->done);
  tsi_emit0(&s->on_close);
  http_events_free(s);
}

// Node's `server.close()`: no more connections are accepted, the idle ones
// close now, which node has done since 19, and the busy ones once they have
// answered. The promise, which is `done`'s, settles when the last has gone,
// and that is also when `close` fires. A callback written at the call is a
// one-time `close` listener, which is what node registers it as.
TsPromise *ts_http_close_node(TsHttp *h) {
  if (h->done) ts_promise_dup(h->done);
  TsPromise *p = h->done ? h->done : tsi_promise_for_void();
  if (h->draining) return p;
  h->draining = 1;
  http_shut(h);
  TsHttp *c = h->conns;
  while (c) {
    TsHttp *next = c->conn_next;
    if (conn_idle(c)) {
      ts_http_dup(c);
      http_shut(c);
      ts_http_drop(c);
    } else {
      c->closing = 1;
    }
    c = next;
  }
  if (!h->conns) http_closed(h);
  return p;
}

// Whether the listener is bound and open, which it is from `listen` until
// `close`.
int32_t ts_http_listening(TsHttp *h) { return h->fd >= 0 && !h->draining; }

// `closeAllConnections` and `closeIdleConnections`, which are the two halves
// of `close` as calls of their own.
void ts_http_close_connections(TsHttp *h, int32_t idle_only) {
  TsHttp *c = h->conns;
  while (c) {
    TsHttp *next = c->conn_next;
    if (!idle_only || conn_idle(c)) {
      ts_http_dup(c);
      http_shut(c);
      ts_http_drop(c);
    }
    c = next;
  }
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

// One chunk, framed. A zero-length chunk is what ends the body, so there is
// never one before that.
static void srv_frame(TsMessage *m, const char *data, int64_t n) {
  if (n <= 0) return;
  char head[24];
  int k = snprintf(head, sizeof head, "%llx\r\n", (unsigned long long)n);
  srv_append(m, head, k);
  srv_append(m, data, n);
  srv_append(m, "\r\n", 2);
}

// What was written while the message was corked, as the one chunk node sends
// for it.
static void srv_uncork(TsMessage *m) {
  SrvRes *r = srv_of(m);
  srv_frame(m, r->pend, r->pend_len);
  r->pend_len = 0;
}

static void srv_uncork_tick(void *ctx) {
  TsMessage *m = ctx;
  SrvRes *r = srv_of(m);
  if (r->corked) {
    r->corked = 0;
    srv_uncork(m);
  }
}

static void srv_uncork_drop(void *ctx) { ts_msg_drop(ctx); }

static void srv_pend(TsMessage *m, const char *data, int64_t n) {
  SrvRes *r = srv_of(m);
  if (n <= 0) return;
  if (r->pend_len + n > r->pend_cap) {
    int64_t want = r->pend_cap ? r->pend_cap * 2 : 256;
    while (want < r->pend_len + n) want *= 2;
    char *grown = realloc(r->pend, (size_t)want);
    if (!grown) trap("out of memory building a response");
    r->pend = grown;
    r->pend_cap = want;
  }
  memcpy(r->pend + r->pend_len, data, (size_t)n);
  r->pend_len += n;
}

// A `write`, which corks the message if nothing has this tick: what follows
// in the same tick joins its chunk, and the tick queue sends it.
static void srv_write(TsMessage *m, const char *data, int64_t n) {
  SrvRes *r = srv_of(m);
  r->chunked = 1;
  r->head_sent = 1;
  if (r->ended) return;
  if (!r->corked) {
    r->corked = 1;
    ts_msg_dup(m);
    tsi_defer_tick(srv_uncork_tick, m, srv_uncork_drop);
  }
  srv_pend(m, data, n);
}

void ts_res_write(TsMessage *m, TsString *chunk) {
  if (!chunk) return;
  srv_write(m, tsi_utf8(chunk), chunk->len);
}

void ts_res_write_bytes(TsMessage *m, TsArray *chunk) {
  if (!chunk) return;
  srv_write(m, chunk->data, chunk->len);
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
  // Whatever this tick wrote goes out first, as its one chunk; the uncork
  // still queued finds nothing left.
  if (r->corked) {
    r->corked = 0;
    srv_uncork(m);
  }
  // The last chunk, which is what says the body is over when there is no
  // length to have said it, and the trailers between it and the blank
  // line where `addTrailers` gave some. Node drops them from a response
  // that was not chunked, and so does this.
  if (r->chunked) {
    srv_append(m, "0\r\n", 3);
    if (r->trailers) {
      for (int32_t i = 0; i < r->trailers->n; i++) {
        const HeaderRow *row = &r->trailers->rows[i];
        srv_append(m, row->name, row->name_len);
        srv_append(m, ": ", 2);
        srv_append(m, row->value, row->value_len);
        srv_append(m, "\r\n", 2);
      }
    }
    srv_append(m, "\r\n", 2);
  }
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
// `end`'s chunk after a `write`, which joins that tick's chunk while the
// message is still corked and is a chunk of its own after the tick has sent
// it.
static void srv_end_chunk(TsMessage *m, const char *data, int64_t n) {
  SrvRes *r = srv_of(m);
  if (!r->chunked) srv_append(m, data, n);
  else if (r->corked) srv_pend(m, data, n);
  else srv_frame(m, data, n);
}

void ts_res_end_str(TsMessage *m, TsString *chunk) {
  if (chunk && !srv_of(m)->ended) srv_end_chunk(m, tsi_utf8(chunk), chunk->len);
  res_finish(m);
}

void ts_res_end_bytes(TsMessage *m, TsArray *chunk) {
  if (chunk && !srv_of(m)->ended) srv_end_chunk(m, chunk->data, chunk->len);
  res_finish(m);
}
// The listeners, whose lists and rules are `emitter.h`'s. What is here is
// which events a server has and when each fires.
static void http_events_free(TsHttp *h) {
  tsi_listeners_free(&h->on_request);
  tsi_listeners_free(&h->on_timeout);
  tsi_listeners_free(&h->on_connection);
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
TS_HTTP_ON(ts_http_on_timeout, on_timeout)
TS_HTTP_ON(ts_http_on_connection, on_connection)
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
  if (!m->headers) m->headers = tsi_headers_new(1);
  ts_headers_set(m->headers, name, value);
}

// Every row of a `Headers`, set as `setHeader` would each.
TsMessage *ts_res_set_headers(TsMessage *m, TsHeaders *from) {
  if (!m->headers) m->headers = tsi_headers_new(1);
  int32_t n = tsi_headers_count(from);
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen, vlen;
    tsi_headers_at(from, i, &name, &nlen, &value, &vlen);
    TsString *k = tsi_msg_str_of(name, nlen);
    TsString *v = tsi_msg_str_of(value, vlen);
    ts_headers_set(m->headers, k, v);
    ts_str_drop(k);
    ts_str_drop(v);
  }
  ts_msg_dup(m);
  return m;
}

// The names as they were set, which is what the rows hold: folding is
// `getHeaderNames`'s and the wire's.
TsArray *ts_res_raw_header_names(TsMessage *m) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (!m->headers) return out;
  for (int32_t i = 0; i < m->headers->n; i++) {
    const HeaderRow *r = &m->headers->rows[i];
    ts_store_ptr(ts_array_push_slot(out), tsi_msg_str_of(r->name, (size_t)r->name_len));
  }
  return out;
}

double ts_res_writable_length(TsMessage *m) {
  if (!m->srv) return 0;
  const SrvRes *r = m->srv;
  // A corked chunk counts as the framed chunk it will be, as node counts it.
  int64_t pending = 0;
  if (r->pend_len) {
    char head[24];
    pending = r->pend_len + snprintf(head, sizeof head, "%llx", (unsigned long long)r->pend_len) + 4;
  }
  return (double)(r->len + pending);
}

TsMessage *ts_res_req(TsMessage *m) {
  TsMessage *req = m->srv ? m->srv->req : NULL;
  if (!req) tsi_throw_message("this response answers no request");
  ts_msg_dup(req);
  return req;
}

int32_t ts_res_writable_finished(TsMessage *m) { return m->srv && m->srv->finished; }
int32_t ts_res_send_date(TsMessage *m) { return !m->srv || !m->srv->no_date; }
void ts_res_set_send_date(TsMessage *m, int32_t send) { srv_of(m)->no_date = !send; }

TsMessage *ts_msg_destroy(TsMessage *m);
void ts_res_destroy(TsMessage *m) {
  TsMessage *kept = ts_msg_destroy(m);
  ts_msg_drop(kept);
}

// `writeEarlyHints({ link, ... })`, rendered now and sent ahead of the
// response: a 103 with the fields given, `link` being the one the standard
// names and the rest passed through as written.
void ts_res_early_hint(TsMessage *m, TsString *name, TsString *value) {
  SrvRes *r = srv_of(m);
  size_t nl = (size_t)name->len, vl = (size_t)value->len;
  int first = r->early_len == 0 || memcmp(r->early + r->early_len - 4, "\r\n\r\n", 4) == 0;
  size_t need = (first ? 26 : 0) + nl + 2 + vl + 2;
  char *grown = realloc(r->early, r->early_len + need + 1);
  if (!grown) trap("out of memory writing early hints");
  r->early = grown;
  if (first) {
    memcpy(r->early + r->early_len, "HTTP/1.1 103 Early Hints\r\n", 26);
    r->early_len += 26;
  }
  memcpy(r->early + r->early_len, tsi_bytes(name), nl);
  r->early_len += nl;
  memcpy(r->early + r->early_len, ": ", 2);
  r->early_len += 2;
  memcpy(r->early + r->early_len, tsi_bytes(value), vl);
  r->early_len += vl;
  memcpy(r->early + r->early_len, "\r\n", 2);
  r->early_len += 2;
}

// A list of values under one name, joined with `, ` into one row, which is
// how node writes several `Link`s.
void ts_res_early_hint_list(TsMessage *m, TsString *name, TsArray *values) {
  size_t total = 0;
  for (int64_t i = 0; i < values->len; i++) {
    TsString *v = ts_load_ptr(values->data + i * values->elem_size);
    total += (size_t)v->len + 2;
  }
  char *joined = malloc(total + 1);
  if (!joined) trap("out of memory writing early hints");
  size_t at = 0;
  for (int64_t i = 0; i < values->len; i++) {
    TsString *v = ts_load_ptr(values->data + i * values->elem_size);
    if (i) {
      memcpy(joined + at, ", ", 2);
      at += 2;
    }
    memcpy(joined + at, tsi_bytes(v), (size_t)v->len);
    at += (size_t)v->len;
  }
  joined[at] = '\0';
  TsString *one = ts_str_new_lit(joined);
  free(joined);
  ts_res_early_hint(m, name, one);
  ts_str_drop(one);
}

// The blank line that ends one informational response.
void ts_res_early_hint_end(TsMessage *m) {
  SrvRes *r = srv_of(m);
  char *grown = realloc(r->early, r->early_len + 3);
  if (!grown) trap("out of memory writing early hints");
  r->early = grown;
  memcpy(r->early + r->early_len, "\r\n", 2);
  r->early_len += 2;
}

// `end(callback)`: node runs these before `finish`, in the order given.
void ts_res_end_callback(TsMessage *m, void *cb) {
  tsi_listen(&srv_of(m)->end_callbacks, cb, 1);
}

void ts_res_add_trailer(TsMessage *m, TsString *name, TsString *value) {
  SrvRes *r = srv_of(m);
  if (!r->trailers) r->trailers = tsi_headers_new(1);
  ts_headers_set(r->trailers, name, value);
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
    TsString *k = tsi_msg_str_of(key, (size_t)n);
    uint64_t *slot = ts_map_insert(out, 0, k);
    *slot = tsi_ptr_word(ts_str_new_lit(text));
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
  TsArray *out = ts_array_new(TS_PTR, (int64_t)n, &ts_elem_str);
  for (size_t i = 0; i < n; i++) {
    ts_store_ptr(out->data + (int64_t)i * TS_PTR, ts_str_new_lit(names[i]));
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
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (!m->headers) return out;
  for (int32_t i = 0; i < m->headers->n; i++) {
    ts_store_ptr(ts_array_push_slot(out), tsi_header_name_of(&m->headers->rows[i]));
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
  if (!m->headers || tsi_headers_find(m->headers, "content-length", 14) < 0) {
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
