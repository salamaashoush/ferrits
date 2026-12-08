// node's `stream_wrap`: a descriptor read and written by callbacks, which is
// what `lib/node/internal/stream_wrap.ts` builds a `Duplex` over the way node's
// `net.Socket` is built over a `Pipe`.
//
// The handle holds two functions the program registers once, `onread` and
// `onwrite`, and calls them as the descriptor allows. Nothing is a promise: a
// read is the bytes handed to `onread` the moment the poller says there are
// some, and a write is tried on the spot and finishes there where the kernel
// takes all of it, which is what a pipe to a child almost always does. Only a
// write the kernel did not take whole is queued, and `onwrite` hears when it
// has gone.
//
// Counted, and traced by the cycle collector: a socket holds its handle and
// the handle holds the socket's functions, which capture the socket. The
// poller takes a reference while the descriptor is registered, so a handle
// with a read outstanding stays alive with nobody else holding it, as node's
// does.
//
// The same handle is node's `tcp_wrap` and the socket half of `pipe_wrap`:
// one made without a descriptor gets one at `bind` or `connect`, of the
// family the address names, and one that `listen`s hands each connection it
// accepts to `onconnection` as a handle of its own. A handle keeps the
// process up while it reads, listens, connects or has a write to finish,
// which is libuv's active handle, until it is `unref`'d; an open socket doing
// none of those holds nothing, as node's does not.
#include "stream_wrap.h"

#include "addr.h"
#include "async.h"
#include "collections.h"
#include "net.h"
#include "poll.h"
#include "buffer.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <unistd.h>

// libuv's end of file, which `onread` is handed where node's is.
#define SW_EOF (-4095)

// The most one read takes, node's `kMaxLength` for a stream read being 64 KB.
#define SW_READ (64 * 1024)

typedef struct SwWrite {
  struct SwWrite *next;
  TsArray *bytes;
  int64_t off;
  // Whether `onwrite` hears when this one has gone: a `writev` is one
  // completion however many of its buffers had to wait.
  int32_t report;
} SwWrite;

struct TsStreamWrap {
  int32_t rc;
  int32_t kind;
  int fd;
  // What the poller holds for this descriptor, as `TS_POLL_*` bits.
  int32_t mask;
  int32_t reading;
  int32_t closed;
  // Whether `shutdown` asked for the write side to end once the queue has.
  int32_t shutting;
  // A socket is written with `send` and `MSG_NOSIGNAL`, so a reader that has
  // gone is `EPIPE` rather than a `SIGPIPE` that kills this process.
  int32_t socket;
  // The descriptor is a listening socket: readiness is a connection to
  // accept, handed to `onconnection`.
  int32_t listening;
  // A `connect` the kernel has not finished, which writability reports.
  int32_t connecting;
  // What a `connect` finished with, held for the turn it is reported on.
  int32_t connect_status;
  // Whether this handle holds the loop up, which is libuv's active handle:
  // one reading, listening, connecting or with a write or a shutdown still
  // to go, unless it is `unref`'d. An open socket doing none of those holds
  // nothing, which is why node exits beside one.
  int32_t held;
  int32_t unrefed;
  // `AF_UNIX` for a pipe, which is made at `bind` or `connect` like a TCP
  // socket is, and the family the descriptor was made for otherwise.
  int32_t family;
  double bytes_read;
  double bytes_written;
  void *onread;
  void *onwrite;
  void *onshutdown;
  void *onconnection;
  void *onconnect;
  // What `close` was handed, run in the close phase of the turn it closed in.
  void *onclose;
  // The write the kernel did not take whole, the one `onwrite` is owed.
  SwWrite *head;
  SwWrite *tail;
  // What the last `getsockname` and `getpeername` answered, read back by
  // the accessors below so one call answers address, port and family.
  char local[INET6_ADDRSTRLEN];
  char peer[INET6_ADDRSTRLEN];
  int32_t local_port;
  int32_t peer_port;
  int32_t local_family;
  int32_t peer_family;
  // The record layer `tls.c` put this descriptor under, which every read and
  // write goes through from then on: node's `TLSWrap` under a `TLSSocket`,
  // as the same handle rather than a second one stacked on it.
  void *tls;
  const TsTlsOps *tls_ops;
  int32_t tls_handshaking;
  // What the record layer waits for to get on by itself, as `TS_POLL_*`
  // bits: the handshake's next flight, or a read that has to write first.
  int32_t tls_want;
  void *onhandshake;
  void *oncert;
  void *onsession;
  char tls_error[256];
};

// Each held across its call, which may register another in its place and let
// go of the one that is running.
static void sw_call_read(void *closure, double n, void *buf) {
  ts_obj_dup(closure);
  const TsClosureRef *f = closure;
  ((void (*)(void *, double, void *, int64_t))f->code)(f->env, n, buf, 2);
  ts_closure_drop(closure);
}

static void sw_call_void(void *closure) {
  ts_obj_dup(closure);
  const TsClosureRef *f = closure;
  ((void (*)(void *, int64_t))f->code)(f->env, 0);
  ts_closure_drop(closure);
}

static void sw_call_status(void *closure, double status) {
  ts_obj_dup(closure);
  const TsClosureRef *f = closure;
  ((void (*)(void *, double, int64_t))f->code)(f->env, status, 1);
  ts_closure_drop(closure);
}

void ts_stream_wrap_dup(void *p) {
  TsStreamWrap *h = p;
  if (h && h->rc != TS_RC_PERSISTENT) h->rc++;
}

static void sw_queue_free(TsStreamWrap *h) {
  while (h->head) {
    SwWrite *w = h->head;
    h->head = w->next;
    ts_array_drop(w->bytes);
    free(w);
  }
  h->tail = NULL;
}

static void sw_unhold_loop(TsStreamWrap *h) {
  if (h->held && !h->unrefed) tsi_loop_unref();
  h->held = 0;
}

static void sw_let_go(TsStreamWrap *h) {
  if (h->tls) {
    h->tls_ops->shutdown(h->tls);
    h->tls_ops->release(h->tls);
    h->tls = NULL;
  }
  if (h->fd >= 0) close(h->fd);
  h->fd = -1;
  sw_unhold_loop(h);
  sw_queue_free(h);
}

void ts_stream_wrap_drop(void *p) {
  TsStreamWrap *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc <= 0 || (h->kind & TS_KIND_MASK) != TS_OBJ_STREAM_WRAP)
    rc_fail("drop of a stream handle already freed", h);
#endif
  if (--h->rc > 0) return;
  void *fs[9] = {h->onread, h->onwrite, h->onshutdown, h->onconnection, h->onconnect, h->onclose,
                 h->onhandshake, h->oncert, h->onsession};
  for (int i = 0; i < 9; i++) {
    if (fs[i]) ts_closure_drop(fs[i]);
  }
  sw_let_go(h);
  ts_free(h, (int64_t)sizeof(TsStreamWrap));
}

TS_ELEM_OPS(ts_elem_stream_wrap, void, ts_stream_wrap_dup, ts_stream_wrap_drop);

static void sw_nonblock(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
  int fd_fl = fcntl(fd, F_GETFD, 0);
  if (fd_fl >= 0) fcntl(fd, F_SETFD, fd_fl | FD_CLOEXEC);
}

static void sw_socket_opts(int fd) {
#ifdef SO_NOSIGPIPE
  setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &(int){1}, sizeof(int));
#else
  (void)fd;
#endif
}

static TsStreamWrap *sw_alloc(int fd, int32_t family) {
  TsStreamWrap *h = ts_alloc((int64_t)sizeof(TsStreamWrap));
  memset(h, 0, sizeof *h);
  h->rc = 1;
  h->kind = TS_OBJ_STREAM_WRAP;
  h->fd = fd;
  h->family = family;
  return h;
}

TsStreamWrap *tsi_stream_wrap_new(int fd) {
  sw_nonblock(fd);
  TsStreamWrap *h = sw_alloc(fd, 0);
  struct stat st;
  h->socket = fstat(fd, &st) == 0 && S_ISSOCK(st.st_mode);
  if (h->socket) sw_socket_opts(fd);
  return h;
}

TsStreamWrap *ts_stream_wrap_open(double fd) { return tsi_stream_wrap_new((int)fd); }

// `new TCP()` and `new Pipe()`: no descriptor until `bind` or `connect` says
// which family it is for.
TsStreamWrap *ts_tcp_wrap_new(void) {
  TsStreamWrap *h = sw_alloc(-1, 0);
  h->socket = 1;
  return h;
}

TsStreamWrap *ts_pipe_wrap_new(void) {
  TsStreamWrap *h = sw_alloc(-1, AF_UNIX);
  h->socket = 1;
  return h;
}

// What the poller should hold: readable while reading, writable while a
// write is queued. The registration takes a reference of its own.
static void sw_hold(TsStreamWrap *h, int32_t active) {
  if (active == h->held) return;
  h->held = active;
  if (h->unrefed) return;
  if (active) tsi_loop_ref();
  else tsi_loop_unref();
}

static void sw_poll_event(void *tag, int32_t what, int32_t err) {
  (void)err;
  tsi_stream_wrap_ready(tag, what);
}

static void sw_sync(TsStreamWrap *h) {
  int want = 0;
  if (h->fd >= 0 && !h->closed) {
    if ((h->reading && !h->tls_handshaking) || h->listening) want |= TS_POLL_READ;
    if (((h->head || h->shutting) && !h->tls_handshaking) || h->connecting) want |= TS_POLL_WRITE;
    want |= h->tls_want;
  }
  sw_hold(h, want != 0);
  if (want == h->mask) return;
  int was = h->mask;
  static const TsPollTagOps sw_poll_ops = { ts_stream_wrap_dup, ts_stream_wrap_drop, sw_poll_event };
  if (!was && want) tsi_loop_register_tag(TS_OBJ_STREAM_WRAP, &sw_poll_ops);
  if (!tsi_loop_watch_weak(h->fd >= 0 ? h->fd : 0, was, want, h)) return;
  h->mask = want;
  if (!was) ts_stream_wrap_dup(h);
  else if (!want) ts_stream_wrap_drop(h);
}

static void sw_set(void **slot, void *closure) {
  if (closure) ts_obj_dup(closure);
  if (*slot) ts_closure_drop(*slot);
  *slot = closure;
}

void ts_stream_wrap_on_read(TsStreamWrap *h, void *cb) { sw_set(&h->onread, cb); }
void ts_stream_wrap_on_write(TsStreamWrap *h, void *cb) { sw_set(&h->onwrite, cb); }

static void sw_readable(TsStreamWrap *h);

static void sw_pending_read(void *p) {
  TsStreamWrap *h = p;
  if (h->reading && !h->closed) sw_readable(h);
}

static void sw_undefer(void *p) { ts_stream_wrap_drop(p); }

double ts_stream_wrap_read_start(TsStreamWrap *h) {
  if (h->closed || h->fd < 0) return -EBADF;
  h->reading = 1;
  sw_sync(h);
  // A record decrypted before the reader stopped is in the record layer and
  // not in the kernel, so no readiness will say it is there.
  if (h->tls && !h->tls_handshaking && h->tls_ops->pending(h->tls) > 0) {
    ts_stream_wrap_dup(h);
    tsi_defer(sw_pending_read, h, sw_undefer);
  }
  return 0;
}

double ts_stream_wrap_read_stop(TsStreamWrap *h) {
  h->reading = 0;
  sw_sync(h);
  return 0;
}

static void sw_end(TsStreamWrap *h, double why) {
  h->reading = 0;
  sw_sync(h);
  TsArray *none = ts_array_new(1, 0, NULL);
  sw_call_read(h->onread, why, none);
  ts_array_drop(none);
}

// Reads until the descriptor has nothing more or the reader stops: `onread`
// is where a socket pushes, and a push past its mark is a `readStop`.
//
// Reads go directly into a 16 KB stack buffer and copy out into an exact-sized
// `TsArray`, avoiding an extra `ioctl(FIONREAD)` syscall per read and avoiding
// heap allocation on EOF or `EAGAIN`.
static void sw_tls_step(TsStreamWrap *h);
static void sw_tls_fail(TsStreamWrap *h, const char *msg);

// A session the record layer has been handed since it was last asked, told
// to the program between reads rather than from inside one: the callback that
// hands it over runs in the middle of `SSL_read`.
static void sw_tls_session(TsStreamWrap *h) {
  if (!h->tls || !h->onsession || !h->tls_ops->session_ready(h->tls)) return;
  sw_call_void(h->onsession);
}

// Reads through the record layer until it has nothing decrypted to give, which
// may be before the kernel has nothing: a record arrives whole or not at all.
static void sw_tls_readable(TsStreamWrap *h) {
  if (h->tls_handshaking) {
    sw_tls_step(h);
    return;
  }
  ts_stream_wrap_dup(h);
  while (h->reading && !h->closed && h->fd >= 0 && h->onread && h->tls) {
    char buf[SW_READ];
    int64_t n = 0;
    const char *msg = NULL;
    int r = h->tls_ops->read(h->tls, buf, (int64_t)sizeof buf, &n, &msg);
    if (r == TS_TLS_DONE) {
      if (n == 0) {
        sw_end(h, SW_EOF);
        break;
      }
      TsArray *a = ts_array_new(1, n, NULL);
      memcpy(a->data, buf, (size_t)n);
      h->bytes_read += (double)n;
      sw_call_read(h->onread, (double)n, a);
      ts_array_drop(a);
      continue;
    }
    if (r == TS_TLS_WANT_READ) break;
    if (r == TS_TLS_WANT_WRITE) {
      h->tls_want |= TS_POLL_WRITE;
      sw_sync(h);
      break;
    }
    sw_tls_fail(h, msg);
    sw_end(h, -EPROTO);
    break;
  }
  if (!h->closed) sw_tls_session(h);
  ts_stream_wrap_drop(h);
}

static void sw_readable(TsStreamWrap *h) {
  if (h->tls) {
    sw_tls_readable(h);
    return;
  }
  uint8_t stack_buf[16384];
  while (h->reading && !h->closed && h->fd >= 0 && h->onread) {
    ssize_t n = read(h->fd, stack_buf, sizeof stack_buf);
    if (n > 0) {
      TsArray *a = ts_array_new(1, (int64_t)n, NULL);
      memcpy(a->data, stack_buf, (size_t)n);
      h->bytes_read += (double)n;
      sw_call_read(h->onread, (double)n, a);
      ts_array_drop(a);
      // Less than the most one read takes is the kernel saying that was all
      // of it for now.
      if ((size_t)n < sizeof stack_buf) break;
      continue;
    }
    if (n == 0) {
      sw_end(h, SW_EOF);
      break;
    }
    if (errno == EINTR) continue;
    if (errno != EAGAIN && errno != EWOULDBLOCK) sw_end(h, -errno);
    break;
  }
}

// The most buffers one gathering write hands the kernel.
#define SW_IOV 64

// One gathering write, `MSG_NOSIGNAL` on a socket: what the kernel took, zero
// where it took nothing for now, or a negative errno. WASI has no signal to
// suppress and no `sendmsg`, so a socket there is written as a descriptor is.
static void sw_tls_fail(TsStreamWrap *h, const char *msg) {
  snprintf(h->tls_error, sizeof h->tls_error, "%s", msg ? msg : "the TLS connection failed");
}

// A gathering write through the record layer, which takes a buffer at a time.
// Nothing goes before the handshake has finished, and what is queued until
// then goes out once it has.
static ssize_t sw_tls_gather(TsStreamWrap *h, struct iovec *iov, int count) {
  if (h->tls_handshaking) return 0;
  ssize_t total = 0;
  for (int i = 0; i < count; i++) {
    const char *p = iov[i].iov_base;
    int64_t left = (int64_t)iov[i].iov_len;
    while (left > 0) {
      int64_t n = 0;
      const char *msg = NULL;
      int r = h->tls_ops->write(h->tls, p, left, &n, &msg);
      if (r == TS_TLS_DONE) {
        p += n;
        left -= n;
        total += n;
        continue;
      }
      if (r == TS_TLS_WANT_WRITE || r == TS_TLS_WANT_READ) {
        h->tls_want |= r == TS_TLS_WANT_WRITE ? TS_POLL_WRITE : TS_POLL_READ;
        h->bytes_written += (double)total;
        return total;
      }
      sw_tls_fail(h, msg);
      h->bytes_written += (double)total;
      return total ? total : -EPROTO;
    }
  }
  h->bytes_written += (double)total;
  return total;
}

static ssize_t sw_gather(TsStreamWrap *h, struct iovec *iov, int count) {
  if (h->tls) return sw_tls_gather(h, iov, count);
  for (;;) {
    ssize_t w;
#if defined(__wasi__)
    w = writev(h->fd, iov, count);
#else
    if (h->socket) {
      struct msghdr m;
      memset(&m, 0, sizeof m);
      m.msg_iov = iov;
      m.msg_iovlen = (__typeof__(m.msg_iovlen))count;
      w = sendmsg(h->fd, &m, MSG_NOSIGNAL);
    } else {
      w = writev(h->fd, iov, count);
    }
#endif
    if (w >= 0) {
      h->bytes_written += (double)w;
      return w;
    }
    if (errno == EINTR) continue;
    if (errno == EAGAIN || errno == EWOULDBLOCK) return 0;
    return -errno;
  }
}

// Answers what is left of `n` bytes from `p` after writing what the kernel
// takes, or a negative errno.
static int64_t sw_put(TsStreamWrap *h, const char *p, int64_t n) {
  while (n > 0) {
    struct iovec one = {(void *)(uintptr_t)p, (size_t)n};
    ssize_t w = sw_gather(h, &one, 1);
    if (w < 0) return w;
    if (w == 0) return n;
    p += w;
    n -= w;
  }
  return 0;
}

// Puts what is left of a write behind the ones already waiting. `owner` is the
// array `p` points into, held while the write waits, or NULL where the bytes
// belong to a string and a write that waits takes a copy.
static int sw_enqueue(TsStreamWrap *h, const char *p, int64_t n, TsArray *owner, int32_t report) {
  SwWrite *w = calloc(1, sizeof *w);
  if (!w) return 0;
  if (owner) {
    ts_array_dup(owner);
    w->bytes = owner;
    w->off = p - owner->data;
  } else {
    w->bytes = ts_array_new(1, n, NULL);
    memcpy(w->bytes->data, p, (size_t)n);
  }
  w->report = report;
  if (h->tail) h->tail->next = w;
  else h->head = w;
  h->tail = w;
  return 1;
}

static void sw_finish_shutdown(TsStreamWrap *h);

// The descriptor can take more: what waits goes in gathering writes of up to
// `SW_IOV` buffers, which is libuv's own flush of a stream's write queue, so a
// backlog of small writes costs a syscall per batch rather than per write.
static void sw_writable(TsStreamWrap *h) {
  while (h->head) {
    struct iovec iov[SW_IOV];
    int count = 0;
    int64_t offered = 0;
    for (SwWrite *w = h->head; w && count < SW_IOV; w = w->next, count++) {
      iov[count].iov_base = w->bytes->data + w->off;
      iov[count].iov_len = (size_t)(w->bytes->len - w->off);
      offered += w->bytes->len - w->off;
    }
    ssize_t took = sw_gather(h, iov, count);
    if (took == 0) return;
    int reports = 0;
    if (took < 0) {
      // Whatever was waiting is lost with the failed write, and the call that
      // queued the first of it hears once.
      while (h->head && !reports) {
        SwWrite *w = h->head;
        h->head = w->next;
        reports = w->report;
        ts_array_drop(w->bytes);
        free(w);
      }
      if (!h->head) h->tail = NULL;
      sw_sync(h);
      if (reports && h->onwrite) sw_call_status(h->onwrite, (double)took);
      return;
    }
    int64_t left = took;
    while (h->head) {
      SwWrite *w = h->head;
      int64_t rest = w->bytes->len - w->off;
      if (left < rest) {
        w->off += left;
        break;
      }
      left -= rest;
      h->head = w->next;
      reports += w->report;
      ts_array_drop(w->bytes);
      free(w);
    }
    if (!h->head) h->tail = NULL;
    sw_sync(h);
    for (int i = 0; i < reports && h->onwrite && !h->closed; i++) sw_call_status(h->onwrite, 0);
    if (h->closed || took < offered) return;
  }
  if (h->shutting) sw_finish_shutdown(h);
}

static double sw_write(TsStreamWrap *h, const char *p, int64_t n, TsArray *owner, int32_t report) {
  int64_t left = n;
  if (!h->head) {
    left = sw_put(h, p, n);
    if (left <= 0) return (double)left;
  }
  if (!sw_enqueue(h, p + (n - left), left, owner, report)) return -ENOMEM;
  sw_sync(h);
  return 1;
}

// `writeBuffer`: 0 where the kernel took all of it, 1 where the rest is
// queued and `onwrite` will hear, a negative errno where it failed.
double ts_stream_wrap_write(TsStreamWrap *h, TsArray *bytes) {
  if (h->closed || h->fd < 0) return -EBADF;
  return sw_write(h, bytes->data, bytes->len, bytes, 1);
}

// Copy a short rope's bytes into a stack buffer without mutating or flattening
// `s`, avoiding a heap allocation and release for transient HTTP writes.
#define SW_ROPE_BUF 4096
#define SW_ROPE_STACK 64

static int sw_rope_copy(const TsString *s, char *out) {
  const TsString *stack[SW_ROPE_STACK];
  int sp = 0;
  for (;;) {
    while (!s->data) {
      if (sp == SW_ROPE_STACK) return 0;
      stack[sp++] = s->right;
      s = s->left;
    }
    if (s->len) {
      memcpy(out, s->data, (size_t)s->len);
      out += s->len;
    }
    if (sp == 0) return 1;
    s = stack[--sp];
  }
}

// `writeUtf8String`, which is the string's own bytes with no `Buffer` between.
double ts_stream_wrap_write_utf8(TsStreamWrap *h, TsString *s) {
  if (h->closed || h->fd < 0) return -EBADF;
  if (s->data && s->u16len == s->len) return sw_write(h, s->data, s->len, NULL, 1);
  if (!s->data && s->len <= SW_ROPE_BUF) {
    char buf[SW_ROPE_BUF];
    if (sw_rope_copy(s, buf)) {
      if (s->u16len == s->len || !memchr(buf, 0xED, (size_t)s->len)) {
        return sw_write(h, buf, s->len, NULL, 1);
      }
    }
  }
  return sw_write(h, tsi_utf8(s), s->len, NULL, 1);
}

// `writeLatin1String`: an ASCII string's bytes are its latin1, which is every
// HTTP head node writes, and anything else is converted first.
double ts_stream_wrap_write_latin1(TsStreamWrap *h, TsString *s) {
  if (h->closed || h->fd < 0) return -EBADF;
  if (s->u16len == s->len) {
    if (s->data) return sw_write(h, s->data, s->len, NULL, 1);
    if (s->len <= SW_ROPE_BUF) {
      char buf[SW_ROPE_BUF];
      if (sw_rope_copy(s, buf)) return sw_write(h, buf, s->len, NULL, 1);
    }
    return sw_write(h, tsi_bytes(s), s->len, NULL, 1);
  }
  TsString *enc = ts_str_new_lit("latin1");
  TsArray *bytes = ts_buf_from_str(s, enc);
  ts_str_drop(enc);
  double r = sw_write(h, bytes->data, bytes->len, bytes, 1);
  ts_array_drop(bytes);
  return r;
}

// Fused HTTP response fast-path: combines an ASCII header and ASCII body
// (optionally with chunked framing and no trailers) directly into a stack
// buffer and writes in one `sw_write` call without allocating a concatenated
// string. Answers 3.0 when the caller must fall back to the full path.
double ts_stream_wrap_write_http(TsStreamWrap *h, TsString *header, TsString *body,
                                 int32_t chunked, int32_t is_latin1) {
  (void)is_latin1;
  if (h->closed || h->fd < 0) return -EBADF;
  if (!header || !body || header->u16len != header->len || body->u16len != body->len) {
    return 3.0;
  }
  if (header->len < 0 || body->len < 0) return 3.0;
  size_t hlen = (size_t)header->len;
  size_t blen = (size_t)body->len;
  if (hlen > SW_ROPE_BUF || blen > SW_ROPE_BUF) return 3.0;

  char hex[20];
  size_t hex_len = 0;
  size_t total;
  if (chunked) {
    if (blen > 0) {
      static const char hex_digits[] = "0123456789abcdef";
      char tmp[20];
      size_t v = blen;
      size_t n = 0;
      while (v > 0) {
        tmp[n++] = hex_digits[v & 15u];
        v >>= 4;
      }
      for (size_t i = 0; i < n; i++) hex[i] = tmp[n - 1 - i];
      hex_len = n;
      total = hlen + hex_len + 2 + blen + 7;
    } else {
      total = hlen + 5;
    }
  } else {
    total = hlen + blen;
  }
  if (total > SW_ROPE_BUF) return 3.0;

  char buf[SW_ROPE_BUF];
  char *dst = buf;
  if (hlen > 0) {
    if (header->data) {
      memcpy(dst, header->data, hlen);
    } else if (!sw_rope_copy(header, dst)) {
      return 3.0;
    }
    dst += hlen;
  }
  if (chunked) {
    if (blen > 0) {
      memcpy(dst, hex, hex_len);
      dst += hex_len;
      dst[0] = '\r';
      dst[1] = '\n';
      dst += 2;
      if (body->data) {
        memcpy(dst, body->data, blen);
      } else if (!sw_rope_copy(body, dst)) {
        return 3.0;
      }
      dst += blen;
      memcpy(dst, "\r\n0\r\n\r\n", 7);
      dst += 7;
    } else {
      memcpy(dst, "0\r\n\r\n", 5);
      dst += 5;
    }
  } else if (blen > 0) {
    if (body->data) {
      memcpy(dst, body->data, blen);
    } else if (!sw_rope_copy(body, dst)) {
      return 3.0;
    }
    dst += blen;
  }
  return sw_write(h, buf, (int64_t)(dst - buf), NULL, 1);
}

static TsArray *sw_buffer_at(TsArray *list, int64_t i) {
  TsArray *bytes = NULL;
  memcpy(&bytes, list->data + i * list->elem_size, sizeof bytes);
  return bytes;
}

// `writev`: the buffers in gathering writes under one completion, and what
// the kernel did not take queued behind whatever was waiting already.
double ts_stream_wrap_writev(TsStreamWrap *h, TsArray *list) {
  if (h->closed || h->fd < 0) return -EBADF;
  int64_t at = 0;
  int64_t into = 0;
  while (!h->head && at < list->len) {
    struct iovec iov[SW_IOV];
    int count = 0;
    int64_t offered = 0;
    for (int64_t i = at; i < list->len && count < SW_IOV; i++, count++) {
      TsArray *bytes = sw_buffer_at(list, i);
      int64_t from = i == at ? into : 0;
      iov[count].iov_base = bytes->data + from;
      iov[count].iov_len = (size_t)(bytes->len - from);
      offered += bytes->len - from;
    }
    ssize_t took = sw_gather(h, iov, count);
    if (took < 0) return (double)took;
    if (took == 0) break;
    int64_t left = took;
    while (at < list->len) {
      int64_t rest = sw_buffer_at(list, at)->len - into;
      if (left < rest) {
        into += left;
        break;
      }
      left -= rest;
      at++;
      into = 0;
    }
    if (took < offered) break;
  }
  if (at == list->len) return 0;
  for (int64_t i = at; i < list->len; i++) {
    TsArray *bytes = sw_buffer_at(list, i);
    int64_t from = i == at ? into : 0;
    if (!sw_enqueue(h, bytes->data + from, bytes->len - from, bytes, i + 1 == list->len)) return -ENOMEM;
  }
  sw_sync(h);
  return 1;
}

static void sw_finish_shutdown(TsStreamWrap *h) {
  h->shutting = 0;
  int status = 0;
  // The record layer's own end goes first, as TLSWrap's does: a peer that
  // reads the FIN without a `close_notify` cannot tell it from a truncation.
  if (h->tls && !h->tls_handshaking) h->tls_ops->shutdown(h->tls);
  if (h->fd >= 0 && shutdown(h->fd, SHUT_WR) != 0 && errno != ENOTSOCK && errno != ENOTCONN) {
    status = -errno;
  }
  sw_sync(h);
  void *cb = h->onshutdown;
  h->onshutdown = NULL;
  if (cb) {
    sw_call_status(cb, status);
    ts_closure_drop(cb);
  }
}

// `shutdown`, which ends the write side once what is queued has gone. It
// waits for the descriptor to be writable even when nothing is queued, which
// is libuv's `uv_shutdown`: the FIN goes out from the poll, so the close that
// follows it runs in that iteration's close phase, before the peer's next poll
// can see the FIN.
double ts_stream_wrap_shutdown(TsStreamWrap *h, void *cb) {
  if (h->closed || h->fd < 0) return -EBADF;
  sw_set(&h->onshutdown, cb);
  h->shutting = 1;
  sw_sync(h);
  return 0;
}

static void sw_cancelled(void *ctx) {
  TsStreamWrap *h = ctx;
  if (h->onwrite) sw_call_status(h->onwrite, -ECANCELED);
}

static void sw_closed(void *ctx) {
  TsStreamWrap *h = ctx;
  void *cb = h->onclose;
  h->onclose = NULL;
  if (cb) {
    sw_call_void(cb);
    ts_closure_drop(cb);
  }
  ts_stream_wrap_drop(h);
}

static void sw_close_discard(void *ctx) {
  TsStreamWrap *h = ctx;
  void *cb = h->onclose;
  h->onclose = NULL;
  if (cb) ts_closure_drop(cb);
  ts_stream_wrap_drop(h);
}

static void sw_close_now(TsStreamWrap *h);

// `close(callback)`: the descriptor goes now and nothing is read or written
// again, and the callback runs in the close phase of this turn, after the
// check phase, which is where `uv_close`'s runs node's. A write that was
// waiting is cancelled, and hears so on a later turn as a libuv request
// cancelled by `uv_close` tells node's.
void ts_stream_wrap_close(TsStreamWrap *h, void *cb) {
  if (h->closed) return;
  if (cb) {
    sw_set(&h->onclose, cb);
    ts_stream_wrap_dup(h);
    tsi_loop_closing(sw_closed, sw_close_discard, h);
  }
  sw_close_now(h);
}

static void sw_close_now(TsStreamWrap *h) {
  if (h->closed) return;
  h->closed = 1;
  h->reading = 0;
  h->listening = 0;
  h->connecting = 0;
  int waiting = 0;
  for (SwWrite *w = h->head; w; w = w->next) waiting |= w->report;
  sw_sync(h);
  sw_let_go(h);
  if (waiting) {
    ts_stream_wrap_dup(h);
    tsi_defer(sw_cancelled, h, sw_undefer);
  }
}

double ts_stream_wrap_fd(TsStreamWrap *h) { return h->fd; }
double ts_stream_wrap_bytes_read(TsStreamWrap *h) { return h->bytes_read; }
double ts_stream_wrap_bytes_written(TsStreamWrap *h) { return h->bytes_written; }
// How much is waiting for the descriptor, node's `writeQueueSize`.
double ts_stream_wrap_queue_size(TsStreamWrap *h) {
  double n = 0;
  for (SwWrite *w = h->head; w; w = w->next) n += (double)(w->bytes->len - w->off);
  return n;
}

// ------------------------------------------------------------ the socket half
//
// node's `TCP` and `Pipe` methods. Each answers 0 or a negative errno as
// libuv's do; a `connect` reports through its callback on a later turn
// whether the kernel finished it at once or not, which is libuv's order.

typedef union SwAddr {
  struct sockaddr sa;
  struct sockaddr_in in;
  struct sockaddr_in6 in6;
  struct sockaddr_un un;
} SwAddr;

// The descriptor `bind` or `connect` needs, made the first time one is
// asked for.
static int sw_ensure_socket(TsStreamWrap *h, int family) {
  if (h->closed) return -EBADF;
  if (h->fd >= 0) return 0;
  int fd = socket(family, SOCK_STREAM, 0);
  if (fd < 0) return -errno;
  sw_nonblock(fd);
  sw_socket_opts(fd);
  h->fd = fd;
  h->family = family;
  return 0;
}

static int sw_inet(TsString *host, double port, SwAddr *a, socklen_t *len) {
  TsSockAddr ss;
  if (!tsi_addr_parse(host, (int32_t)port, &ss, len)) return -EINVAL;
  memset(a, 0, sizeof *a);
  memcpy(a, &ss, *len);
  return 0;
}

// WASI has no Unix domain sockets, so a pipe there is `EAFNOSUPPORT` at the
// `bind` or `connect` that names one, which is what a platform without the
// family answers node.
static int sw_unix(TsString *path, SwAddr *a, socklen_t *len) {
#if defined(__wasi__)
  (void)path;
  (void)a;
  (void)len;
  return -EAFNOSUPPORT;
#else
  memset(a, 0, sizeof *a);
  a->un.sun_family = AF_UNIX;
  const char *p = ts_str_flatten(path);
  if ((size_t)path->len >= sizeof a->un.sun_path) return -ENAMETOOLONG;
  memcpy(a->un.sun_path, p, (size_t)path->len);
  *len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + (size_t)path->len + 1);
  return 0;
#endif
}

// The two flags node passes, `UV_TCP_IPV6ONLY` and `UV_TCP_REUSEPORT`.
#define SW_IPV6ONLY 1
#define SW_REUSEPORT 2

// `bind(address, port, flags)`, the family read off the address. A server
// rebinds a port in `TIME_WAIT`, as libuv lets every TCP bind.
double ts_tcp_wrap_bind(TsStreamWrap *h, TsString *host, double port, double flags) {
  SwAddr a;
  socklen_t len;
  int err = sw_inet(host, port, &a, &len);
  if (err) return err;
  err = sw_ensure_socket(h, a.sa.sa_family);
  if (err) return err;
  if (h->family != a.sa.sa_family) return -EINVAL;
  int one = 1;
  setsockopt(h->fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
  if (a.sa.sa_family == AF_INET6) {
    int only = ((int)flags & SW_IPV6ONLY) ? 1 : 0;
    setsockopt(h->fd, IPPROTO_IPV6, IPV6_V6ONLY, &only, sizeof only);
  }
#ifdef SO_REUSEPORT
  if ((int)flags & SW_REUSEPORT) setsockopt(h->fd, SOL_SOCKET, SO_REUSEPORT, &one, sizeof one);
#endif
  if (bind(h->fd, &a.sa, len) != 0) return -errno;
  return 0;
}

double ts_pipe_wrap_bind(TsStreamWrap *h, TsString *path) {
  SwAddr a;
  socklen_t len;
  int err = sw_unix(path, &a, &len);
  if (err) return err;
  err = sw_ensure_socket(h, AF_UNIX);
  if (err) return err;
  if (bind(h->fd, &a.sa, len) != 0) return -errno;
  return 0;
}

// `fchmod(mode)` on a bound pipe, node's `readableAll` and `writableAll`:
// the mode is libuv's two bits, read for owner, group and others alike.
double ts_pipe_wrap_fchmod(TsStreamWrap *h, double mode) {
  if (h->fd < 0) return -EBADF;
#if defined(__wasi__)
  (void)mode;
  return -EAFNOSUPPORT;
#else
  SwAddr a;
  socklen_t len = sizeof a;
  memset(&a, 0, sizeof a);
  if (getsockname(h->fd, &a.sa, &len) != 0) return -errno;
  mode_t m = 0;
  if ((int)mode & 1) m |= S_IRUSR | S_IRGRP | S_IROTH;
  if ((int)mode & 2) m |= S_IWUSR | S_IWGRP | S_IWOTH;
  if (chmod(a.un.sun_path, m) != 0) return -errno;
  return 0;
#endif
}

// Takes every connection waiting, each a handle of its own handed to
// `onconnection`, until the kernel has no more. An accept that fails for a
// reason other than an empty queue is reported with the listening handle in
// the second place, which the callee does not read.
static void sw_accept(TsStreamWrap *h) {
  while (h->listening && !h->closed && h->fd >= 0 && h->onconnection) {
    int fd = accept(h->fd, NULL, NULL);
    if (fd < 0) {
      if (errno == EINTR) continue;
      if (errno == EAGAIN || errno == EWOULDBLOCK || errno == ECONNABORTED) return;
      ts_obj_dup(h->onconnection);
      const TsClosureRef *f = h->onconnection;
      void *cb = h->onconnection;
      ((void (*)(void *, double, void *, int64_t))f->code)(f->env, (double)-errno, h, 2);
      ts_closure_drop(cb);
      return;
    }
    sw_nonblock(fd);
    sw_socket_opts(fd);
    TsStreamWrap *c = sw_alloc(fd, h->family);
    c->socket = 1;
    void *cb = h->onconnection;
    ts_obj_dup(cb);
    const TsClosureRef *f = cb;
    ((void (*)(void *, double, void *, int64_t))f->code)(f->env, 0, c, 2);
    ts_closure_drop(cb);
    ts_stream_wrap_drop(c);
  }
}

double ts_stream_wrap_listen(TsStreamWrap *h, double backlog, void *cb) {
  if (h->closed) return -EBADF;
  if (h->fd < 0) {
    // A TCP server that was never bound listens on a port of the kernel's
    // choosing on every interface, as `uv_listen` does.
    int err = sw_ensure_socket(h, h->family == AF_UNIX ? AF_UNIX : AF_INET);
    if (err) return err;
  }
  if (listen(h->fd, (int)backlog) != 0) return -errno;
  sw_set(&h->onconnection, cb);
  h->listening = 1;
  sw_sync(h);
  return 0;
}

static void sw_connect_report(TsStreamWrap *h, int status) {
  void *cb = h->onconnect;
  h->onconnect = NULL;
  if (!cb) return;
  if (!h->closed) sw_call_status(cb, status);
  ts_closure_drop(cb);
}

static void sw_connect_later(void *ctx) {
  TsStreamWrap *h = ctx;
  sw_connect_report(h, h->connect_status);
}

static double sw_connect(TsStreamWrap *h, const SwAddr *a, socklen_t len, void *cb) {
  int err = sw_ensure_socket(h, a->sa.sa_family);
  if (err) return err;
  if (h->connecting || h->onconnect) return -EALREADY;
  sw_set(&h->onconnect, cb);
  int r;
  do {
    r = connect(h->fd, &a->sa, len);
  } while (r != 0 && errno == EINTR);
  if (r != 0 && errno == EINPROGRESS) {
    h->connecting = 1;
    sw_sync(h);
    return 0;
  }
  h->connect_status = r == 0 ? 0 : -errno;
  ts_stream_wrap_dup(h);
  tsi_defer(sw_connect_later, h, sw_undefer);
  return 0;
}

double ts_tcp_wrap_connect(TsStreamWrap *h, TsString *host, double port, void *cb) {
  SwAddr a;
  socklen_t len;
  int err = sw_inet(host, port, &a, &len);
  if (err) return err;
  return sw_connect(h, &a, len, cb);
}

double ts_pipe_wrap_connect(TsStreamWrap *h, TsString *path, void *cb) {
  SwAddr a;
  socklen_t len;
  int err = sw_unix(path, &a, &len);
  if (err) return err;
  return sw_connect(h, &a, len, cb);
}

static void sw_connected(TsStreamWrap *h) {
  int soerr = 0;
  socklen_t n = sizeof soerr;
  if (getsockopt(h->fd, SOL_SOCKET, SO_ERROR, &soerr, &n) != 0) soerr = errno;
  h->connecting = 0;
  sw_sync(h);
  sw_connect_report(h, -soerr);
}

static int32_t sw_family(int af) { return af == AF_INET6 ? 6 : af == AF_INET ? 4 : 0; }

static double sw_name(TsStreamWrap *h, int peer) {
  if (h->fd < 0) return -EBADF;
  TsSockAddr ss;
  socklen_t len = sizeof ss;
  memset(&ss, 0, sizeof ss);
  int r = peer ? getpeername(h->fd, &ss.sa, &len) : getsockname(h->fd, &ss.sa, &len);
  if (r != 0) return -errno;
  if (ss.sa.sa_family != AF_INET && ss.sa.sa_family != AF_INET6) return -EINVAL;
  if (peer) {
    tsi_addr_text(&ss, h->peer, sizeof h->peer, &h->peer_port);
    h->peer_family = sw_family(ss.sa.sa_family);
  } else {
    tsi_addr_text(&ss, h->local, sizeof h->local, &h->local_port);
    h->local_family = sw_family(ss.sa.sa_family);
  }
  return 0;
}

double ts_tcp_wrap_getsockname(TsStreamWrap *h) { return sw_name(h, 0); }
double ts_tcp_wrap_getpeername(TsStreamWrap *h) { return sw_name(h, 1); }
TsString *ts_tcp_wrap_sock_address(TsStreamWrap *h) { return ts_str_new_lit(h->local); }
TsString *ts_tcp_wrap_peer_address(TsStreamWrap *h) { return ts_str_new_lit(h->peer); }
double ts_tcp_wrap_sock_port(TsStreamWrap *h) { return h->local_port; }
double ts_tcp_wrap_peer_port(TsStreamWrap *h) { return h->peer_port; }
double ts_tcp_wrap_sock_family(TsStreamWrap *h) { return h->local_family; }
double ts_tcp_wrap_peer_family(TsStreamWrap *h) { return h->peer_family; }

double ts_tcp_wrap_set_no_delay(TsStreamWrap *h, int32_t on) {
  if (h->fd < 0) return -EBADF;
  int v = on ? 1 : 0;
  if (setsockopt(h->fd, IPPROTO_TCP, TCP_NODELAY, &v, sizeof v) != 0) return -errno;
  return 0;
}

// `setKeepAlive(enable, delay)`, the delay in seconds as node hands it over.
double ts_tcp_wrap_set_keep_alive(TsStreamWrap *h, int32_t on, double delay) {
  if (h->fd < 0) return -EBADF;
  int v = on ? 1 : 0;
  if (setsockopt(h->fd, SOL_SOCKET, SO_KEEPALIVE, &v, sizeof v) != 0) return -errno;
#ifdef TCP_KEEPIDLE
  if (on && delay > 0) {
    int secs = (int)delay;
    setsockopt(h->fd, IPPROTO_TCP, TCP_KEEPIDLE, &secs, sizeof secs);
  }
#else
  (void)delay;
#endif
  return 0;
}

// `setTypeOfService(tos)` and `getTypeOfService()`: the IPv4 header's TOS
// byte or the IPv6 traffic class, whichever family the socket is. The getter
// answers the byte or a negative errno.
double ts_tcp_wrap_set_tos(TsStreamWrap *h, double tos) {
  if (h->fd < 0) return -EBADF;
#if defined(IP_TOS) && defined(IPV6_TCLASS)
  int v = (int)tos;
  int r = h->family == AF_INET6 ? setsockopt(h->fd, IPPROTO_IPV6, IPV6_TCLASS, &v, sizeof v)
                                 : setsockopt(h->fd, IPPROTO_IP, IP_TOS, &v, sizeof v);
  return r == 0 ? 0 : -errno;
#else
  (void)tos;
  return -ENOTSUP;
#endif
}

double ts_tcp_wrap_get_tos(TsStreamWrap *h) {
  if (h->fd < 0) return -EBADF;
#if defined(IP_TOS) && defined(IPV6_TCLASS)
  int v = 0;
  socklen_t n = sizeof v;
  int r = h->family == AF_INET6 ? getsockopt(h->fd, IPPROTO_IPV6, IPV6_TCLASS, &v, &n)
                                 : getsockopt(h->fd, IPPROTO_IP, IP_TOS, &v, &n);
  return r == 0 ? v : -errno;
#else
  return -ENOTSUP;
#endif
}

void ts_stream_wrap_ref(TsStreamWrap *h) {
  if (!h->unrefed) return;
  h->unrefed = 0;
  if (h->held) tsi_loop_ref();
}

void ts_stream_wrap_unref(TsStreamWrap *h) {
  if (h->unrefed) return;
  h->unrefed = 1;
  if (h->held) tsi_loop_unref();
}

int32_t ts_stream_wrap_has_ref(TsStreamWrap *h) { return !h->unrefed; }

// `reset`: the connection goes with an RST rather than a FIN, which a zero
// linger makes `close` send.
// WASI has no linger to set, so there it is `ENOTSUP`, which `resetAndDestroy`
// reports as the error it is rather than closing with a FIN instead.
double ts_tcp_wrap_reset(TsStreamWrap *h, void *cb) {
  if (h->fd < 0) return -EBADF;
#if defined(__wasi__)
  (void)cb;
  return -ENOTSUP;
#else
  struct linger l = {1, 0};
  if (setsockopt(h->fd, SOL_SOCKET, SO_LINGER, &l, sizeof l) != 0) return -errno;
  ts_stream_wrap_close(h, cb);
  return 0;
#endif
}

// One move of the handshake. Done or failed, `onhandshake` hears which once,
// and whatever was written meanwhile goes out behind it.
static void sw_tls_step(TsStreamWrap *h) {
  const char *msg = NULL;
  int r = h->tls_ops->handshake(h->tls, &msg);
  h->tls_want = 0;
  if (r == TS_TLS_WANT_READ || r == TS_TLS_WANT_WRITE) {
    h->tls_want = r == TS_TLS_WANT_READ ? TS_POLL_READ : TS_POLL_WRITE;
    sw_sync(h);
    return;
  }
  // Nothing to wait on until the program answers, which may be a later turn:
  // `SNICallback` is asynchronous in node.
  if (r == TS_TLS_WANT_CERT) {
    sw_sync(h);
    if (h->oncert) {
      ts_stream_wrap_dup(h);
      sw_call_void(h->oncert);
      ts_stream_wrap_drop(h);
    }
    return;
  }
  h->tls_handshaking = 0;
  if (r != TS_TLS_DONE) sw_tls_fail(h, msg);
  sw_sync(h);
  void *cb = h->onhandshake;
  h->onhandshake = NULL;
  ts_stream_wrap_dup(h);
  if (cb) {
    sw_call_status(cb, r == TS_TLS_DONE ? 0 : -EPROTO);
    ts_closure_drop(cb);
  }
  if (r == TS_TLS_DONE && !h->closed) {
    sw_tls_session(h);
    if (h->head && !h->closed) sw_writable(h);
    if (h->reading && !h->closed) sw_readable(h);
  }
  ts_stream_wrap_drop(h);
}

void tsi_stream_wrap_set_tls(TsStreamWrap *h, void *tls, const TsTlsOps *ops, void *onhandshake,
                             void *oncert, void *onsession) {
  h->tls = tls;
  h->tls_ops = ops;
  h->tls_handshaking = 1;
  h->tls_error[0] = 0;
  sw_set(&h->onhandshake, onhandshake);
  sw_set(&h->oncert, oncert);
  sw_set(&h->onsession, onsession);
  sw_tls_step(h);
}

void tsi_stream_wrap_tls_resume(TsStreamWrap *h) {
  if (h->tls && h->tls_handshaking && !h->closed) sw_tls_step(h);
}

// The descriptor and its record layer handed to another owner, which is what
// a WebSocket upgrade over a TypeScript `http.Server` does: the poller lets
// go of the handle first, so the new owner's registration is the only one,
// and the handle is left closed with nothing of its own to close.
int tsi_stream_wrap_hand_over(TsStreamWrap *h, int *fd, void **tls, const TsTlsOps **ops) {
  if (h->closed || h->fd < 0) return 0;
  h->reading = 0;
  h->listening = 0;
  h->connecting = 0;
  h->closed = 1;
  sw_sync(h);
  *fd = h->fd;
  *tls = h->tls;
  *ops = h->tls_ops;
  h->tls = NULL;
  h->tls_ops = NULL;
  h->fd = -1;
  sw_unhold_loop(h);
  sw_queue_free(h);
  return 1;
}

void *tsi_stream_wrap_tls(const TsStreamWrap *h) { return h->tls; }
int tsi_stream_wrap_fd(const TsStreamWrap *h) { return h->fd; }

TsString *ts_stream_wrap_tls_error(TsStreamWrap *h) { return ts_str_new_lit(h->tls_error); }

void tsi_stream_wrap_ready(void *tag, int32_t what) {
  TsStreamWrap *h = tag;
  if (h->closed) return;
  if (h->tls && h->tls_handshaking && !h->connecting) {
    if (what & (TS_EV_READ | TS_EV_WRITE | TS_EV_ERROR | TS_EV_EOF)) sw_tls_step(h);
    return;
  }
  // A read that had to write first gets on once the descriptor can take it.
  if (h->tls && (h->tls_want & TS_POLL_WRITE) && (what & TS_EV_WRITE)) {
    h->tls_want &= ~TS_POLL_WRITE;
    sw_sync(h);
    if (h->reading) sw_readable(h);
  }
  if (h->connecting) {
    if (what & (TS_EV_WRITE | TS_EV_ERROR | TS_EV_EOF)) sw_connected(h);
    return;
  }
  if (h->listening) {
    if (what & (TS_EV_READ | TS_EV_ERROR)) sw_accept(h);
    return;
  }
  // A hangup is a write event too, which is libuv's `uv__stream_io`: a pipe's
  // read end asked to shut down reports nothing else, and the shutdown has to
  // finish for the stream to.
  if (what & (TS_EV_WRITE | TS_EV_ERROR | TS_EV_EOF)) sw_writable(h);
  if ((what & (TS_EV_READ | TS_EV_EOF | TS_EV_ERROR)) && h->reading && !h->closed) sw_readable(h);
}

int32_t tsi_stream_wrap_traced(const void *p) {
  const TsStreamWrap *h = p;
  return h->onread || h->onwrite || h->onshutdown || h->onconnection || h->onconnect || h->onclose || h->onhandshake
         || h->oncert || h->onsession;
}

void tsi_stream_wrap_trace(void *p, TsTrace *t) {
  TsStreamWrap *h = p;
  void *fs[9] = {h->onread, h->onwrite, h->onshutdown, h->onconnection, h->onconnect, h->onclose,
                 h->onhandshake, h->oncert, h->onsession};
  for (int i = 0; i < 9; i++) {
    if (fs[i]) tsi_trace_push(t, tsi_child_of(fs[i], TS_CHILD_OBJECT));
  }
}

void tsi_stream_wrap_release(void *p) {
  TsStreamWrap *h = p;
  void *fs[9] = {h->onread, h->onwrite, h->onshutdown, h->onconnection, h->onconnect, h->onclose,
                 h->onhandshake, h->oncert, h->onsession};
  h->onread = h->onwrite = h->onshutdown = h->onconnection = h->onconnect = h->onclose = NULL;
  h->onhandshake = h->oncert = h->onsession = NULL;
  for (int i = 0; i < 9; i++) {
    if (fs[i] && !tsi_doomed(tsi_child_of(fs[i], TS_CHILD_OBJECT))) ts_closure_drop(fs[i]);
  }
  sw_let_go(h);
}

void tsi_stream_wrap_free(void *p) {
  ts_free(p, (int64_t)sizeof(TsStreamWrap));
}
