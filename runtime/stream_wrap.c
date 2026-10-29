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
#include "stream_wrap.h"

#include "async.h"
#include "collections.h"
#include "poll.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/uio.h>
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
  double bytes_read;
  double bytes_written;
  void *onread;
  void *onwrite;
  void *onshutdown;
  // The write the kernel did not take whole, the one `onwrite` is owed.
  SwWrite *head;
  SwWrite *tail;
};

// Each held across its call, which may register another in its place and let
// go of the one that is running.
static void sw_call_read(void *closure, double n, void *buf) {
  ts_obj_dup(closure);
  const TsClosureRef *f = closure;
  ((void (*)(void *, double, void *, int64_t))f->code)(f->env, n, buf, 2);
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

static void sw_let_go(TsStreamWrap *h) {
  if (h->fd >= 0) close(h->fd);
  h->fd = -1;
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
  void *fs[3] = {h->onread, h->onwrite, h->onshutdown};
  for (int i = 0; i < 3; i++) {
    if (fs[i]) ts_closure_drop(fs[i]);
  }
  sw_let_go(h);
  ts_free(h, (int64_t)sizeof(TsStreamWrap));
}

TS_ELEM_OPS(ts_elem_stream_wrap, void, ts_stream_wrap_dup, ts_stream_wrap_drop);

TsStreamWrap *tsi_stream_wrap_new(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
  TsStreamWrap *h = ts_alloc((int64_t)sizeof(TsStreamWrap));
  memset(h, 0, sizeof *h);
  h->rc = 1;
  h->kind = TS_OBJ_STREAM_WRAP;
  h->fd = fd;
  struct stat st;
  h->socket = fstat(fd, &st) == 0 && S_ISSOCK(st.st_mode);
#ifdef SO_NOSIGPIPE
  if (h->socket) setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &(int){1}, sizeof(int));
#endif
  return h;
}

TsStreamWrap *ts_stream_wrap_open(double fd) { return tsi_stream_wrap_new((int)fd); }

// What the poller should hold: readable while reading, writable while a
// write is queued. The registration takes a reference of its own.
static void sw_sync(TsStreamWrap *h) {
  int want = 0;
  if (h->fd >= 0 && !h->closed) {
    if (h->reading) want |= TS_POLL_READ;
    if (h->head) want |= TS_POLL_WRITE;
  }
  if (want == h->mask) return;
  int was = h->mask;
  if (!tsi_loop_watch(h->fd >= 0 ? h->fd : 0, was, want, h)) return;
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

double ts_stream_wrap_read_start(TsStreamWrap *h) {
  if (h->closed || h->fd < 0) return -EBADF;
  h->reading = 1;
  sw_sync(h);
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
// The buffer handed over is the one read into, sized by what the kernel says
// is waiting, so a chunk is never copied on its way to the program. Where it
// says nothing, at the end or for a descriptor `FIONREAD` does not answer,
// the read goes through a buffer on the stack instead.
static void sw_readable(TsStreamWrap *h) {
  while (h->reading && !h->closed && h->fd >= 0 && h->onread) {
    int waiting = 0;
    ssize_t n;
    TsArray *a = NULL;
    if (ioctl(h->fd, FIONREAD, &waiting) == 0 && waiting > 0) {
      int64_t want = waiting < SW_READ ? waiting : SW_READ;
      a = ts_array_new(1, want, NULL);
      n = read(h->fd, a->data, (size_t)want);
      if (n > 0) a->len = n;
    } else {
      char buf[SW_READ];
      n = read(h->fd, buf, sizeof buf);
      if (n > 0) {
        a = ts_array_new(1, (int64_t)n, NULL);
        memcpy(a->data, buf, (size_t)n);
      }
    }
    if (n > 0) {
      h->bytes_read += (double)n;
      sw_call_read(h->onread, (double)n, a);
      ts_array_drop(a);
      // Less than the most one read takes is the kernel saying that was all
      // of it for now.
      if (n < SW_READ) break;
      continue;
    }
    if (a) ts_array_drop(a);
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
// where it took nothing for now, or a negative errno.
static ssize_t sw_gather(TsStreamWrap *h, struct iovec *iov, int count) {
  for (;;) {
    ssize_t w;
    if (h->socket) {
      struct msghdr m;
      memset(&m, 0, sizeof m);
      m.msg_iov = iov;
      m.msg_iovlen = count;
      w = sendmsg(h->fd, &m, MSG_NOSIGNAL);
    } else {
      w = writev(h->fd, iov, count);
    }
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

// `writeUtf8String`, which is the string's own bytes with no `Buffer` between.
double ts_stream_wrap_write_utf8(TsStreamWrap *h, TsString *s) {
  if (h->closed || h->fd < 0) return -EBADF;
  return sw_write(h, tsi_utf8(s), s->len, NULL, 1);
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
  if (h->fd >= 0 && shutdown(h->fd, SHUT_WR) != 0 && errno != ENOTSOCK && errno != ENOTCONN) {
    status = -errno;
  }
  void *cb = h->onshutdown;
  h->onshutdown = NULL;
  if (cb) {
    sw_call_status(cb, status);
    ts_closure_drop(cb);
  }
}

static void sw_shutdown_later(void *ctx) {
  TsStreamWrap *h = ctx;
  if (!h->head) sw_finish_shutdown(h);
  else h->shutting = 1;
}

static void sw_unhold(void *ctx) { ts_stream_wrap_drop(ctx); }

// `shutdown`, which ends the write side once what is queued has gone, and
// answers on a later turn as node's `ShutdownWrap` does.
double ts_stream_wrap_shutdown(TsStreamWrap *h, void *cb) {
  if (h->closed || h->fd < 0) return -EBADF;
  sw_set(&h->onshutdown, cb);
  ts_stream_wrap_dup(h);
  tsi_defer(sw_shutdown_later, h, sw_unhold);
  return 0;
}

static void sw_cancelled(void *ctx) {
  TsStreamWrap *h = ctx;
  if (h->onwrite) sw_call_status(h->onwrite, -ECANCELED);
}

// `close`: the descriptor goes now and nothing is read or written again. A
// write that was waiting is cancelled, and hears so on a later turn as a
// libuv request cancelled by `uv_close` tells node's.
void ts_stream_wrap_close(TsStreamWrap *h) {
  if (h->closed) return;
  h->closed = 1;
  h->reading = 0;
  int waiting = 0;
  for (SwWrite *w = h->head; w; w = w->next) waiting |= w->report;
  sw_sync(h);
  sw_let_go(h);
  if (waiting) {
    ts_stream_wrap_dup(h);
    tsi_defer(sw_cancelled, h, sw_unhold);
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

void tsi_stream_wrap_ready(void *tag, int32_t what) {
  TsStreamWrap *h = tag;
  if (h->closed) return;
  if (what & (TS_EV_WRITE | TS_EV_ERROR)) sw_writable(h);
  if ((what & (TS_EV_READ | TS_EV_EOF | TS_EV_ERROR)) && h->reading && !h->closed) sw_readable(h);
}

int32_t tsi_stream_wrap_traced(const void *p) {
  const TsStreamWrap *h = p;
  return h->onread || h->onwrite || h->onshutdown;
}

void tsi_stream_wrap_trace(void *p, TsTrace *t) {
  TsStreamWrap *h = p;
  void *fs[3] = {h->onread, h->onwrite, h->onshutdown};
  for (int i = 0; i < 3; i++) {
    if (fs[i]) tsi_trace_push(t, tsi_child_of(fs[i], TS_CHILD_OBJECT));
  }
}

void tsi_stream_wrap_release(void *p) {
  TsStreamWrap *h = p;
  void *fs[3] = {h->onread, h->onwrite, h->onshutdown};
  h->onread = h->onwrite = h->onshutdown = NULL;
  for (int i = 0; i < 3; i++) {
    if (fs[i] && !tsi_doomed(tsi_child_of(fs[i], TS_CHILD_OBJECT))) ts_closure_drop(fs[i]);
  }
  sw_let_go(h);
}

void tsi_stream_wrap_free(void *p) {
  ts_free(p, (int64_t)sizeof(TsStreamWrap));
}
