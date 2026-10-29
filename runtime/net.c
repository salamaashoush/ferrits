// Sockets: the descriptor the loop watches, and who owns it.
//
// The lifetime is the design here, and it is why a watched descriptor is a
// counted object rather than a row in a table the poller keeps. Two things
// hold a watcher: the program, for as long as its socket is in scope, and the
// poller, for as long as the descriptor is registered. So a socket dropped
// with a read outstanding stays alive until the read settles, and one whose
// read has settled and whose program has forgotten it closes at once rather
// than at exit.
//
// The hazard that shape is against: an event batch can name a watcher that an
// earlier event in the same batch freed. `deliver` in `async.c` holds a
// reference on every tag before it hands any of them over, which is why
// everything below may release the poller's reference in the middle of
// handling an event without the next event reading freed memory.
//
// Nothing here goes to the threadpool except the name lookup. A socket is
// non-blocking and every transfer happens on the loop thread the moment the
// descriptor says it can, so there is no thread hand-off, no second thread
// touching a counted value, and no copy of the bytes: a read fills the
// program's own `Uint8Array` where it lies.
#include "net.h"

#include "addr.h"
#include "async.h"
#include "emitter.h"
#include "except.h"
#include "collections.h"
#include "fs.h"
#include "http.h"
#include "poll.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>


// ---------------------------------------------------------------- watcher

// What a socket is waiting for in one direction. `accept` and `read` are the
// readable ones and `connect` and `write` the writable ones, which is why
// there are two slots rather than a queue: the two directions are independent
// and neither has more than one answer outstanding.
enum { OP_IDLE = 0, OP_CONNECT, OP_ACCEPT, OP_READ, OP_WRITE, OP_HANDSHAKE };

typedef struct WatchOp {
  int32_t kind;
  // The promise this operation settles, with a reference of its own: the
  // program's `await` holds one and this holds the other, so a program that
  // drops the promise cannot leave the completion writing into freed memory.
  TsPromise *promise;
  // The bytes a read fills or a write drains, held for the same reason.
  TsArray *buf;
  // How much of a write has gone. A stream socket takes what it can and says
  // so, so a write that is asked for is not a write that happened.
  int64_t off;
  // Which readiness this operation is waiting for, where it is not the one its
  // direction implies. Zero is the direction's own.
  //
  // Only TLS sets it, and it is why it exists: a record is a unit, so a read
  // that arrives mid-record has to write the rest of a handshake flight before
  // it can answer, and `SSL_read` says so with `SSL_ERROR_WANT_WRITE`. A read
  // registered for readability alone would then wait for bytes the peer is
  // waiting for this side to ask for.
  int32_t want;
} WatchOp;

// What `req.socket`'s listeners and idle clock hold, a side allocation because
// a `net/promises` socket never has one. The lists themselves, and every rule
// about how they are added to, walked and removed from, are `emitter.h`'s.
typedef struct WatchEvents {
  TsListener *on_close;
  TsListener *on_error;
  TsListener *on_timeout;
  // Whether `close` has already been delivered, which node does once.
  int32_t closed;
  // `setTimeout`: the idle time after which `timeout` fires, and the timer
  // armed for it.
  double timeout;
  TsPromise *timer;
} WatchEvents;

typedef struct NetWork NetWork;
static void net_free(NetWork *n);
static int connect_next(TsWatch *w, NetWork *n);
static void *connect_error(const TsWatch *w, const NetWork *n, int err);

typedef struct TsWatch {
  int32_t rc;
  int32_t kind;
  // -1 once closed. Closing twice is not an error and the second one resolves,
  // exactly as a `FileHandle`'s does.
  int fd;
  // What the poller holds for this descriptor right now, which is the `was`
  // every change is against. The poller keeps no table of its own, so this is
  // the only record of it.
  int32_t interest;
  int32_t local_port;
  int32_t peer_port;
  // Where this socket is, as text, for the address a program reads and for the
  // error a failed connect prints. Node names the address it resolved rather
  // than the host that was written, so this is filled from the `sockaddr`.
  char local[INET6_ADDRSTRLEN];
  char peer[INET6_ADDRSTRLEN];
  WatchOp rd;
  WatchOp wr;
  // NULL until the program registers its first listener.
  WatchEvents *ev;
  // The record layer, where there is one. Null for a plain socket, and this
  // file never names anything inside it: `net.h` carries why.
  void *tls;
  const TsTlsOps *tls_ops;
  // A view over a descriptor another unit owns and polls, which is what
  // `req.socket` on an HTTP connection is. The addresses are the
  // connection's and the socket options reach it; reading, writing and
  // closing the descriptor are the owner's, so each is refused by name and
  // `destroy` shuts the connection down for the owner to notice.
  int32_t borrowed;
  // The lookup a connect is working through, kept until it has taken or
  // every address has refused; NULL otherwise. `connect_next` reads it.
  struct NetWork *retry;
  // A view's owner and how `destroy` reaches it, cleared when the owner
  // says the connection has gone.
  void *owner;
  void (*owner_destroy)(void *owner);
  // Parked in a pool: `tsi_watch_park`.
  void (*parked)(void *ctx, TsWatch *w);
  void *parked_ctx;
} TsWatch;

void ts_watch_dup(void *p) {
  TsWatch *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("dup of a socket whose count is already negative", w);
  if (w->kind != TS_OBJ_WATCH)
    rc_fail("dup of a socket with a corrupt kind, probably already freed", w);
#endif
  w->rc++;
}

static void watch_shut(TsWatch *w);
static void watch_events_free(TsWatch *w);

void ts_watch_drop(void *p) {
  TsWatch *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("drop of a socket whose count is already negative", w);
  if (w->kind != TS_OBJ_WATCH)
    rc_fail("drop of a socket with a corrupt kind, probably already freed", w);
#endif
  if (--w->rc > 0) return;
  // Nothing can be registered here: a registration holds a reference of its
  // own, so a count that has reached zero means the poller has already let go.
  // The descriptor still has to go back, which is what makes a socket owned
  // rather than a number that happens to be open.
  watch_shut(w);
  watch_events_free(w);
  if (w->retry) net_free(w->retry);
  ts_free(w, (int64_t)sizeof(TsWatch));
}

TS_ELEM_OPS(ts_elem_watch, void, ts_watch_dup, ts_watch_drop);

static TsWatch *watch_new(int fd) {
  TsWatch *w = ts_alloc((int64_t)sizeof(TsWatch));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WATCH;
  w->fd = fd;
  return w;
}

// A descriptor somebody else opened, accepted and prepared, handed over whole.
//
// `runtime/ws.c` is the caller: an HTTP connection carrying `Upgrade` stops
// being an HTTP connection, and what it hands over is exactly this. There is
// nothing to prepare, the server already having done it, and nothing to
// connect: the socket is open and the peer is on the other end of it.
TsWatch *tsi_watch_adopt(int fd) { return watch_new(fd); }

// What the poller should hold for this socket: whichever directions have an
// operation waiting, and nothing when neither does.
//
// The poller is level-triggered, so a descriptor left registered with nothing
// waiting on it reports ready on every pass and spins the loop at full tilt.
// Recomputing this after every settle is what stops that, and it is what a
// promise-shaped API owes that a callback-shaped one does not: node keeps a
// socket registered because it always has somewhere to deliver the bytes.
static int watch_want(const TsWatch *w) {
  int mask = 0;
  if (w->rd.kind) mask |= w->rd.want ? w->rd.want : TS_POLL_READ;
  if (w->wr.kind) mask |= w->wr.want ? w->wr.want : TS_POLL_WRITE;
  return mask;
}

// Makes the registration match. Answers zero when the poller refused, in which
// case the interest is still whatever it was.
//
// This can release the poller's reference and so free `w`. Every caller holds
// a reference of its own: the program holds the receiver, and an event handler
// runs under the one `deliver` took for the batch. Nothing may touch `w` after
// this returns.
static int watch_sync(TsWatch *w) {
  int want = w->fd < 0 ? 0 : watch_want(w);
  int was = w->interest;
  if (want == was) return 1;
  if (!tsi_loop_watch(w->fd, was, want, w)) return 0;
  w->interest = want;
  if (!was) ts_watch_dup(w);
  else if (!want) ts_watch_drop(w);
  return 1;
}

// Gives the descriptor up.
//
// The registration goes first, because closing a descriptor a poller still
// holds leaves epoll counting one it will never hear from again, and leaves
// this file's own `interest` describing a descriptor that no longer exists.
static void watch_shut(TsWatch *w) {
  if (w->fd < 0) return;
  tsi_watch_unpark(w);
  if (w->borrowed) {
    w->fd = -1;
    return;
  }
  // The `close_notify` this side owes goes first, while the descriptor is
  // still open: a peer that never gets one cannot tell an orderly close from a
  // truncation, which is what the alert is for.
  if (w->tls) {
    w->tls_ops->shutdown(w->tls);
    w->tls_ops->release(w->tls);
    w->tls = NULL;
    w->tls_ops = NULL;
  }
  int had = w->interest;
  if (had) {
    tsi_loop_watch(w->fd, had, 0, w);
    w->interest = 0;
  }
  close(w->fd);
  w->fd = -1;
  // Last, because it may be the reference that frees `w`, and because the
  // caller is the one that decided this socket was finished with.
  if (had) ts_watch_drop(w);
}

static void set_nonblock(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

// Every socket this file hands to a program: the peer cannot kill the process
// by going away mid-write, and a small write is not held back waiting for a
// larger one. Nagle's algorithm costs a request-response protocol a round trip
// per exchange, which is the whole of what an HTTP server does.
static void set_stream_opts(int fd) {
  int one = 1;
#ifdef SO_NOSIGPIPE
  setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
#endif
  setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
}

void tsi_socket_prepare(int fd) {
  set_nonblock(fd);
  set_stream_opts(fd);
}


static void fill_local(TsWatch *w) {
  TsSockAddr ss;
  socklen_t len = sizeof ss;
  memset(&ss, 0, sizeof ss);
  if (getsockname(w->fd, &ss.sa, &len) == 0) {
    tsi_addr_text(&ss, w->local, sizeof w->local, &w->local_port);
  }
}

static void fill_peer(TsWatch *w) {
  TsSockAddr ss;
  socklen_t len = sizeof ss;
  memset(&ss, 0, sizeof ss);
  if (getpeername(w->fd, &ss.sa, &len) == 0) {
    tsi_addr_text(&ss, w->peer, sizeof w->peer, &w->peer_port);
  }
}


// ------------------------------------------------------------------ errors
//
// Node's socket errors are not shaped like its file errors, and they are not
// shaped like each other either. `connect` prints the code alone,
// `listen` prints the code and libuv's words, and a failed read prints neither
// an address nor a port. All three were read off node 26 rather than guessed;
// `tests/extensions/echo.ts` prints one of each.

static void reject_system(TsPromise *p, const char *msg, int err, const TsSysCall *call) {
  void *e = tsi_system_error(msg, err, call);
  if (e) {
    tsi_promise_reject_owned(p, e);
  } else {
    tsi_promise_settle_error(p, msg);
  }
}

void tsi_reject_sock(TsPromise *p, const char *call, int err) {
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  char msg[256];
  snprintf(msg, sizeof msg, "%s %s", call, code);
  const TsSysCall sys = {.syscall = call};
  reject_system(p, msg, err, &sys);
}

void tsi_reject_addr(TsPromise *p, const char *call, int err,
                        const char *addr, int32_t port) {
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  char msg[256];
  // `listen` is the one that carries libuv's words as well as its code, which
  // is node's inconsistency rather than this one's.
  if (strcmp(call, "listen") == 0) {
    snprintf(msg, sizeof msg, "%s %s: %s %s:%d", call, code, text, addr, port);
  } else {
    snprintf(msg, sizeof msg, "%s %s %s:%d", call, code, addr, port);
  }
  const TsSysCall sys = {.syscall = call, .address = addr, .port = port, .has_port = 1};
  reject_system(p, msg, err, &sys);
}

// What `getaddrinfo` or `getnameinfo` failed with, under the name node gives
// it. Node reports libuv's `UV_EAI_*` set, of which two reach most programs,
// a name that does not resolve and a resolver that would not answer, and
// `dns.lookup` with a family or hints reaches the rest.
void tsi_reject_lookup(TsPromise *p, const char *call, int gai, const char *host) {
  // libuv's numbers, which are what node's `errno` carries, and its names.
  // A name with no address is node's own `ENOTFOUND` whichever of the two
  // ways the platform said so, and keeps the number it came with. Where a
  // platform gives both one value the first row is the one libuv reads.
  static const struct {
    int gai;
    int uv;
    const char *code;
  } known[] = {
#ifdef EAI_ADDRFAMILY
      {EAI_ADDRFAMILY, 3000, "EAI_ADDRFAMILY"},
#endif
      {EAI_AGAIN, 3001, "EAI_AGAIN"},
      {EAI_BADFLAGS, 3002, "EAI_BADFLAGS"},
#ifdef EAI_CANCELED
      {EAI_CANCELED, 3003, "EAI_CANCELED"},
#endif
      {EAI_FAIL, 3004, "EAI_FAIL"},
      {EAI_FAMILY, 3005, "EAI_FAMILY"},
      {EAI_MEMORY, 3006, "EAI_MEMORY"},
#ifdef EAI_NODATA
      {EAI_NODATA, 3007, "ENOTFOUND"},
#endif
      {EAI_NONAME, 3008, "ENOTFOUND"},
#ifdef EAI_OVERFLOW
      {EAI_OVERFLOW, 3009, "EAI_OVERFLOW"},
#endif
      {EAI_SERVICE, 3010, "EAI_SERVICE"},
      {EAI_SOCKTYPE, 3011, "EAI_SOCKTYPE"},
#ifdef EAI_BADHINTS
      {EAI_BADHINTS, 3013, "EAI_BADHINTS"},
#endif
#ifdef EAI_PROTOCOL
      {EAI_PROTOCOL, 3014, "EAI_PROTOCOL"},
#endif
  };
  const char *code = "EAI_FAIL";
  int uv = 3004;
  for (size_t i = 0; i < sizeof known / sizeof *known; i++) {
    if (known[i].gai != gai) continue;
    code = known[i].code;
    uv = known[i].uv;
    break;
  }
  // `lookupService` under `dns/promises` names no address in its message,
  // which is node's own inconsistency with the callback form and is kept.
  char msg[256];
  snprintf(msg, sizeof msg, "%s %s%s%s", call, code, host[0] ? " " : "", host);
  const TsSysCall sys = {.syscall = call, .hostname = host[0] ? host : NULL, .code = code};
  reject_system(p, msg, uv, &sys);
}

// -------------------------------------------------------------- operations

static const char *op_name(int32_t kind) {
  switch (kind) {
    case OP_CONNECT: return "connect";
    case OP_ACCEPT: return "accept";
    case OP_READ: return "read";
    case OP_HANDSHAKE: return "handshake";
    default: return "write";
  }
}

// Takes an operation down and puts the registration back in step.
//
// Called after the promise has been settled rather than before: settling only
// queues the waiters, while this can release the poller's reference and free
// the socket, so nothing may touch `w` afterwards.
static void op_finish(TsWatch *w, WatchOp *op) {
  if (op->promise) ts_promise_drop(op->promise);
  if (op->buf) ts_array_drop(op->buf);
  op->promise = NULL;
  op->buf = NULL;
  op->kind = OP_IDLE;
  op->off = 0;
  op->want = 0;
  watch_sync(w);
}

static void op_fail(TsWatch *w, WatchOp *op, int err) {
  const char *call = op_name(op->kind);
  if (op->kind == OP_CONNECT) {
    tsi_reject_addr(op->promise, call, err, w->peer, w->peer_port);
  } else {
    tsi_reject_sock(op->promise, call, err);
  }
  op_finish(w, op);
}

// The operation could not finish now, so the poller is asked to say when it
// can. A registration that will not take is the one failure that would
// otherwise be a promise nothing settles, so it fails the operation instead.
static void op_wait(TsWatch *w, WatchOp *op) {
  if (watch_sync(w)) return;
  op_fail(w, op, errno ? errno : EIO);
}

// Claims a direction, or answers zero having rejected `p` because something
// else already has it. Two reads outstanding would each want the bytes the
// other is about to take and there is no order that makes both right, so the
// second is refused by name rather than left to interleave.
static int op_claim(TsWatch *w, WatchOp *op, int32_t kind, TsPromise *p) {
  if (w->fd < 0) {
    // Node answers its own two words for a handle whose close already ran
    // rather than passing EBADF through, and so does this.
    tsi_promise_settle_error(p, "socket closed");
    return 0;
  }
  if (op->kind) {
    char msg[128];
    snprintf(msg, sizeof msg, "a socket may have one %s waiting at a time, and a %s already is",
             op_name(kind), op_name(op->kind));
    tsi_promise_settle_error(p, msg);
    return 0;
  }
  op->kind = kind;
  op->promise = p;
  ts_promise_dup(p);
  return 1;
}

// ------------------------------------------------------------------ accept

static void accept_try(TsWatch *w) {
  WatchOp *op = &w->rd;
  for (;;) {
    TsSockAddr ss;
    socklen_t len = sizeof ss;
    memset(&ss, 0, sizeof ss);
    int fd = accept(w->fd, &ss.sa, &len);
    if (fd >= 0) {
      set_nonblock(fd);
      set_stream_opts(fd);
      TsWatch *c = watch_new(fd);
      tsi_addr_text(&ss, c->peer, sizeof c->peer, &c->peer_port);
      fill_local(c);
      tsi_promise_settle_ptr(op->promise, c);
      op_finish(w, op);
      return;
    }
    if (errno == EINTR) continue;
    // A connection the peer abandoned between the event and the call. There is
    // nothing wrong with the listener, so this waits for the next one rather
    // than retrying here, which would spin if they kept arriving.
    if (errno == EAGAIN || errno == EWOULDBLOCK || errno == ECONNABORTED) {
      op_wait(w, op);
      return;
    }
    op_fail(w, op, errno);
    return;
  }
}

TsPromise *ts_accept_async(TsWatch *w) {
  TsPromise *p = tsi_promise_for(&ts_elem_watch);
  if (op_claim(w, &w->rd, OP_ACCEPT, p)) accept_try(w);
  return p;
}

// -------------------------------------------------------------------- read

// The failure a record layer reported, which is an alert or a verification
// result rather than an errno.
static void op_fail_msg(TsWatch *w, WatchOp *op, const char *msg) {
  char text[256];
  snprintf(text, sizeof text, "%s %s", op_name(op->kind), msg ? msg : "failed");
  tsi_promise_settle_error(op->promise, text);
  op_finish(w, op);
}

// Waits for `dir`, which is `want` where that is not the direction the
// operation already sits in and zero where it is.
//
// Zero rather than the direction itself is what `tsi_watch_event` reads: a
// read waiting on readability is an ordinary read, and only one waiting on
// writability needs the event routed against its own side.
static void tls_wait(TsWatch *w, WatchOp *op, int dir, int natural) {
  op->want = dir == natural ? 0 : dir;
  op_wait(w, op);
}

// One attempt at a record-layer transfer, and what it means for the operation.
// Answers zero where the caller has nothing more to do, which is every outcome
// but "the plaintext is ready".
static int tls_step(TsWatch *w, WatchOp *op, int write, void *buf, int64_t len) {
  int64_t n = 0;
  const char *msg = NULL;
  int natural = write ? TS_POLL_WRITE : TS_POLL_READ;
  int r = write ? w->tls_ops->write(w->tls, buf, len, &n, &msg)
                : w->tls_ops->read(w->tls, buf, len, &n, &msg);
  switch (r) {
    case TS_TLS_DONE:
      op->off = n;
      return 1;
    case TS_TLS_WANT_READ:
      tls_wait(w, op, TS_POLL_READ, natural);
      return 0;
    case TS_TLS_WANT_WRITE:
      tls_wait(w, op, TS_POLL_WRITE, natural);
      return 0;
    default:
      op_fail_msg(w, op, msg);
      return 0;
  }
}

// The negotiation, driven by the poller like any other operation. It claims
// the read direction because it is exclusive either way, and `want` is what
// steers the registration through the flights that have to be written.
static void handshake_try(TsWatch *w) {
  WatchOp *op = &w->rd;
  const char *msg = NULL;
  switch (w->tls_ops->handshake(w->tls, &msg)) {
    case TS_TLS_DONE:
      // The promise settles with this socket and takes over a reference, as a
      // finished `connect` does.
      ts_watch_dup(w);
      tsi_promise_settle_ptr(op->promise, w);
      op_finish(w, op);
      return;
    case TS_TLS_WANT_READ:
      tls_wait(w, op, TS_POLL_READ, TS_POLL_READ);
      return;
    case TS_TLS_WANT_WRITE:
      tls_wait(w, op, TS_POLL_WRITE, TS_POLL_READ);
      return;
    default:
      op_fail_msg(w, op, msg);
      return;
  }
}

TsPromise *tsi_watch_handshake(TsWatch *w) {
  TsPromise *p = tsi_promise_for(&ts_elem_watch);
  if (op_claim(w, &w->rd, OP_HANDSHAKE, p)) handshake_try(w);
  return p;
}

void tsi_watch_set_tls(TsWatch *w, void *tls, const TsTlsOps *ops) {
  w->tls = tls;
  w->tls_ops = ops;
}

void *tsi_watch_tls(const TsWatch *w) { return w->tls; }
int tsi_watch_fd(const TsWatch *w) { return w->fd; }

static void read_try(TsWatch *w) {
  WatchOp *op = &w->rd;
  TsArray *b = op->buf;
  if (w->tls) {
    if (!tls_step(w, op, 0, b->data, b->len)) return;
    tsi_promise_settle_num(op->promise, (double)op->off);
    op_finish(w, op);
    return;
  }
  ssize_t n;
  do {
    n = recv(w->fd, b->data, (size_t)b->len, 0);
  } while (n < 0 && errno == EINTR);
  if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
    op_wait(w, op);
    return;
  }
  if (n < 0) {
    op_fail(w, op, errno);
    return;
  }
  // Zero is the end of the stream, and it is zero because `recv` said so
  // rather than because an event carried an end-of-file flag. That is the
  // whole of the drain rule: kqueue reports EOF alongside a readable event
  // with bytes still unread, so a reader that believed the flag would lose the
  // tail of every response. Here the flag only ever prompts another `recv`.
  tsi_promise_settle_num(op->promise, (double)n);
  op_finish(w, op);
}

TsPromise *ts_socket_read(TsWatch *w, TsArray *into) {
  TsPromise *p = tsi_promise_for_num();
  if (!op_claim(w, &w->rd, OP_READ, p)) return p;
  // An empty buffer would make `recv` answer zero, which is what the end of
  // the stream answers, so it is settled here instead of asking.
  if (into->len <= 0) {
    tsi_promise_settle_num(w->rd.promise, 0);
    op_finish(w, &w->rd);
    return p;
  }
  ts_array_dup(into);
  w->rd.buf = into;
  read_try(w);
  return p;
}

// ------------------------------------------------------------------- write

static void write_try(TsWatch *w) {
  WatchOp *op = &w->wr;
  TsArray *b = op->buf;
  if (w->tls) {
    // `SSL_write` is all-or-nothing on the bytes it was given, so there is no
    // partial write to carry: the record layer buffers what the socket would
    // not take and asks again.
    if (!tls_step(w, op, 1, b->data, b->len)) return;
    tsi_promise_settle_num(op->promise, (double)b->len);
    op_finish(w, op);
    return;
  }
  while (op->off < b->len) {
    ssize_t n = send(w->fd, b->data + op->off, (size_t)(b->len - op->off),
                     TS_SEND_FLAGS);
    if (n > 0) {
      op->off += (int64_t)n;
      continue;
    }
    if (n < 0 && errno == EINTR) continue;
    if (n == 0 || errno == EAGAIN || errno == EWOULDBLOCK) {
      op_wait(w, op);
      return;
    }
    op_fail(w, op, errno);
    return;
  }
  // Every byte, or an error. A stream socket takes what it can and a caller
  // that had to reassemble the remainder is a caller writing the loop above.
  tsi_promise_settle_num(op->promise, (double)op->off);
  op_finish(w, op);
}

TsPromise *ts_socket_write(TsWatch *w, TsArray *from) {
  TsPromise *p = tsi_promise_for_num();
  if (!op_claim(w, &w->wr, OP_WRITE, p)) return p;
  if (from->len <= 0) {
    tsi_promise_settle_num(w->wr.promise, 0);
    op_finish(w, &w->wr);
    return p;
  }
  ts_array_dup(from);
  w->wr.buf = from;
  write_try(w);
  return p;
}

// ----------------------------------------------------------------- closing

TsPromise *ts_socket_close(TsWatch *w) {
  TsPromise *p = tsi_promise_for_void();
  // Whatever was waiting has to settle. A promise nothing can ever settle is a
  // loop with no work and an unfinished await, which exits 13 without a word.
  if (w->rd.kind) op_fail(w, &w->rd, ECANCELED);
  if (w->wr.kind) op_fail(w, &w->wr, ECANCELED);
  watch_shut(w);
  tsi_promise_settle_void(p);
  return p;
}

// Half-close: the peer sees the end of the stream and may still answer. It is
// how a client says its request is finished without giving up the reply, and
// it is what makes a read on the other side return zero.
TsPromise *ts_socket_shutdown(TsWatch *w) {
  TsPromise *p = tsi_promise_for_void();
  if (w->fd < 0) {
    tsi_promise_settle_error(p, "socket closed");
    return p;
  }
  if (shutdown(w->fd, SHUT_WR) != 0 && errno != ENOTCONN) {
    tsi_reject_sock(p, "shutdown", errno);
    return p;
  }
  tsi_promise_settle_void(p);
  return p;
}

// ---------------------------------------------------------------- the read

double ts_watch_fd(TsWatch *w) { return (double)w->fd; }
double ts_watch_port(TsWatch *w) { return (double)w->local_port; }
double ts_watch_peer_port(TsWatch *w) { return (double)w->peer_port; }
TsString *ts_watch_address(TsWatch *w) { return ts_str_new_lit(w->local); }
TsString *ts_watch_peer_address(TsWatch *w) { return ts_str_new_lit(w->peer); }

// ------------------------------------------------------------------ events


// The park's registration holds a reference of its own, as every one does,
// and gives it back last.
void tsi_watch_park(TsWatch *w, void (*gone)(void *ctx, TsWatch *w), void *ctx) {
  if (w->fd < 0 || w->parked || w->interest) return;
  if (!tsi_loop_watch_weak(w->fd, 0, TS_POLL_READ, w)) return;
  w->parked = gone;
  w->parked_ctx = ctx;
  ts_watch_dup(w);
}

void tsi_watch_unpark(TsWatch *w) {
  if (!w->parked) return;
  tsi_loop_watch_weak(w->fd, TS_POLL_READ, 0, w);
  w->parked = NULL;
  w->parked_ctx = NULL;
  ts_watch_drop(w);
}

void tsi_watch_event(void *tag, int32_t what, int32_t err) {
  TsWatch *w = tag;
  if (w && w->parked) {
    void (*gone)(void *, TsWatch *) = w->parked;
    void *ctx = w->parked_ctx;
    // The owner's reference outlives the park's, so `w` is still there to
    // hand over.
    tsi_watch_unpark(w);
    gone(ctx, w);
    return;
  }
  // kqueue puts an errno beside a failed registration and epoll has none, so
  // nothing here reads it: `SO_ERROR` is the one answer both platforms give,
  // and the syscall the operation retries is the other.
  (void)err;
  if (!w || w->fd < 0) return;
  // The writable side first, because it is the one the two backends disagree
  // about. A refused connection is reported by kqueue as writable with EV_EOF
  // set and by epoll as EPOLLERR alone, with no writable event at all, so a
  // connect that waited only for writable would hang on Linux for ever.
  // An operation waiting on the direction it does not belong to, which is the
  // record layer needing to write before it can read or the other way round.
  // Handled first, and by the operation's own retry: the direction a `WatchOp`
  // sits in says which of the two it is, not which event wakes it.
  if (w->rd.kind && w->rd.want == TS_POLL_WRITE
      && (what & (TS_EV_WRITE | TS_EV_ERROR | TS_EV_EOF))) {
    w->rd.want = 0;
    if (w->rd.kind == OP_HANDSHAKE) handshake_try(w);
    else read_try(w);
    if (w->fd < 0) return;
  }
  if (w->wr.kind && w->wr.want == TS_POLL_READ
      && (what & (TS_EV_READ | TS_EV_ERROR | TS_EV_EOF))) {
    w->wr.want = 0;
    write_try(w);
    if (w->fd < 0) return;
  }
  if (w->wr.kind && !w->wr.want && (what & (TS_EV_WRITE | TS_EV_ERROR | TS_EV_EOF))) {
    if (w->wr.kind == OP_CONNECT) {
      int soerr = 0;
      socklen_t len = sizeof soerr;
      if (getsockopt(w->fd, SOL_SOCKET, SO_ERROR, &soerr, &len) != 0) {
        soerr = errno;
      }
      if (soerr && w->retry && connect_next(w, w->retry)) {
        // Another address is being tried under the same operation.
      } else if (soerr) {
        if (w->retry) {
          tsi_promise_reject_owned(w->wr.promise, connect_error(w, w->retry, soerr));
          op_finish(w, &w->wr);
        } else {
          op_fail(w, &w->wr, soerr);
        }
      } else {
        if (w->retry) {
          net_free(w->retry);
          w->retry = NULL;
        }
        fill_local(w);
        // The promise settles with this socket and takes over a reference, so
        // one is taken before it is handed across. The one the poller holds
        // goes back in `op_finish`, which is the same reference by a different
        // name: nothing else changed hands.
        ts_watch_dup(w);
        tsi_promise_settle_ptr(w->wr.promise, w);
        op_finish(w, &w->wr);
      }
    } else {
      write_try(w);
    }
  }
  // `w` is still here whatever the write side did with it: `deliver` holds a
  // reference on every tag in the batch for exactly this. A close on the write
  // side is what `fd < 0` catches.
  if (w->fd < 0 || !w->rd.kind || w->rd.want) return;
  if (!(what & (TS_EV_READ | TS_EV_EOF | TS_EV_ERROR))) return;
  if (w->rd.kind == OP_ACCEPT) accept_try(w);
  else if (w->rd.kind == OP_HANDSHAKE) handshake_try(w);
  else read_try(w);
}

// ------------------------------------------------------ opening a socket
//
// The one part of this that cannot happen on the loop thread. `getaddrinfo`
// blocks, so it goes to the pool the way a file read does: plain memory
// across, the call on a pool thread, and the counted value built in `done`
// where the bump allocator is safe. Everything after it is a non-blocking
// syscall and stays here.

#define NET_MAX_ADDRS 8

struct NetWork {
  TsWork w;
  TsPromise *promise;
  char *host;
  int32_t port;
  int32_t passive;
  // What the lookup answered: the address being tried, and every one it
  // gave, because a name that resolves to more than one is tried at each
  // until one takes. `localhost` is `::1` and then `127.0.0.1` on most
  // machines, and a server listening on the second is what a program that
  // wrote `localhost` meant; node's own client tries both.
  TsSockAddr addr;
  socklen_t addrlen;
  TsSockAddr addrs[NET_MAX_ADDRS];
  socklen_t addrlens[NET_MAX_ADDRS];
  int naddrs;
  int at;
  int gai;
  // Whose bind this is, for the HTTP server, which registers the descriptor
  // itself rather than taking a `Listener` around it.
  void *ctx;
  // The queue of connections the kernel holds before this process accepts
  // them, which is `ws`'s `backlog` and node's `listen` third argument. Zero
  // is node's own 511.
  int32_t backlog;
};

static void net_free(NetWork *n) {
  free(n->host);
  free(n);
}

static void lookup_run(TsWork *ww) {
  NetWork *n = tsi_work_record(NetWork, ww);
  struct addrinfo hints;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = AF_UNSPEC;
  hints.ai_socktype = SOCK_STREAM;
  hints.ai_protocol = IPPROTO_TCP;
  if (n->passive) hints.ai_flags = AI_PASSIVE;
  char port[16];
  snprintf(port, sizeof port, "%d", n->port);
  struct addrinfo *res = NULL;
  // An empty host binds every interface, which is what a program has to write
  // out rather than get by leaving the argument off: the default is loopback,
  // because a server that answers the network by accident is a worse mistake
  // than one that has to be told to.
  const char *host = n->host[0] ? n->host : NULL;
  n->gai = getaddrinfo(host, port, &hints, &res);
  if (n->gai == 0) {
    n->naddrs = 0;
    for (struct addrinfo *a = res; a && n->naddrs < NET_MAX_ADDRS; a = a->ai_next) {
      if (a->ai_addrlen > sizeof n->addrs[0]) continue;
      memcpy(&n->addrs[n->naddrs], a->ai_addr, a->ai_addrlen);
      n->addrlens[n->naddrs] = a->ai_addrlen;
      n->naddrs++;
    }
    if (n->naddrs) {
      n->addr = n->addrs[0];
      n->addrlen = n->addrlens[0];
      n->at = 0;
    } else {
      n->gai = EAI_NONAME;
    }
  }
  if (res) freeaddrinfo(res);
}

// The connect to `n->addr` failed and the lookup answered more: the next one
// is tried on a fresh descriptor under the same watcher, whose poller
// registration moves across with it. Answers whether one was started. The
// watcher's count is untouched either way: the registration the poller held
// on the old descriptor is the one it holds on the new, and where the last
// address fails the caller is what reports it and what still holds `w`.
static int connect_next(TsWatch *w, NetWork *n) {
  while (n->at + 1 < n->naddrs) {
    n->at++;
    n->addr = n->addrs[n->at];
    n->addrlen = n->addrlens[n->at];
    int fd = socket(n->addr.sa.sa_family, SOCK_STREAM, 0);
    if (fd < 0) continue;
    tsi_socket_prepare(fd);
    int was = w->interest;
    if (was && w->fd >= 0) tsi_loop_watch(w->fd, was, 0, w);
    if (w->fd >= 0) close(w->fd);
    w->fd = fd;
    w->interest = 0;
    tsi_addr_text(&n->addr, w->peer, sizeof w->peer, &w->peer_port);
    int rc = connect(fd, &n->addr.sa, n->addrlen);
    if (rc == 0 || errno == EINPROGRESS || errno == EINTR) {
      if (!tsi_loop_watch(fd, 0, TS_POLL_WRITE, w)) return 0;
      w->interest = TS_POLL_WRITE;
      if (!was) ts_watch_dup(w);
      return 1;
    }
    // Refused outright. The registration is gone and the count still holds
    // the reference it stood for, which the next successful attempt reuses
    // and the caller's failure report is left to give back.
    if (was) ts_watch_drop(w);
  }
  return 0;
}

// What a connection that failed at every address is reported as: node's
// `AggregateError` with an empty message where a name gave several, and the
// one address's own error where it gave one.
static void *connect_error(const TsWatch *w, const NetWork *n, int err) {
  if (n && n->naddrs > 1) return tsi_error_named("AggregateError", "");
  char msg[160];
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  snprintf(msg, sizeof msg, "connect %s %s:%d", code, w->peer, w->peer_port);
  const TsSysCall call = {.syscall = "connect", .address = w->peer, .port = w->peer_port, .has_port = 1};
  return tsi_system_error(msg, err, &call);
}

// The bind, shared by `listen` and by the HTTP server, which wants the
// descriptor rather than a `Listener` around it. Answers -1 having rejected
// the promise, so a caller has only the success case left to write.
static int bind_and_listen(NetWork *n, TsPromise *p) {
  if (n->gai) {
    tsi_reject_lookup(p, "getaddrinfo", n->gai, n->host);
    return -1;
  }
  int fd = socket(n->addr.sa.sa_family, SOCK_STREAM, 0);
  if (fd < 0) {
    tsi_reject_addr(p, "socket", errno, n->host, n->port);
    return -1;
  }
  set_nonblock(fd);
  int one = 1;
  // Without this a server restarted inside the two minutes a closed connection
  // spends in TIME_WAIT cannot take its own port back.
  setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
  // Node's backlog where nothing chose one, which is 511 and is the number
  // node itself writes; `ws`'s `backlog` option and node's `listen` third
  // argument are what set it otherwise.
  int backlog = n->backlog > 0 ? n->backlog : 511;
  if (bind(fd, &n->addr.sa, n->addrlen) != 0
      || listen(fd, backlog) != 0) {
    int e = errno;
    close(fd);
    tsi_reject_addr(p, "listen", e, n->host, n->port);
    return -1;
  }
  return fd;
}

static void listen_done(TsWork *ww) {
  NetWork *n = tsi_work_record(NetWork, ww);
  TsPromise *p = n->promise;
  int fd = bind_and_listen(n, p);
  if (fd >= 0) {
    TsWatch *w = watch_new(fd);
    // Port zero asks the kernel for one, so what a program prints has to be
    // what it was given rather than what it wrote.
    fill_local(w);
    tsi_promise_settle_ptr(p, w);
  }
  ts_promise_drop(p);
  net_free(n);
}

// The same bind, for a caller that wants the descriptor and will register it
// itself. `tsi_http_listening` is the only one; it is declared in `net.h`
// rather than reached through a callback because there is exactly one of them
// and a function pointer would hide who it is.
static void serve_done(TsWork *ww) {
  NetWork *n = tsi_work_record(NetWork, ww);
  TsPromise *p = n->promise;
  int fd = bind_and_listen(n, p);
  if (fd >= 0) {
    char text[INET6_ADDRSTRLEN];
    int32_t port = 0;
    TsSockAddr ss;
    socklen_t len = sizeof ss;
    memset(&ss, 0, sizeof ss);
    if (getsockname(fd, &ss.sa, &len) == 0) {
      tsi_addr_text(&ss, text, sizeof text, &port);
    } else {
      text[0] = '\0';
    }
    tsi_http_listening(n->ctx, fd, text, port, p);
  }
  ts_promise_drop(p);
  net_free(n);
}

static void connect_done(TsWork *ww) {
  NetWork *n = tsi_work_record(NetWork, ww);
  TsPromise *p = n->promise;
  if (n->gai) {
    tsi_reject_lookup(p, "getaddrinfo", n->gai, n->host);
    ts_promise_drop(p);
    net_free(n);
    return;
  }
  int fd = socket(n->addr.sa.sa_family, SOCK_STREAM, 0);
  if (fd < 0) {
    tsi_reject_addr(p, "socket", errno, n->host, n->port);
    ts_promise_drop(p);
    net_free(n);
    return;
  }
  set_nonblock(fd);
  set_stream_opts(fd);
  TsWatch *w = watch_new(fd);
  tsi_addr_text(&n->addr, w->peer, sizeof w->peer, &w->peer_port);
  int rc = connect(fd, &n->addr.sa, n->addrlen);
  if (rc == 0) {
    // Loopback answers inside the call often enough that this is the ordinary
    // path rather than the lucky one.
    fill_local(w);
    tsi_promise_settle_ptr(p, w);
    ts_promise_drop(p);
    net_free(n);
    return;
  }
  if (errno != EINPROGRESS && errno != EINTR) {
    // Refused outright: the next address, where the lookup gave one.
    int e = errno;
    if (n->naddrs > 1 && connect_next(w, n)) {
      // Started on another descriptor; the operation below waits on it.
    } else {
      void *err = connect_error(w, n, e);
      tsi_promise_reject_owned(p, err);
      ts_watch_drop(w);
      ts_promise_drop(p);
      net_free(n);
      return;
    }
  }
  // The promise settles with this socket, so the operation holds it: the
  // reference `settle` hands over is taken when the connect finishes. The
  // lookup stays with the socket while there are addresses left to try.
  if (n->naddrs > 1) w->retry = n;
  else net_free(n);
  if (op_claim(w, &w->wr, OP_CONNECT, p)) op_wait(w, &w->wr);
  ts_watch_drop(w);
  ts_promise_drop(p);
}

// `ops` is how the promise counts what it settles with, and it is a parameter
// because the two callers settle with different things: `listen` and `connect`
// hand over a socket and `serve` hands over an HTTP server. A promise given the
// wrong pair releases the value through the wrong destructor, which
// `--rc-check` catches as a dup of something whose kind is not what it claims.
static TsPromise *net_start_at(TsString *host, double port, int passive,
                               void (*done)(TsWork *), void *ctx,
                               const TsElemOps *ops, int32_t backlog) {
  TsPromise *p = tsi_promise_for(ops);
  NetWork *n = calloc(1, sizeof *n);
  if (!n) trap("out of memory opening a socket");
  n->promise = p;
  n->ctx = ctx;
  ts_promise_dup(p);
  const char *h = host ? tsi_cstr(host) : "";
  n->host = strdup(h ? h : "");
  if (!n->host) trap("out of memory opening a socket");
  // A port outside the range is the one argument error worth naming here: it
  // would otherwise reach `getaddrinfo` as text and come back as a name that
  // does not resolve, which says nothing about what was wrong.
  if (!(port >= 0 && port <= 65535)) {
    tsi_promise_settle_error(p, "a port must be between 0 and 65535");
    ts_promise_drop(p);
    net_free(n);
    return p;
  }
  n->port = (int32_t)port;
  n->passive = passive;
  n->backlog = backlog;
  n->w.run = lookup_run;
  n->w.done = done;

  // A host that is already an address needs no resolver, and that is most of
  // them: `listen(0, "127.0.0.1")` and `connect(port, "10.0.0.4")` are what a
  // program writes. `dgram` already skipped the pool for this and `net` did
  // not, which cost a thread hand-off each way on every bind and every
  // connect, and made the order two of them finish in a race.
  //
  // Node resolves nothing for a numeric address either, so this is what makes
  // two servers bound in a row report in the order they were started.
  if (host && tsi_addr_parse(host, (int32_t)port, &n->addr, &n->addrlen)) {
    n->gai = 0;
    done(&n->w);
    return p;
  }

  if (!tsi_loop_submit(&n->w)) {
    tsi_promise_settle_error(p, "could not start a name lookup");
    ts_promise_drop(p);
    net_free(n);
  }
  return p;
}

static TsPromise *net_start(TsString *host, double port, int passive,
                            void (*done)(TsWork *), void *ctx,
                            const TsElemOps *ops) {
  return net_start_at(host, port, passive, done, ctx, ops, 0);
}

TsPromise *ts_listen_async(TsString *host, double port) {
  return net_start(host, port, 1, listen_done, NULL, &ts_elem_watch);
}

TsPromise *ts_connect_async(TsString *host, double port) {
  return net_start(host, port, 0, connect_done, NULL, &ts_elem_watch);
}

// The HTTP server's bind. Everything up to the descriptor is the same work
// `listen` does, so it is the same code; what differs is who owns the socket
// afterwards, and that is `http.c`.
TsPromise *tsi_http_bind(TsString *host, double port, void *server) {
  return net_start_at(host, port, 1, serve_done, server, &ts_elem_http, 0);
}

// The same with a backlog the program chose, which is `ws`'s `backlog` option.
TsPromise *tsi_http_bind_at(TsString *host, double port, void *server,
                            double backlog) {
  return net_start_at(host, port, 1, serve_done, server, &ts_elem_http,
                      backlog > 0 ? (int32_t)backlog : 0);
}

typedef struct NetWork NetWork;

static int bind_and_listen(NetWork *n, TsPromise *p);
static void net_free(NetWork *n);
static TsPromise *net_start(TsString *host, double port, int passive,
                            void (*done)(TsWork *), void *ctx,
                            const TsElemOps *ops);

// ------------------------------------------------------------ the view
//
// `req.socket` on `node:http`'s server: a view over a connection
// `runtime/http.c` accepted and still owns. `node:net`'s own socket is the
// class in `lib/node/net.ts`; this is what the server hands out until it is
// built on that one. The addresses are the connection's and the socket
// options reach it; reading, writing and closing the descriptor are the
// owner's, so the table refuses those by name and `destroy` shuts the
// connection down for the owner to notice.

static void watch_events_free(TsWatch *w) {
  if (!w->ev) return;
  WatchEvents *e = w->ev;
  w->ev = NULL;
  tsi_listeners_free(&e->on_close);
  tsi_listeners_free(&e->on_error);
  tsi_listeners_free(&e->on_timeout);
  if (e->timer) {
    tsi_timer_cancel(e->timer);
    ts_promise_drop(e->timer);
  }
  free(e);
}

static WatchEvents *events_of(TsWatch *w) {
  if (!w->ev) {
    w->ev = calloc(1, sizeof(WatchEvents));
    if (!w->ev) trap("out of memory registering a listener");
  }
  return w->ev;
}


// `timeout`: nothing has moved on the socket for the time `setTimeout` gave.
// Node fires it and does nothing else; a program that wants the socket gone
// destroys it from the listener.
typedef struct WatchTimer {
  TsWatch *w;
  TsPromise *p;
} WatchTimer;

static void watch_timer_drop(void *p) {
  WatchTimer *t = p;
  ts_promise_drop(t->p);
  ts_watch_drop(t->w);
  free(t);
}

static void events_timed_out(void *p) {
  WatchTimer *t = p;
  TsWatch *w = t->w;
  if (!w->ev || w->ev->timer != t->p) return;
  ts_promise_drop(w->ev->timer);
  w->ev->timer = NULL;
  if (w->fd < 0) return;
  tsi_emit0(&w->ev->on_timeout);
}

static void events_arm(TsWatch *w) {
  WatchEvents *e = w->ev;
  if (!e || !(e->timeout > 0) || w->fd < 0) return;
  if (e->timer) {
    tsi_timer_cancel(e->timer);
    ts_promise_drop(e->timer);
    e->timer = NULL;
  }
  TsPromise *t = ts_timer(e->timeout);
  e->timer = t;
  WatchTimer *wt = malloc(sizeof *wt);
  if (!wt) trap("out of memory arming a socket timeout");
  wt->w = w;
  ts_watch_dup(w);
  wt->p = t;
  ts_promise_dup(t);
  tsi_promise_continue(t, events_timed_out, wt, watch_timer_drop);
}

TsWatch *tsi_watch_view(int fd) {
  TsWatch *w = watch_new(fd);
  w->borrowed = 1;
  if (fd >= 0) {
    fill_local(w);
    fill_peer(w);
  }
  return w;
}

void tsi_watch_view_owner(TsWatch *w, void *owner, void (*destroy)(void *owner)) {
  w->owner = owner;
  w->owner_destroy = destroy;
}

// The owner closed the connection: the view's `close` listeners hear it, and
// the descriptor, which was never the view's, is forgotten.
void tsi_watch_view_closed(TsWatch *w) {
  w->fd = -1;
  w->owner = NULL;
  w->owner_destroy = NULL;
  if (!w->ev || w->ev->closed) return;
  w->ev->closed = 1;
  TsListener *cb = w->ev->on_close;
  w->ev->on_close = NULL;
  tsi_emit_bool(&cb, 0);
  tsi_listeners_free(&cb);
  watch_events_free(w);
}

// One helper per event rather than a name looked up at run time. The event is
// a string literal at the call, so the compiler already knows which one this
// is, and naming each helper means `abi-check` holds the arity of every
// listener the way it holds every other member's.
#define TS_ON(fn, slot)                                                      \
  void fn(TsWatch *w, void *cb, double mode, const TsElemOps *ops) {         \
    tsi_listen(&events_of(w)->slot, cb, (int32_t)mode);                      \
    (void)ops;                                                               \
  }

TS_ON(ts_socket_on_close, on_close)
TS_ON(ts_socket_on_error, on_error)
TS_ON(ts_socket_on_timeout, on_timeout)

// Node's socket options and readings. The two `setsockopt`s reach the
// descriptor the owner polls, which is what makes them work on `req.socket`.

void ts_socket_set_no_delay(TsWatch *w, int32_t on) {
  if (w->fd < 0) return;
  int v = on ? 1 : 0;
  setsockopt(w->fd, IPPROTO_TCP, TCP_NODELAY, &v, sizeof v);
}

// `initialDelay` is how long the connection sits idle before the first probe,
// which Linux and the BSDs both spell `TCP_KEEPIDLE` in seconds; node rounds
// the milliseconds the same way.
void ts_socket_set_keep_alive(TsWatch *w, int32_t on, double initial_delay) {
  if (w->fd < 0) return;
  int v = on ? 1 : 0;
  setsockopt(w->fd, SOL_SOCKET, SO_KEEPALIVE, &v, sizeof v);
#ifdef TCP_KEEPIDLE
  if (on && initial_delay > 0) {
    int secs = (int)(initial_delay / 1000);
    if (secs < 1) secs = 1;
    setsockopt(w->fd, IPPROTO_TCP, TCP_KEEPIDLE, &secs, sizeof secs);
  }
#else
  (void)initial_delay;
#endif
}

// `setTimeout(ms)`: zero turns it off, and the clock starts now.
void ts_socket_set_timeout(TsWatch *w, double ms) {
  WatchEvents *e = events_of(w);
  e->timeout = ms > 0 ? ms : 0;
  if (e->timer) {
    tsi_timer_cancel(e->timer);
    ts_promise_drop(e->timer);
    e->timer = NULL;
  }
  events_arm(w);
}

int32_t ts_socket_destroyed(TsWatch *w) { return w->fd < 0; }
int32_t ts_socket_pending(TsWatch *w) { return w->fd < 0; }
TsString *ts_socket_ready_state(TsWatch *w) {
  return ts_str_new_lit(w->fd < 0 ? "closed" : "open");
}

// `destroy`, which asks the owner to shut the connection down and lets it
// report, through `tsi_watch_view_closed`.
void ts_socket_destroy(TsWatch *w) {
  if (w->owner_destroy) w->owner_destroy(w->owner);
  else if (w->fd >= 0) shutdown(w->fd, SHUT_RDWR);
}

// ------------------------------------------------------------ address info
//
// What `server.address()` and `socket.address()` answer, which is a record
// rather than the two readings the promise-shaped half offers. The fields are
// in **alphabetical order**, which is the layout the compiler gives the shape
// and is not the order node prints them in; `abi-check` compares the two.

typedef struct {
  TsString *address;
  TsString *family;
  double port;
} TsRecAddressInfo;

// `IPv4` or `IPv6`, which node answers as text where `dns.lookup` answers 4 or
// 6. A numeric address holds a colon only in the second form, so the text is
// what says which and there is nothing to store.
static TsString *family_of(const char *text) {
  return ts_str_new_lit(strchr(text, ':') ? "IPv6" : "IPv4");
}

TsString *ts_watch_peer_family(TsWatch *w) { return family_of(w->peer); }

void *ts_watch_address_info(TsWatch *w, const TsElemOps *ops) {
  (void)ops;
  TsRecAddressInfo *r = ts_alloc((int64_t)sizeof(TsRecAddressInfo));
  r->address = ts_str_new_lit(w->local);
  r->family = family_of(w->local);
  r->port = (double)w->local_port;
  return r;
}
