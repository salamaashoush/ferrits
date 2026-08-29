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

#include "async.h"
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

// A write to a peer that has gone raises SIGPIPE, and the default disposition
// kills the process. Suppressing it per socket rather than by ignoring the
// signal keeps the change to the sockets this file opens: a program that also
// writes to a closed pipe behaves exactly as it did. Linux spells it on the
// send and the BSDs on the socket, so both are here and each is a no-op where
// the other one is the answer.
#ifdef MSG_NOSIGNAL
#define TS_SEND_FLAGS MSG_NOSIGNAL
#else
#define TS_SEND_FLAGS 0
#endif

// ---------------------------------------------------------------- watcher

// What a socket is waiting for in one direction. `accept` and `read` are the
// readable ones and `connect` and `write` the writable ones, which is why
// there are two slots rather than a queue: the two directions are independent
// and neither has more than one answer outstanding.
enum { OP_IDLE = 0, OP_CONNECT, OP_ACCEPT, OP_READ, OP_WRITE };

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
} WatchOp;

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
  if (w->rd.kind) mask |= TS_POLL_READ;
  if (w->wr.kind) mask |= TS_POLL_WRITE;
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

// The text and the port of an address, as node reports them.
static void addr_text(const struct sockaddr_storage *ss, char *out, size_t n,
                      int32_t *port) {
  out[0] = '\0';
  *port = 0;
  if (ss->ss_family == AF_INET) {
    const struct sockaddr_in *a = (const struct sockaddr_in *)(const void *)ss;
    inet_ntop(AF_INET, &a->sin_addr, out, (socklen_t)n);
    *port = (int32_t)ntohs(a->sin_port);
  } else if (ss->ss_family == AF_INET6) {
    const struct sockaddr_in6 *a = (const struct sockaddr_in6 *)(const void *)ss;
    inet_ntop(AF_INET6, &a->sin6_addr, out, (socklen_t)n);
    *port = (int32_t)ntohs(a->sin6_port);
  }
}

static void fill_local(TsWatch *w) {
  struct sockaddr_storage ss;
  socklen_t len = sizeof ss;
  memset(&ss, 0, sizeof ss);
  if (getsockname(w->fd, (struct sockaddr *)&ss, &len) == 0) {
    addr_text(&ss, w->local, sizeof w->local, &w->local_port);
  }
}

// ------------------------------------------------------------------ errors
//
// Node's socket errors are not shaped like its file errors, and they are not
// shaped like each other either. `connect` prints the code alone,
// `listen` prints the code and libuv's words, and a failed read prints neither
// an address nor a port. All three were read off node 26 rather than guessed;
// `examples/extensions/echo.ts` prints one of each.

static void reject_sock(TsPromise *p, const char *call, int err) {
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  char msg[256];
  snprintf(msg, sizeof msg, "%s %s", call, code);
  tsi_promise_settle_error(p, msg);
}

static void reject_addr(TsPromise *p, const char *call, int err,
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
  tsi_promise_settle_error(p, msg);
}

// What `getaddrinfo` failed with, under the name node gives it. Node reports
// libuv's `UV_EAI_*` set, of which two ever reach a program: a name that does
// not resolve and a resolver that would not answer.
static void reject_lookup(TsPromise *p, int gai, const char *host) {
  const char *code = "EAI_FAIL";
  if (gai == EAI_NONAME
#ifdef EAI_NODATA
      || gai == EAI_NODATA
#endif
  ) {
    code = "ENOTFOUND";
  } else if (gai == EAI_AGAIN) {
    code = "EAI_AGAIN";
  }
  char msg[256];
  snprintf(msg, sizeof msg, "getaddrinfo %s %s", code, host);
  tsi_promise_settle_error(p, msg);
}

// -------------------------------------------------------------- operations

static const char *op_name(int32_t kind) {
  switch (kind) {
    case OP_CONNECT: return "connect";
    case OP_ACCEPT: return "accept";
    case OP_READ: return "read";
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
  watch_sync(w);
}

static void op_fail(TsWatch *w, WatchOp *op, int err) {
  const char *call = op_name(op->kind);
  if (op->kind == OP_CONNECT) {
    reject_addr(op->promise, call, err, w->peer, w->peer_port);
  } else {
    reject_sock(op->promise, call, err);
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
    struct sockaddr_storage ss;
    socklen_t len = sizeof ss;
    memset(&ss, 0, sizeof ss);
    int fd = accept(w->fd, (struct sockaddr *)&ss, &len);
    if (fd >= 0) {
      set_nonblock(fd);
      set_stream_opts(fd);
      TsWatch *c = watch_new(fd);
      addr_text(&ss, c->peer, sizeof c->peer, &c->peer_port);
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

static void read_try(TsWatch *w) {
  WatchOp *op = &w->rd;
  TsArray *b = op->buf;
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
    reject_sock(p, "shutdown", errno);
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

void tsi_watch_event(void *tag, int32_t what, int32_t err) {
  TsWatch *w = tag;
  // kqueue puts an errno beside a failed registration and epoll has none, so
  // nothing here reads it: `SO_ERROR` is the one answer both platforms give,
  // and the syscall the operation retries is the other.
  (void)err;
  if (!w || w->fd < 0) return;
  // The writable side first, because it is the one the two backends disagree
  // about. A refused connection is reported by kqueue as writable with EV_EOF
  // set and by epoll as EPOLLERR alone, with no writable event at all, so a
  // connect that waited only for writable would hang on Linux for ever.
  if (w->wr.kind && (what & (TS_EV_WRITE | TS_EV_ERROR | TS_EV_EOF))) {
    if (w->wr.kind == OP_CONNECT) {
      int soerr = 0;
      socklen_t len = sizeof soerr;
      if (getsockopt(w->fd, SOL_SOCKET, SO_ERROR, &soerr, &len) != 0) {
        soerr = errno;
      }
      if (soerr) {
        op_fail(w, &w->wr, soerr);
      } else {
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
  if (w->fd < 0 || !w->rd.kind) return;
  if (!(what & (TS_EV_READ | TS_EV_EOF | TS_EV_ERROR))) return;
  if (w->rd.kind == OP_ACCEPT) accept_try(w);
  else read_try(w);
}

// ------------------------------------------------------ opening a socket
//
// The one part of this that cannot happen on the loop thread. `getaddrinfo`
// blocks, so it goes to the pool the way a file read does: plain memory
// across, the call on a pool thread, and the counted value built in `done`
// where the bump allocator is safe. Everything after it is a non-blocking
// syscall and stays here.

typedef struct {
  TsWork w;
  TsPromise *promise;
  char *host;
  int32_t port;
  int32_t passive;
  // What the lookup answered.
  struct sockaddr_storage addr;
  socklen_t addrlen;
  int gai;
  // Whose bind this is, for the HTTP server, which registers the descriptor
  // itself rather than taking a `Listener` around it.
  void *ctx;
} NetWork;

static void net_free(NetWork *n) {
  free(n->host);
  free(n);
}

static void lookup_run(TsWork *ww) {
  NetWork *n = (NetWork *)ww;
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
    if (res) {
      memcpy(&n->addr, res->ai_addr, res->ai_addrlen);
      n->addrlen = res->ai_addrlen;
    } else {
      n->gai = EAI_NONAME;
    }
  }
  if (res) freeaddrinfo(res);
}

// The bind, shared by `listen` and by the HTTP server, which wants the
// descriptor rather than a `Listener` around it. Answers -1 having rejected
// the promise, so a caller has only the success case left to write.
static int bind_and_listen(NetWork *n, TsPromise *p) {
  if (n->gai) {
    reject_lookup(p, n->gai, n->host);
    return -1;
  }
  int fd = socket(n->addr.ss_family, SOCK_STREAM, 0);
  if (fd < 0) {
    reject_addr(p, "socket", errno, n->host, n->port);
    return -1;
  }
  set_nonblock(fd);
  int one = 1;
  // Without this a server restarted inside the two minutes a closed connection
  // spends in TIME_WAIT cannot take its own port back.
  setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
  // Node's backlog, which is the one a program does not choose.
  if (bind(fd, (struct sockaddr *)&n->addr, n->addrlen) != 0
      || listen(fd, 511) != 0) {
    int e = errno;
    close(fd);
    reject_addr(p, "listen", e, n->host, n->port);
    return -1;
  }
  return fd;
}

static void listen_done(TsWork *ww) {
  NetWork *n = (NetWork *)ww;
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
  NetWork *n = (NetWork *)ww;
  TsPromise *p = n->promise;
  int fd = bind_and_listen(n, p);
  if (fd >= 0) {
    char text[INET6_ADDRSTRLEN];
    int32_t port = 0;
    struct sockaddr_storage ss;
    socklen_t len = sizeof ss;
    memset(&ss, 0, sizeof ss);
    if (getsockname(fd, (struct sockaddr *)&ss, &len) == 0) {
      addr_text(&ss, text, sizeof text, &port);
    } else {
      text[0] = '\0';
    }
    tsi_http_listening(n->ctx, fd, text, port, p);
  }
  ts_promise_drop(p);
  net_free(n);
}

static void connect_done(TsWork *ww) {
  NetWork *n = (NetWork *)ww;
  TsPromise *p = n->promise;
  if (n->gai) {
    reject_lookup(p, n->gai, n->host);
    ts_promise_drop(p);
    net_free(n);
    return;
  }
  int fd = socket(n->addr.ss_family, SOCK_STREAM, 0);
  if (fd < 0) {
    reject_addr(p, "socket", errno, n->host, n->port);
    ts_promise_drop(p);
    net_free(n);
    return;
  }
  set_nonblock(fd);
  set_stream_opts(fd);
  TsWatch *w = watch_new(fd);
  addr_text(&n->addr, w->peer, sizeof w->peer, &w->peer_port);
  int rc = connect(fd, (struct sockaddr *)&n->addr, n->addrlen);
  if (rc == 0) {
    // Loopback answers inside the call often enough that this is the ordinary
    // path rather than the lucky one.
    fill_local(w);
    tsi_promise_settle_ptr(p, w);
  } else if (errno == EINPROGRESS || errno == EINTR) {
    // The promise settles with this socket, so the operation holds it: the
    // reference `settle` hands over is taken when the connect finishes.
    if (op_claim(w, &w->wr, OP_CONNECT, p)) op_wait(w, &w->wr);
    ts_watch_drop(w);
  } else {
    int e = errno;
    reject_addr(p, "connect", e, w->peer, w->peer_port);
    ts_watch_drop(w);
  }
  ts_promise_drop(p);
  net_free(n);
}

// `ops` is how the promise counts what it settles with, and it is a parameter
// because the two callers settle with different things: `listen` and `connect`
// hand over a socket and `serve` hands over an HTTP server. A promise given the
// wrong pair releases the value through the wrong destructor, which
// `--rc-check` catches as a dup of something whose kind is not what it claims.
static TsPromise *net_start(TsString *host, double port, int passive,
                            void (*done)(TsWork *), void *ctx,
                            const TsElemOps *ops) {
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
  n->w.run = lookup_run;
  n->w.done = done;
  if (!tsi_loop_submit(&n->w)) {
    tsi_promise_settle_error(p, "could not start a name lookup");
    ts_promise_drop(p);
    net_free(n);
  }
  return p;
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
  return net_start(host, port, 1, serve_done, server, &ts_elem_http);
}
