// `node:stream`'s own shape, and the file that feeds one.
//
// Web streams are the primitive and this is the adapter over them, which is
// the same rule `node:https` follows by being `http.serve` with a record layer
// under it. A `Readable` here is a `TsStream` and a set of listeners: the
// stream does the queueing, the appetite and the cancel, and what this adds is
// node's shape, which is that a `data` listener starts the flow and the
// chunks arrive as events rather than as awaited reads.
//
// Its own unit because neither half belongs to the other two. `stream.c` is
// the Streams Standard and knows nothing of listeners; `fs.c` owns the pool
// plumbing for one-shot calls and would pull the whole stream layer into every
// program that opens a file if it named it. Nothing here is on any other
// program's path.
#include "async.h"
#include "collections.h"
#include "emitter.h"
#include "except.h"
#include "pool.h"
#include "rt.h"
#include "stream.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

// What node reads at a time, which is observable: the chunk boundaries are
// what a `data` listener sees, and a file of 200,000 bytes arrives as
// 65536, 65536, 65536, 3392 under node and has to here.
#define TS_FS_CHUNK 65536

void tsi_uv_error(int err, const char **code, const char **text);

// ----------------------------------------------------------- the file source

typedef struct {
  TsWork w;
  struct FileSource *src;
  char buf[TS_FS_CHUNK];
  int64_t got;
  int err;
} FileRead;

typedef struct FileSource {
  int fd;
  TsStream *stream;
  // The consumer's appetite, which is what makes this a stream rather than a
  // read of the whole file into memory: no read is started while it is zero.
  int want;
  int reading;
  int done;
  int64_t pos;
  char *path;
} FileSource;

static void file_pump(FileSource *s);

static void file_read_run(TsWork *w) {
  FileRead *r = (FileRead *)w;
  FileSource *s = r->src;
  for (;;) {
    ssize_t n = pread(s->fd, r->buf, TS_FS_CHUNK, (off_t)s->pos);
    if (n >= 0) {
      r->got = n;
      return;
    }
    if (errno == EINTR) continue;
    r->err = errno;
    return;
  }
}

static void file_read_done(TsWork *w) {
  FileRead *r = (FileRead *)w;
  FileSource *s = r->src;
  TsStream *held = s->stream;
  s->reading = 0;
  if (r->err) {
    const char *code;
    const char *text;
    tsi_uv_error(r->err, &code, &text);
    char msg[4300];
    snprintf(msg, sizeof msg, "%s: %s, read", code, text);
    s->done = 1;
    tsi_stream_fail(s->stream, msg);
  } else if (r->got == 0) {
    s->done = 1;
    tsi_stream_close(s->stream);
  } else {
    s->pos += r->got;
    tsi_stream_push(s->stream, r->buf, r->got);
    file_pump(s);
  }
  // The reference the read took, which is what kept the source alive: the
  // stream holds the source, so a read in flight holding the stream is what
  // stops a completion touching a source the program has already let go.
  ts_stream_drop(held);
  free(r);
}

static void file_pump(FileSource *s) {
  if (s->done || s->reading || !s->want || s->fd < 0) return;
  FileRead *r = calloc(1, sizeof *r);
  if (!r) {
    s->done = 1;
    tsi_stream_fail(s->stream, "out of memory reading a file");
    return;
  }
  r->src = s;
  r->w.run = file_read_run;
  r->w.done = file_read_done;
  s->reading = 1;
  ts_stream_dup(s->stream);
  if (!tsi_loop_submit(&r->w)) {
    s->reading = 0;
    s->done = 1;
    ts_stream_drop(s->stream);
    free(r);
    tsi_stream_fail(s->stream, "could not start a file read");
  }
}

static void file_want(void *source, int on) {
  FileSource *s = source;
  s->want = on;
  if (on) file_pump(s);
}

// The consumer will not read the rest, so the descriptor goes back now rather
// than when the last reference to the stream does. There is nothing to wait
// for, which is what the null answer says.
static TsPromise *file_cancel(void *source) {
  FileSource *s = source;
  s->done = 1;
  // Not while a read is on a pool thread: that one is holding the descriptor
  // and `file_source_drop` closes it once the stream and everything reading
  // for it have gone.
  if (s->fd >= 0 && !s->reading) {
    close(s->fd);
    s->fd = -1;
  }
  return NULL;
}

static const TsStreamSource file_source_ops = {file_want, file_cancel};

// Held by the stream for as long as it exists, so a source outlives every read
// that is still on the pool: a completion touches `s` after the program has
// let the stream go.
static void file_source_drop(void *p) {
  FileSource *s = p;
  if (s->fd >= 0) close(s->fd);
  free(s->path);
  free(s);
}

// ------------------------------------------------------- the node-shaped half
//
// A `Readable` is that stream and a set of listeners. What the shape adds is
// node's rule that registering a `data` listener starts the flow: nothing is
// read until somebody is listening or `resume` was called, and `pause` stops
// asking for more without losing what is queued.
typedef struct TsReadable {
  int32_t rc;
  int32_t kind;
  TsStream *inner;
  TsListener *on_data;
  TsListener *on_end;
  TsListener *on_error;
  TsListener *on_close;
  int32_t flowing;
  int32_t pulling;
  int32_t finished;
  // An open that failed, which node reports through the stream on a later
  // tick rather than by throwing. It cannot wait for a read: a program that
  // listens for `error` and nothing else never starts the flow, and node emits
  // this one whether or not anything is reading.
  char *open_error;
} TsReadable;

// The listeners, released at the terminal state rather than when the count
// falls. `rs.on("data", c => rs.destroy())` is a cycle: the stream holds the
// listener, the listener holds the closure, and the closure captured the
// stream, so the count never reaches zero and nothing here collects one. What
// breaks it is that `end`, an error and `destroy` are all points at which
// nothing more can be emitted, so the closures go then and the stream they
// were holding goes with them. `net.Socket` does the same thing at the same
// kind of point, and `examples/leaks/read_stream.ts` is what measures it.
static void readable_release(TsReadable *r) {
  tsi_listeners_free(&r->on_data);
  tsi_listeners_free(&r->on_end);
  tsi_listeners_free(&r->on_error);
  tsi_listeners_free(&r->on_close);
}

void ts_readable_dup(void *p) {
  TsReadable *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("dup of a Readable whose count is already negative", r);
  if (r->kind != TS_OBJ_READABLE)
    rc_fail("dup of a Readable with a corrupt kind, probably already freed", r);
#endif
  r->rc++;
}

void ts_readable_drop(void *p) {
  TsReadable *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("drop of a Readable whose count is already negative", r);
  if (r->kind != TS_OBJ_READABLE)
    rc_fail("drop of a Readable with a corrupt kind, probably already freed", r);
#endif
  if (--r->rc > 0) return;
  // Whatever a stream that never reached a terminal state was still holding.
  // The lists are normally released there rather than here, for the reason
  // `readable_release` gives.
  readable_release(r);
  if (r->inner) ts_stream_drop(r->inner);
  free(r->open_error);
  ts_free(r, (int64_t)sizeof(TsReadable));
}

TS_ELEM_OPS(ts_elem_readable, void, ts_readable_dup, ts_readable_drop);

static void readable_pump(TsReadable *r);


// The end, once and once only: `end` and then `close`, which is node's order
// and what a program waiting for either sees.
static void readable_finish(TsReadable *r) {
  if (r->finished) return;
  r->finished = 1;
  r->flowing = 0;
  tsi_emit0(&r->on_end);
  tsi_emit0(&r->on_close);
  readable_release(r);
}

// One pull: the readable and the promise it is waiting on. Both are the
// caller's to release, which is why they travel together: `tsi_promise_continue`
// takes no reference of its own and hands the context to `drop` whether or not
// the resume ran.
typedef struct {
  TsReadable *r;
  TsPromise *p;
} ReadablePull;

static void readable_pull_drop(void *ctx) {
  ReadablePull *w = ctx;
  ts_promise_drop(w->p);
  ts_readable_drop(w->r);
  free(w);
}

static void readable_chunk(void *ctx) {
  ReadablePull *w = ctx;
  TsReadable *r = w->r;
  TsPromise *p = w->p;
  r->pulling = 0;
  if (ts_promise_settled(p) == 2) {
    // The reason is taken and handed to the listener, which borrows it, and
    // let go here: `ts_promise_take_error` hands over a reference already
    // taken.
    void *err = ts_promise_take_error(p);
    r->flowing = 0;
    if (!r->finished) {
      r->finished = 1;
      tsi_emit1(&r->on_error, err);
      tsi_emit0(&r->on_close);
      readable_release(r);
    }
    if (err) ts_obj_release(err);
    return;
  }
  if (ts_stream_read_done(p)) {
    readable_finish(r);
    return;
  }
  uint64_t bits = ts_promise_take_value(p);
  TsArray *chunk = NULL;
  memcpy(&chunk, &bits, sizeof chunk);
  if (!chunk) {
    readable_finish(r);
    return;
  }
  tsi_emit1(&r->on_data, chunk);
  ts_array_drop(chunk);
  readable_pump(r);
}

// The open failed, reported a turn later so that the listeners a program
// registers after the call are the ones that hear it. `error` and then
// `close`, which is node's order and the same pair a read that fails takes.
static void readable_failed_drop(void *ctx) { ts_readable_drop(ctx); }

static void readable_open_failed(void *ctx) {
  TsReadable *r = ctx;
  if (r->finished) return;
  r->finished = 1;
  r->flowing = 0;
  void *err = tsi_error_new(r->open_error);
  tsi_emit1(&r->on_error, err);
  if (err) ts_obj_release(err);
  tsi_emit0(&r->on_close);
  readable_release(r);
}

static void readable_pump(TsReadable *r) {
  if (!r->flowing || r->pulling || r->finished || !r->inner) return;
  ReadablePull *w = calloc(1, sizeof *w);
  if (!w) return;
  w->p = ts_stream_read(r->inner);
  w->r = r;
  r->pulling = 1;
  ts_readable_dup(r);
  tsi_promise_continue(w->p, readable_chunk, w, readable_pull_drop);
}

// Registering a `data` listener is what starts the flow, which is node's rule
// and the whole difference between this shape and the web one: there, nothing
// is read until a reader asks.
#define TS_READABLE_ON(fn, slot, flows)                                       \
  void fn(TsReadable *r, void *cb, double mode, const TsElemOps *ops) {        \
    (void)ops;                                                                 \
    tsi_listen(&r->slot, cb, (int32_t)mode);                                   \
    if (flows && r->slot) {                                                    \
      r->flowing = 1;                                                          \
      readable_pump(r);                                                        \
    }                                                                          \
  }

TS_READABLE_ON(ts_readable_on_data, on_data, 1)
TS_READABLE_ON(ts_readable_on_end, on_end, 0)
TS_READABLE_ON(ts_readable_on_error, on_error, 0)
TS_READABLE_ON(ts_readable_on_close, on_close, 0)

void ts_readable_pause(TsReadable *r) { r->flowing = 0; }

void ts_readable_resume(TsReadable *r) {
  r->flowing = 1;
  readable_pump(r);
}

// The consumer giving up, which cancels the stream underneath and so gives the
// descriptor back. `close` fires and `end` does not, which is node's shape for
// a stream that was destroyed rather than read to the end.
void ts_readable_destroy(TsReadable *r) {
  if (r->finished) return;
  r->finished = 1;
  r->flowing = 0;
  // The cancel answers a promise, which nothing here awaits: a file source
  // has nothing to wait for and says so, and the reference still has to go
  // back.
  if (r->inner) {
    TsPromise *p = ts_stream_cancel(r->inner);
    if (p) ts_promise_drop(p);
  }
  tsi_emit0(&r->on_close);
  readable_release(r);
}

// What `for await` steps, which is the stream's own pair: the loop and the
// listeners read the same queue, so a chunk arrives in one place or the other
// and never both.
TsPromise *ts_readable_step(TsReadable *r) { return ts_stream_read(r->inner); }
int32_t ts_readable_step_done(TsPromise *p) { return ts_stream_read_done(p); }

// The one this unit exists for: a file, read a chunk at a time, behind node's
// shape. The open is synchronous because node's own is: `createReadStream`
// answers a stream and reports a missing file through it rather than throwing,
// but the descriptor is taken before the first turn either way.
TsReadable *ts_create_read_stream(TsString *path) {
  TsReadable *r = ts_alloc((int64_t)sizeof(TsReadable));
  memset(r, 0, sizeof *r);
  r->rc = 1;
  r->kind = TS_OBJ_READABLE;
  FileSource *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory opening a read stream");
  s->fd = open(tsi_cstr(path), O_RDONLY | O_CLOEXEC);
  s->path = strdup(tsi_cstr(path));
  r->inner = tsi_stream_new_idle(s, &file_source_ops, TS_FS_CHUNK);
  s->stream = r->inner;
  tsi_stream_hold(r->inner, s, file_source_drop);
  if (s->fd < 0) {
    const char *code;
    const char *text;
    tsi_uv_error(errno, &code, &text);
    char msg[4300];
    snprintf(msg, sizeof msg, "%s: %s, open '%s'", code, text, s->path);
    s->done = 1;
    // Both halves hear it: the stream carries the failure for a `for await`
    // or a reader, and the deferred emit carries it for the listeners, which
    // do not exist yet at this point in the call.
    tsi_stream_fail(r->inner, msg);
    r->open_error = strdup(msg);
    ts_readable_dup(r);
    tsi_defer(readable_open_failed, r, readable_failed_drop);
  }
  return r;
}
