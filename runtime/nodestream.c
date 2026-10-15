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
#include "fs.h"
#include "nodestream.h"
#include "poll.h"
#include "pool.h"
#include "rt.h"
#include "stream.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

// What node reads at a time, which is observable: the chunk boundaries are
// what a `data` listener sees, and a file of 200,000 bytes arrives as
// 65536, 65536, 65536, 3392 under node and has to here.
#define TS_FS_CHUNK 65536

// ----------------------------------------------------------- the file source

typedef struct {
  TsWork w;
  struct FileSource *src;
  int64_t got;
  int err;
  // As long as the stream's mark, which is what one read asks for.
  char buf[];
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
  // How much one read asks for, which is node's `highWaterMark` and what
  // the chunk a `data` listener is handed is as long as.
  int64_t chunk;
  char *path;
} FileSource;

static void file_pump(FileSource *s);

// Until the chunk is full or the file ends: a chunk is as long as the mark
// says, and WASI's `pread` hands back at most 64 KiB a call where Linux's
// fills the request.
static void file_read_run(TsWork *w) {
  FileRead *r = (FileRead *)w;
  FileSource *s = r->src;
  int64_t got = 0;
  while (got < s->chunk) {
    ssize_t n = pread(s->fd, r->buf + got, (size_t)(s->chunk - got), (off_t)(s->pos + got));
    if (n > 0) {
      got += n;
      continue;
    }
    if (n == 0) break;
    if (errno == EINTR) continue;
    if (got == 0) r->err = errno;
    break;
  }
  r->got = got;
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
  FileRead *r = calloc(1, sizeof *r + (size_t)s->chunk);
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
  // What one chunk is, which a file decides and `Readable.from` is told. The
  // stream underneath already carries this pair for the promise a read
  // settles with; the listeners are the other consumer of a chunk and need
  // the same one, or a `Readable<string>` releases its chunks as arrays.
  const TsElemOps *chunk_ops;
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
  // Told once, where nothing more will be emitted. A `ChildProcess` is what
  // asks: node emits its `close` where the child has been reaped *and* both of
  // its output streams have closed, and a stream closes once it has handed
  // over everything it held, which is not the turn its descriptor ended on. A
  // chunk the poller pushed is given to a `data` listener from a task, so a
  // source reporting its own EOF put `close` ahead of the last chunk.
  void (*ended)(void *ctx);
  void *ctx;
  // What `stream/promises`'s `finished` answers, and how this one ended for a
  // `finished` that arrives after the fact.
  //
  // Both halves are needed and neither is enough. The promise is made where
  // something asks, so a stream nothing asks about pays nothing; the outcome
  // is recorded whether or not anything asked, because a stream may end before
  // the question and node answers the same either way. `done_error` is held.
  TsPromise *done;
  int32_t done_how;
  void *done_error;
  // A stream over an iterator, which has no web stream under it unless
  // something asks for one: see `FromSource`.
  struct FromSource *from;
} TsReadable;

static void from_free(TsReadable *r);
static void from_listened(TsReadable *r);
static void from_pause(TsReadable *r);
static void from_resume(TsReadable *r);
static void from_destroy(TsReadable *r, void *err, const TsElemOps *ops);
static TsPromise *from_step(TsReadable *r);
static TsStream *from_web(TsReadable *r, int hears);

// How a stream ended, for a `finished` that asks afterwards.
enum { TS_DONE_RUNNING = 0, TS_DONE_ENDED = 1, TS_DONE_FAILED = 2 };

// The listeners, released at the terminal state rather than when the count
// falls. `rs.on("data", c => rs.destroy())` is a cycle: the stream holds the
// listener, the listener holds the closure, and the closure captured the
// stream, so the count never reaches zero and nothing here collects one. What
// breaks it is that `end`, an error and `destroy` are all points at which
// nothing more can be emitted, so the closures go then and the stream they
// were holding goes with them. `net.Socket` does the same thing at the same
// kind of point, and `tests/leaks/read_stream.ts` is what measures it.
static void readable_release(TsReadable *r) {
  tsi_listeners_free(&r->on_data);
  tsi_listeners_free(&r->on_end);
  tsi_listeners_free(&r->on_error);
  tsi_listeners_free(&r->on_close);
}

// The outcome `finished` reports, recorded once and settled where something is
// waiting. `err` is borrowed: a reference is taken where it is kept.
//
// Node rejects a `finished` on a stream destroyed before it ended, with
// `Premature close`, and resolves one on a stream that ran out. Both engines
// agree on that message, which is why it is written here rather than refused.
static void stream_done(TsPromise **slot, int32_t *how, void **kept, int32_t what,
                        void *err) {
  if (*how != TS_DONE_RUNNING) return;
  *how = what;
  if (what == TS_DONE_FAILED && err && tsi_error_ops) {
    tsi_error_ops->dup(err);
    *kept = err;
  }
  if (!*slot) return;
  if (what == TS_DONE_ENDED) {
    tsi_promise_settle_void(*slot);
    return;
  }
  // The promise takes the reference `tsi_promise_reject_owned` expects, which
  // is one of its own rather than the one recorded above.
  if (err && tsi_error_ops) tsi_error_ops->dup(err);
  tsi_promise_reject_owned(*slot, err);
}

// The promise a `finished` answers, made where the question is first asked and
// settled at once for a stream that has already ended.
static TsPromise *stream_finished(TsPromise **slot, int32_t how, void *kept) {
  if (*slot) {
    ts_promise_dup(*slot);
    return *slot;
  }
  TsPromise *p = tsi_promise_for_void();
  if (how == TS_DONE_RUNNING) {
    ts_promise_dup(p);
    *slot = p;
    return p;
  }
  if (how == TS_DONE_ENDED) {
    tsi_promise_settle_void(p);
  } else {
    if (kept && tsi_error_ops) tsi_error_ops->dup(kept);
    tsi_promise_reject_owned(p, kept);
  }
  return p;
}

// The end, once, whichever of the terminal states it came from.
static void readable_ended(TsReadable *r) {
  void (*tell)(void *) = r->ended;
  if (!tell) return;
  r->ended = NULL;
  tell(r->ctx);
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
  if (r->from) from_free(r);
  if (r->inner) ts_stream_drop(r->inner);
  // A stream let go before it reached one of those is still an end as far as
  // whoever was waiting for one is concerned, and the descriptor has gone back
  // by now: the stream's own release is what closed it.
  readable_ended(r);
  // A stream let go before it reached a terminal state never will, so a
  // `finished` on it is the same premature close a `destroy` is: the promise
  // would otherwise stay pending with nothing left to settle it.
  {
    void *err = tsi_error_new("Premature close");
    stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, err);
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
  }
  if (r->done) ts_promise_drop(r->done);
  if (r->done_error && tsi_error_ops) tsi_error_ops->drop(r->done_error);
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
  stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_ENDED, NULL);
  tsi_emit0(&r->on_end);
  tsi_emit0(&r->on_close);
  readable_release(r);
  readable_ended(r);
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
  // `tsi_promise_state` and not `ts_promise_settled`: the second answers
  // whether it settled and never which way, so this compared 1 against 2 and
  // was never true. A read that failed part way emitted `end` rather than
  // `error`, which is a stream that stopped short reading as one that ran out.
  if (tsi_promise_state(p) == 2) {
    // The reason is taken and handed to the listener, which borrows it, and
    // let go here: `ts_promise_take_error` hands over a reference already
    // taken.
    void *err = ts_promise_take_error(p);
    r->flowing = 0;
    if (!r->finished) {
      r->finished = 1;
      stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, err);
      tsi_emit1(&r->on_error, err);
      tsi_emit0(&r->on_close);
      readable_release(r);
      readable_ended(r);
    }
    // `ts_obj_release` alone would be the count and nothing else: an `Error`
    // is a layout the compiler emitted and only its own drop releases the
    // message string and gives the block back. Every one of these leaked a
    // hundred and forty-four bytes per failure.
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
    return;
  }
  if (ts_stream_read_done(p)) {
    readable_finish(r);
    return;
  }
  uint64_t bits = ts_promise_take_value(p);
  void *chunk = NULL;
  memcpy(&chunk, &bits, sizeof chunk);
  if (!chunk) {
    readable_finish(r);
    return;
  }
  tsi_emit1(&r->on_data, chunk);
  r->chunk_ops->drop(chunk);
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
  stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, err);
  tsi_emit1(&r->on_error, err);
  if (err && tsi_error_ops) tsi_error_ops->drop(err);
  tsi_emit0(&r->on_close);
  readable_release(r);
  readable_ended(r);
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
    if (flows && r->from) {                                                    \
      if ((int32_t)mode != TS_LISTEN_OFF) from_listened(r);                    \
    } else if (flows && r->slot) {                                             \
      r->flowing = 1;                                                          \
      readable_pump(r);                                                        \
    }                                                                          \
  }

TS_READABLE_ON(ts_readable_on_data, on_data, 1)
TS_READABLE_ON(ts_readable_on_end, on_end, 0)
TS_READABLE_ON(ts_readable_on_error, on_error, 0)
TS_READABLE_ON(ts_readable_on_close, on_close, 0)

void ts_readable_pause(TsReadable *r) {
  if (r->from) {
    from_pause(r);
    return;
  }
  r->flowing = 0;
}

void ts_readable_resume(TsReadable *r) {
  if (r->from) {
    from_resume(r);
    return;
  }
  r->flowing = 1;
  readable_pump(r);
}

// A stream destroyed with an error, and the error, each held until the two
// events have gone out.
//
// Node emits them once the descriptor has been closed, and closing one is a
// trip to the pool: they arrive a turn of the loop after the one `destroy` was
// called in, behind everything that turn queued, an immediate included.
typedef struct {
  TsWork work;
  void *stream;
  void *err;
  TsPromise *turn;
  int trips;
} Destroyed;

static void destroyed_trip(TsWork *w) { (void)w; }

// Back from the pool: out again for the second trip, and after that the
// events go, in a turn of their own.
static void destroyed_back(TsWork *w) {
  Destroyed *d = (Destroyed *)(void *)w;
  if (--d->trips > 0 && tsi_loop_submit(&d->work)) return;
  tsi_promise_settle_void(d->turn);
}

// Two trips to the pool and not a timer. Node's order here is not a matter of
// time: the descriptor is opened and then closed there, so the events are two
// polls away, with the check phase between them, and an immediate queued
// beside the `destroy` runs first however long anything took. A timer of
// nothing was that only while the timer had not come due, and a busy machine
// put `close` ahead of the immediate.
static void destroyed_later(void *stream, void *err, void (*emit)(void *),
                            void (*drop)(void *)) {
  Destroyed *d = calloc(1, sizeof *d);
  if (!d) trap("out of memory destroying a stream");
  d->stream = stream;
  if (err && tsi_error_ops) tsi_error_ops->dup(err);
  d->err = err;
  d->turn = ts_promise_new_of(NULL);
  tsi_promise_continue(d->turn, emit, d, drop);
  d->work.run = destroyed_trip;
  d->work.done = destroyed_back;
  d->trips = 2;
  if (!tsi_loop_submit(&d->work)) tsi_promise_settle_void(d->turn);
}

static void readable_destroyed_drop(void *ctx) {
  Destroyed *d = ctx;
  if (d->err && tsi_error_ops) tsi_error_ops->drop(d->err);
  ts_promise_drop(d->turn);
  ts_readable_drop(d->stream);
  free(d);
}

static void readable_destroyed(void *ctx) {
  Destroyed *d = ctx;
  TsReadable *r = d->stream;
  tsi_emit1(&r->on_error, d->err);
  tsi_emit0(&r->on_close);
  readable_release(r);
  readable_ended(r);
}

// The consumer giving up, which cancels the stream underneath and so gives the
// descriptor back. `close` fires and `end` does not, which is node's shape for
// a stream that was destroyed rather than read to the end.
//
// `err` is `destroy(error)`'s, borrowed, and absent for a plain `destroy()`.
// With one the stream has failed rather than been abandoned: a read that is
// waiting rejects with it where a cancel would have ended it, `finished`
// answers it, and `error` goes out ahead of `close`, both a turn of the loop
// later: see `Destroyed`.
void ts_readable_destroy(TsReadable *r, void *err) {
  if (r->from) {
    if (err && tsi_error_ops) tsi_error_ops->dup(err);
    from_destroy(r, err, err ? tsi_error_ops : NULL);
    return;
  }
  if (r->finished) return;
  r->finished = 1;
  r->flowing = 0;
  if (err) {
    stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, err);
    if (r->inner) {
      if (tsi_error_ops) tsi_error_ops->dup(err);
      tsi_stream_abort(r->inner, err, tsi_error_ops);
    }
    ts_readable_dup(r);
    destroyed_later(r, err, readable_destroyed, readable_destroyed_drop);
    return;
  }
  // A stream destroyed before it ran out rejects a `finished` rather than
  // resolving it, with the message both engines write.
  {
    void *early = tsi_error_new("Premature close");
    stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, early);
    if (early && tsi_error_ops) tsi_error_ops->drop(early);
  }
  // The cancel answers a promise, which nothing here awaits: a file source
  // has nothing to wait for and says so, and the reference still has to go
  // back.
  if (r->inner) {
    TsPromise *p = ts_stream_cancel(r->inner);
    if (p) ts_promise_drop(p);
  }
  tsi_emit0(&r->on_close);
  readable_release(r);
  readable_ended(r);
}

// What `for await` steps, which is the stream's own pair: the loop and the
// listeners read the same queue, so a chunk arrives in one place or the other
// and never both.
TsPromise *ts_readable_step(TsReadable *r) {
  return r->from ? from_step(r) : ts_stream_read(r->inner);
}
int32_t ts_readable_step_done(TsPromise *p) { return ts_stream_read_done(p); }

// The same for node's: `stream.Readable` is an `AsyncIterable` too.
static TsPromise *readable_step(void *r) { return ts_readable_step(r); }

void *ts_readable_values(TsReadable *r) {
  ts_readable_dup(r);
  return tsi_agen_over(readable_step, r, ts_readable_drop, r->chunk_ops);
}

// A descriptor behind node's shape, reading from wherever it is. The two
// constructors differ in nothing else: one opens the file and the other is
// handed a descriptor a `FileHandle` was holding.
// A handle whose descriptor has already gone, which is what a second stream
// over one is. Node's own words, and its `RangeError`.
[[noreturn]] static void fh_descriptor_gone(void) {
  tsi_throw_named("RangeError",
                  "The value of \"fd\" is out of range. It must be >= 0 && <= "
                  "2147483647. Received -1");
}

// An empty one, for the two that build a `Readable` over different sources.
static TsReadable *readable_new(const TsElemOps *chunk_ops) {
  TsReadable *r = ts_alloc((int64_t)sizeof(TsReadable));
  memset(r, 0, sizeof *r);
  r->rc = 1;
  r->kind = TS_OBJ_READABLE;
  r->chunk_ops = chunk_ops;
  return r;
}

static TsReadable *readable_over(int fd, int64_t at, const char *path,
                                 FileSource **out) {
  TsReadable *r = readable_new(&ts_elem_array);
  FileSource *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory opening a read stream");
  s->fd = fd;
  s->pos = at;
  s->chunk = TS_FS_CHUNK;
  s->path = path ? strdup(path) : NULL;
  r->inner = tsi_stream_new_idle(s, &file_source_ops, TS_FS_CHUNK);
  s->stream = r->inner;
  tsi_stream_hold(r->inner, s, file_source_drop);
  *out = s;
  return r;
}

// The one this unit exists for: a file, read a chunk at a time, behind node's
// shape. The open is synchronous because node's own is: `createReadStream`
// answers a stream and reports a missing file through it rather than throwing,
// but the descriptor is taken before the first turn either way.
// `mark` is `highWaterMark`, a NaN where the program wrote none: how much one
// read asks for and how much the stream holds before it stops asking. It is
// held to what node's `getHighWaterMark` takes, a whole number that is not
// negative, and refused in node's words otherwise.
TsReadable *ts_create_read_stream(TsString *path, double mark) {
  if (!isnan(mark) && !(mark >= 0 && isfinite(mark) && mark == trunc(mark))) {
    char why[128];
    snprintf(why, sizeof why, "The property 'options.highWaterMark' is invalid. Received %g", mark);
    tsi_throw_coded("TypeError", "ERR_INVALID_ARG_VALUE", why);
  }
  const char *name = tsi_cstr(path);
  int fd = open(name, O_RDONLY | O_CLOEXEC);
  int why = errno;
  FileSource *s = NULL;
  TsReadable *r = readable_over(fd, 0, name, &s);
  if (!isnan(mark)) {
    s->chunk = mark >= 1 ? (int64_t)mark : 1;
    tsi_stream_set_mark(r->inner, s->chunk);
  }
  if (fd < 0) {
    const char *code;
    const char *text;
    tsi_uv_error(why, &code, &text);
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

// The same over the descriptor a `FileHandle` was holding, which is **taken**
// rather than borrowed: `fs.h` says why, and node's own answer is what settles
// it. Reading starts where the handle is rather than at the beginning, so a
// `fh.read` before this one moves what the stream sees, which is node's answer
// too.
TsReadable *ts_fh_create_read_stream(TsFileHandle *h) {
  int fd = tsi_fh_take(h);
  if (fd < 0) fh_descriptor_gone();
  // Parenthesised so that wasi-libc's macro over `lseek`, a GNU statement
  // expression, is not expanded under `-Wpedantic`; the call is the same.
  off_t at = (lseek)(fd, 0, SEEK_CUR);
  FileSource *s = NULL;
  return readable_over(fd, at > 0 ? (int64_t)at : 0, NULL, &s);
}

// `Readable.from(xs)`, which is node's shape over an array that is already in
// memory. There is nothing to pace against: every chunk exists before the
// stream does, so they are pushed and the stream closed, and what a consumer
// sees is what node's iterator hands it one at a time.
//
// The chunk operations are the array's own, which is what makes this the same
// helper for a stream of buffers and one of strings. Every element is a
// pointer, which the lowering is what refuses anything else for: a listener is
// reached through `tsi_emit1`, whose argument travels in the register a
// pointer does and not the one a double does.
TsReadable *ts_readable_from(TsArray *items) {
  TsReadable *r =
      readable_new(items && items->eops ? items->eops : &ts_elem_array);
  r->inner = tsi_stream_new_of(NULL, NULL, 1, r->chunk_ops);
  if (items) {
    for (int64_t i = 0; i < items->len; i++) {
      void *v = NULL;
      memcpy(&v, items->data + i * items->elem_size, sizeof v);
      if (!v) continue;
      r->chunk_ops->dup(v);
      tsi_stream_push_value(r->inner, v, 1);
    }
  }
  tsi_stream_close(r->inner);
  return r;
}

// ------------------------------------------------- a stream over an iterator
//
// `Readable.from(gen())`, where what is read is a generator or an async
// generator rather than an array. The array above is pushed whole because its
// elements exist before the stream does. A generator's do not, and running its
// body is something a program can see, so *when* each step runs is the
// observable part: node asks an iterator for a value from inside `read`, which
// puts an async generator a step ahead of a `for await` and a sync one level
// with it, and under a `data` listener the other way round.
//
// The web stream's appetite cannot say that, being one rule for every
// consumer, so this is node's own state machine for the one stream it is
// needed for: `lib/internal/streams/readable.js` cut down to what an
// object-mode stream with a mark of one can reach, and `from.js` over it. The
// names are node's so the two read side by side, and each tick here is a
// `process.nextTick` there.
//
// A web stream is made only where something asks for one, `Readable.toWeb` or
// a `pipe`, and is fed the way node's own adapter feeds one: by listening.
typedef struct FromChunk {
  void *value;
  struct FromChunk *next;
} FromChunk;

// node's `flowing`, which is three answers and not two: nothing has said,
// flowing, and paused. A `data` listener starts the flow only from the first.
enum { FROM_FLOW_UNSET = 0, FROM_FLOWING = 1, FROM_PAUSED = 2 };

// How the stream ended as `for await` is told it, which is `finished`'s rule:
// the first of `end`, `error` and `close` decides.
enum { FROM_ITER_OPEN = 0, FROM_ITER_ENDED = 1, FROM_ITER_FAILED = 2 };

typedef struct FromSource {
  // A `TsGen` or a `TsAsyncGen`, held.
  void *iter;
  int32_t is_async;
  // `from.js`'s own `reading`: one pull loop at a time.
  int32_t pulling;
  // The generator's body is on the stack, so it cannot be resumed to close it.
  int32_t in_body;
  // An async generator's step has not settled yet, and whether a `destroy` is
  // waiting for it: node's `return()` queues behind a `next()` in flight, so
  // nothing of the close is seen until the generator reaches its next `yield`.
  int32_t stepping;
  int32_t destroy_waits;
  FromChunk *head, *tail;
  int32_t length;
  int32_t ended, end_emitted;
  int32_t reading, sync;
  int32_t need_readable, emitted_readable;
  int32_t reading_more, resume_scheduled;
  int32_t flow;
  int32_t destroyed, close_emitted, error_emitted;
  // What it failed with, held, which is whatever the generator threw.
  void *error;
  const TsElemOps *error_ops;
  // The `for await` consumer: whether one has started, the step it is parked
  // on, and how the stream ended as it will be told.
  int32_t iterating;
  int32_t waking;
  TsPromise *waiting;
  int32_t iter_state;
  void *iter_error;
  const TsElemOps *iter_error_ops;
  // The web stream fed by listening, borrowed: it holds this readable for as
  // long as it exists and clears the pointer as it goes. `web_hears` is that
  // whoever asked for it listens for `error` too, which `Readable.toWeb` and a
  // `pipeline` do and a bare `pipe` does not.
  TsStream *web;
  int32_t web_hears;
} FromSource;

static void *from_read(TsReadable *r, int take);
static void from_flow(TsReadable *r);
static void from_wake(TsReadable *r);

static void from_tick(TsReadable *r, void (*run)(void *)) {
  ts_readable_dup(r);
  tsi_defer_tick(run, r, readable_failed_drop);
}

static void from_chunk_drop(const TsReadable *r, void *chunk) {
  if (chunk && r->chunk_ops->drop) r->chunk_ops->drop(chunk);
}

static void from_reason_drop(void **value, const TsElemOps **ops) {
  if (*value && *ops && (*ops)->drop) (*ops)->drop(*value);
  *value = NULL;
  *ops = NULL;
}

// What a guarded call left behind, taken out of the two thread-locals.
static void *from_thrown(const TsElemOps **ops) {
  void *thrown = tsi_exc;
  *ops = tsi_exc_ops;
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  return thrown;
}

static void from_chunks_free(TsReadable *r) {
  FromSource *s = r->from;
  while (s->head) {
    FromChunk *c = s->head;
    s->head = c->next;
    from_chunk_drop(r, c->value);
    free(c);
  }
  s->tail = NULL;
  s->length = 0;
}

static void from_free(TsReadable *r) {
  FromSource *s = r->from;
  from_chunks_free(r);
  if (s->is_async) ts_agen_drop(s->iter);
  else ts_gen_drop(s->iter);
  if (s->waiting) ts_promise_drop(s->waiting);
  from_reason_drop(&s->error, &s->error_ops);
  from_reason_drop(&s->iter_error, &s->iter_error_ops);
  free(s);
  r->from = NULL;
}

static int from_data_listening(const TsReadable *r) {
  return tsi_listening(r->on_data) || r->from->web;
}

// One chunk to whoever is listening, borrowed.
static void from_emit_data(TsReadable *r, void *chunk) {
  tsi_emit1(&r->on_data, chunk);
  TsStream *web = r->from->web;
  if (web) {
    if (r->chunk_ops->dup) r->chunk_ops->dup(chunk);
    tsi_stream_push_value(web, chunk, 1);
  }
}

// `finished`'s callback as the async iterator wraps it: the first outcome is
// the one a `for await` ends on. `err` is borrowed.
static void from_settled(TsReadable *r, int32_t how, void *err, const TsElemOps *ops) {
  FromSource *s = r->from;
  if (s->iter_state != FROM_ITER_OPEN) return;
  s->iter_state = how;
  if (how == FROM_ITER_FAILED) {
    if (err && ops && ops->dup) ops->dup(err);
    s->iter_error = err;
    s->iter_error_ops = ops;
  }
  from_wake(r);
}

static void from_readable_tick(void *ctx) {
  TsReadable *r = ctx;
  FromSource *s = r->from;
  if (!s->destroyed && !s->error && (s->length || s->ended)) {
    from_wake(r);
    s->emitted_readable = 0;
  }
  s->need_readable = s->flow != FROM_FLOWING && !s->ended && s->length <= 1;
  from_flow(r);
}

static void from_emit_readable(TsReadable *r) {
  FromSource *s = r->from;
  s->need_readable = 0;
  if (s->emitted_readable) return;
  s->emitted_readable = 1;
  from_tick(r, from_readable_tick);
}

static void from_read_more_tick(void *ctx) {
  TsReadable *r = ctx;
  FromSource *s = r->from;
  while (!s->reading && !s->ended
         && (s->length < 1 || (s->flow == FROM_FLOWING && s->length == 0))) {
    int32_t before = s->length;
    from_read(r, 0);
    if (before == s->length) break;
  }
  s->reading_more = 0;
}

static void from_maybe_read_more(TsReadable *r) {
  FromSource *s = r->from;
  if (s->reading_more) return;
  s->reading_more = 1;
  from_tick(r, from_read_more_tick);
}

static void from_close_tick(void *ctx) {
  TsReadable *r = ctx;
  FromSource *s = r->from;
  if (s->close_emitted) return;
  if (s->error && !s->error_emitted) {
    s->error_emitted = 1;
    void *err = tsi_error_of(s->error, s->error_ops);
    stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, err);
    // An `error` nothing is listening for is thrown, which is the rule every
    // emitter of node's follows. A `for await` and a web stream both listen.
    int heard = tsi_listening(r->on_error) || s->iterating || s->web_hears;
    if (tsi_listening(r->on_error)) {
      if (!err)
        trap("a stream failed with a value that is not an Error, which a listener cannot be handed");
      tsi_emit1(&r->on_error, err);
    }
    if (s->web) {
      if (s->error_ops && s->error_ops->dup) s->error_ops->dup(s->error);
      tsi_stream_fail_with(s->web, s->error, s->error_ops);
    }
    from_settled(r, FROM_ITER_FAILED, s->error, s->error_ops);
    if (!heard) {
      if (s->error_ops && s->error_ops->dup) s->error_ops->dup(s->error);
      tsi_uncaught(s->error, s->error_ops, 0);
    }
  }
  s->close_emitted = 1;
  if (!s->end_emitted && !s->error) {
    void *early = tsi_error_new("Premature close");
    stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, early);
    if (s->web) tsi_stream_fail(s->web, "Premature close");
    from_settled(r, FROM_ITER_FAILED, early, tsi_error_ops);
    if (early && tsi_error_ops) tsi_error_ops->drop(early);
  }
  r->finished = 1;
  tsi_emit0(&r->on_close);
  readable_release(r);
  readable_ended(r);
}

// `destroy`'s callback, a tick after the iterator was closed, and the close a
// tick after that.
static void from_destroyed_tick(void *ctx) { from_tick(ctx, from_close_tick); }
static void from_destroyed(void *ctx) { from_tick(ctx, from_destroyed_tick); }

static void from_gen_close(void *ctx) { ts_gen_close(ctx); }

// The stream is over, whatever it was doing. `err` is handed over.
//
// The iterator is told, which for a generator stopped at a `yield` is
// `return()`: the body resumes there and runs each `finally` on its way out.
// An async generator has no such entry here, so one is let go when the stream
// is, exactly as a `break` out of a `for await` over one leaves it.
//
// What is queued stays readable until `close`, which is node's order: a `data`
// listener that destroys the stream is still handed the chunk read ahead of it.
static void from_destroy(TsReadable *r, void *err, const TsElemOps *ops) {
  FromSource *s = r->from;
  if (s->destroyed) {
    from_reason_drop(&err, &ops);
    return;
  }
  if (err && !s->error) {
    s->error = err;
    s->error_ops = ops;
  } else {
    from_reason_drop(&err, &ops);
  }
  s->destroyed = 1;
  ts_readable_dup(r);
  if (s->in_body) {
    // Node's own answer for a generator closed from inside itself, which
    // becomes the stream's error where it had none.
    if (!s->error) {
      s->error = tsi_error_named("TypeError", "Generator is already running");
      s->error_ops = tsi_error_ops;
    }
  } else if (!s->is_async && tsi_guarded(from_gen_close, s->iter)) {
    const TsElemOps *thrown_ops = NULL;
    void *thrown = from_thrown(&thrown_ops);
    if (s->error) {
      from_reason_drop(&thrown, &thrown_ops);
    } else {
      s->error = thrown;
      s->error_ops = thrown_ops;
    }
  }
  if (s->stepping) {
    s->destroy_waits = 1;
    ts_readable_drop(r);
    return;
  }
  tsi_defer(from_destroyed, r, readable_failed_drop);
}

static void from_end_tick(void *ctx) {
  TsReadable *r = ctx;
  FromSource *s = r->from;
  if (s->error || s->close_emitted || s->end_emitted || s->length) return;
  s->end_emitted = 1;
  stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_ENDED, NULL);
  tsi_emit0(&r->on_end);
  if (s->web) tsi_stream_close(s->web);
  from_settled(r, FROM_ITER_ENDED, NULL, NULL);
  from_destroy(r, NULL, NULL);
}

static void from_end_readable(TsReadable *r) {
  FromSource *s = r->from;
  if (s->end_emitted) return;
  s->ended = 1;
  from_tick(r, from_end_tick);
}

// What `push(chunk)` answers: whether the iterator may be asked again at once.
// The chunk is handed over.
static int from_push(TsReadable *r, void *chunk) {
  FromSource *s = r->from;
  if (s->ended || s->destroyed || s->error) {
    from_chunk_drop(r, chunk);
    return 0;
  }
  s->reading = 0;
  if (s->flow == FROM_FLOWING && !s->sync && s->length == 0 && from_data_listening(r)) {
    from_emit_data(r, chunk);
    from_chunk_drop(r, chunk);
  } else {
    FromChunk *c = calloc(1, sizeof *c);
    if (!c) trap("out of memory reading an iterator into a stream");
    c->value = chunk;
    if (s->tail) s->tail->next = c;
    else s->head = c;
    s->tail = c;
    s->length++;
    if (s->need_readable) from_emit_readable(r);
  }
  from_maybe_read_more(r);
  return !s->ended && s->length == 0;
}

// `push(null)`: the iterator ran out.
static void from_push_end(TsReadable *r) {
  FromSource *s = r->from;
  s->reading = 0;
  if (s->ended) return;
  s->ended = 1;
  if (s->sync) {
    from_emit_readable(r);
    return;
  }
  s->need_readable = 0;
  s->emitted_readable = 1;
  from_readable_tick(r);
}

typedef struct {
  TsGen *g;
  int32_t yielded;
} FromNext;

static void from_gen_next(void *ctx) {
  FromNext *n = ctx;
  n->yielded = ts_gen_next(n->g);
}

// A generator is asked until the stream has one chunk it has not handed on,
// which with a mark of one is once per `read`.
static void from_pull_sync(TsReadable *r) {
  FromSource *s = r->from;
  for (;;) {
    FromNext n = {s->iter, 0};
    s->in_body = 1;
    int threw = tsi_guarded(from_gen_next, &n);
    s->in_body = 0;
    if (threw) {
      const TsElemOps *ops = NULL;
      void *thrown = from_thrown(&ops);
      from_destroy(r, thrown, ops);
      return;
    }
    if (!n.yielded) {
      from_push_end(r);
      return;
    }
    uint64_t bits = ts_gen_value(s->iter);
    void *chunk = NULL;
    memcpy(&chunk, &bits, sizeof chunk);
    if (!chunk || from_push(r, chunk)) continue;
    s->pulling = 0;
    return;
  }
}

typedef struct {
  TsReadable *r;
  TsPromise *p;
} FromStep;

static void from_step_drop(void *ctx) {
  FromStep *w = ctx;
  ts_promise_drop(w->p);
  ts_readable_drop(w->r);
  free(w);
}

static void from_stepped(void *ctx);

typedef struct {
  TsAsyncGen *g;
  TsPromise *p;
} FromAsk;

static void from_agen_step(void *ctx) {
  FromAsk *a = ctx;
  a->p = ts_agen_step(a->g);
}

// An async generator is asked for one step, which runs its body as far as the
// first thing it waits for before this returns: node's `iterator.next()` does
// the same from inside `read`, and that is what puts the generator a step
// ahead of the loop reading it.
static void from_pull_async(TsReadable *r) {
  FromSource *s = r->from;
  FromAsk ask = {s->iter, NULL};
  if (tsi_guarded(from_agen_step, &ask)) {
    const TsElemOps *ops = NULL;
    void *thrown = from_thrown(&ops);
    from_destroy(r, thrown, ops);
    return;
  }
  FromStep *w = calloc(1, sizeof *w);
  if (!w) trap("out of memory reading an iterator into a stream");
  w->r = r;
  ts_readable_dup(r);
  w->p = ask.p;
  s->stepping = 1;
  tsi_promise_continue(w->p, from_stepped, w, from_step_drop);
}

static void from_stepped(void *ctx) {
  FromStep *w = ctx;
  TsReadable *r = w->r;
  FromSource *s = r->from;
  s->stepping = 0;
  if (s->destroy_waits) {
    // Whatever the step produced has nowhere to go, and the close that was
    // waiting for it carries on.
    s->destroy_waits = 0;
    s->pulling = 0;
    ts_readable_dup(r);
    tsi_defer(from_destroyed, r, readable_failed_drop);
    return;
  }
  if (tsi_promise_state(w->p) == 2) {
    const TsElemOps *ops = NULL;
    void *thrown = tsi_promise_take_rejection(w->p, &ops);
    from_destroy(r, thrown, ops);
    return;
  }
  if (ts_agen_step_done(w->p)) {
    from_push_end(r);
    return;
  }
  uint64_t bits = ts_promise_take_value(w->p);
  void *chunk = NULL;
  memcpy(&chunk, &bits, sizeof chunk);
  if (!chunk || from_push(r, chunk)) from_pull_async(r);
  else s->pulling = 0;
}

// `from.js`'s `_read`.
static void from_pull(TsReadable *r) {
  FromSource *s = r->from;
  if (s->pulling) return;
  s->pulling = 1;
  if (s->is_async) from_pull_async(r);
  else from_pull_sync(r);
}

static int from_how_much(const FromSource *s, int take) {
  return take && !(s->length == 0 && s->ended);
}

// `read()` where `take` is set and `read(0)` where it is not. The chunk is
// handed over.
static void *from_read(TsReadable *r, int take) {
  FromSource *s = r->from;
  if (take) s->emitted_readable = 0;
  if (!take && s->need_readable && (s->length >= 1 || s->ended)) {
    if (s->length == 0 && s->ended) from_end_readable(r);
    else from_emit_readable(r);
    return NULL;
  }
  int n = from_how_much(s, take);
  if (n == 0 && s->ended) {
    if (s->length == 0) from_end_readable(r);
    return NULL;
  }
  int wanted = s->need_readable || s->length == 0 || s->length - n < 1;
  if (wanted && !s->ended && !s->reading && !s->destroyed && !s->error) {
    s->reading = 1;
    s->sync = 1;
    if (s->length == 0) s->need_readable = 1;
    from_pull(r);
    s->sync = 0;
    if (!s->reading) n = from_how_much(s, take);
  }
  void *chunk = NULL;
  if (n > 0 && s->head) {
    FromChunk *c = s->head;
    s->head = c->next;
    if (!s->head) s->tail = NULL;
    s->length--;
    chunk = c->value;
    free(c);
  }
  if (!chunk && s->length <= 1) s->need_readable = 1;
  if (s->length == 0) {
    if (!s->ended) s->need_readable = 1;
    else if (take) from_end_readable(r);
  }
  if (chunk && !s->error_emitted && !s->close_emitted) from_emit_data(r, chunk);
  return chunk;
}

static void from_flow(TsReadable *r) {
  FromSource *s = r->from;
  while (s->flow == FROM_FLOWING) {
    void *chunk = from_read(r, 1);
    if (!chunk) return;
    from_chunk_drop(r, chunk);
  }
}

static void from_resume_tick(void *ctx) {
  TsReadable *r = ctx;
  FromSource *s = r->from;
  if (!s->reading) from_read(r, 0);
  s->resume_scheduled = 0;
  from_flow(r);
  if (s->flow == FROM_FLOWING && !s->reading) from_read(r, 0);
}

static void from_resume(TsReadable *r) {
  FromSource *s = r->from;
  if (s->flow == FROM_FLOWING || s->destroyed) return;
  // A stream something is iterating does not flow, and is still read once.
  s->flow = s->iterating ? FROM_PAUSED : FROM_FLOWING;
  if (s->resume_scheduled) return;
  s->resume_scheduled = 1;
  from_tick(r, from_resume_tick);
}

static void from_pause(TsReadable *r) { r->from->flow = FROM_PAUSED; }

// A `data` listener starts the flow unless the stream was paused by name.
static void from_listened(TsReadable *r) {
  if (r->from->flow != FROM_PAUSED) from_resume(r);
}

typedef struct {
  TsReadable *r;
  void *chunk;
} FromTake;

static void from_take(void *ctx) {
  FromTake *t = ctx;
  t->chunk = from_read(t->r, 1);
}

// One turn of the loop node's async iterator runs: a chunk where there is one,
// the outcome where the stream is over, and otherwise the step stays parked
// for the next `readable`.
static void from_step_try(TsReadable *r) {
  FromSource *s = r->from;
  if (!s->waiting) return;
  FromTake take = {r, NULL};
  // A read hands the chunk to any `data` listener as well, and one that throws
  // ends the loop with what it threw, the stream destroyed on the way out.
  if (!s->destroyed && tsi_guarded(from_take, &take)) {
    const TsElemOps *ops = NULL;
    void *thrown = from_thrown(&ops);
    TsPromise *failed = s->waiting;
    s->waiting = NULL;
    from_destroy(r, NULL, NULL);
    if (failed) {
      tsi_promise_reject_with(failed, thrown, ops);
      ts_promise_drop(failed);
    } else {
      from_reason_drop(&thrown, &ops);
    }
    return;
  }
  void *chunk = take.chunk;
  TsPromise *p = s->waiting;
  if (!p) {
    from_chunk_drop(r, chunk);
    return;
  }
  if (chunk) {
    tsi_promise_settle_ptr(p, chunk);
  } else if (s->iter_state == FROM_ITER_FAILED) {
    if (s->iter_error && s->iter_error_ops && s->iter_error_ops->dup)
      s->iter_error_ops->dup(s->iter_error);
    tsi_promise_reject_with(p, s->iter_error, s->iter_error_ops);
  } else if (s->iter_state == FROM_ITER_ENDED) {
    tsi_promise_end(p);
  } else {
    return;
  }
  s->waiting = NULL;
  ts_promise_drop(p);
}

static void from_woken(void *ctx) {
  TsReadable *r = ctx;
  r->from->waking = 0;
  from_step_try(r);
}

// The parked step is retried a turn later, which is the promise node's
// iterator awaits being resolved by its `readable` listener.
static void from_wake(TsReadable *r) {
  FromSource *s = r->from;
  if (!s->waiting || s->waking) return;
  s->waking = 1;
  ts_readable_dup(r);
  tsi_defer(from_woken, r, readable_failed_drop);
}

static void from_read0_tick(void *ctx) { from_read(ctx, 0); }

static TsPromise *from_step(TsReadable *r) {
  FromSource *s = r->from;
  TsPromise *p = tsi_promise_for(r->chunk_ops);
  // One consumer steps a stream at a time, which is all a `for await` is.
  if (s->waiting) {
    tsi_promise_end(p);
    return p;
  }
  ts_readable_dup(r);
  if (!s->iterating) {
    s->iterating = 1;
    if (!s->end_emitted) {
      s->need_readable = 1;
      s->flow = FROM_PAUSED;
      s->emitted_readable = 0;
      if (s->length) from_emit_readable(r);
      else if (!s->reading) from_tick(r, from_read0_tick);
    }
  }
  ts_promise_dup(p);
  s->waiting = p;
  from_step_try(r);
  ts_readable_drop(r);
  return p;
}

// A `for await` left before the stream ran out, by a `break` or by a throw,
// which destroys it: that is what gives a generator its `return()`. One that
// ran to the end has been destroyed already and this finds nothing to do.
void ts_readable_abandon(TsReadable *r) {
  if (r && r->from) from_destroy(r, NULL, NULL);
}

static void from_web_want(void *source, int on) {
  if (on) from_resume(source);
  else from_pause(source);
}

static TsPromise *from_web_cancel(void *source) {
  from_destroy(source, NULL, NULL);
  return NULL;
}

static const TsStreamSource from_web_ops = {from_web_want, from_web_cancel};

static void from_web_release(void *holder) {
  TsReadable *r = holder;
  if (r->from) r->from->web = NULL;
  ts_readable_drop(r);
}

// The web stream over this one, with a reference of its own. Node's adapter
// pauses the stream and listens for `data`, resuming when the web side asks
// for more and pausing again when it is full, and this is that.
static TsStream *from_web(TsReadable *r, int hears) {
  FromSource *s = r->from;
  if (hears) s->web_hears = 1;
  if (s->web) {
    ts_stream_dup(s->web);
    return s->web;
  }
  TsStream *web = tsi_stream_new_of(r, &from_web_ops, 1, r->chunk_ops);
  ts_readable_dup(r);
  tsi_stream_hold(web, r, from_web_release);
  s->web = web;
  if (s->error_emitted) {
    if (s->error_ops && s->error_ops->dup) s->error_ops->dup(s->error);
    tsi_stream_fail_with(web, s->error, s->error_ops);
  } else if (s->end_emitted) {
    tsi_stream_close(web);
  } else if (s->close_emitted) {
    tsi_stream_fail(web, "Premature close");
  } else {
    s->flow = FROM_PAUSED;
  }
  return web;
}

static TsReadable *readable_over_iterator(void *iter, int is_async,
                                          const TsElemOps *chunk_ops) {
  TsReadable *r = readable_new(chunk_ops ? chunk_ops : &ts_elem_array);
  FromSource *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory reading an iterator into a stream");
  s->iter = iter;
  s->is_async = is_async;
  r->from = s;
  return r;
}

TsReadable *ts_readable_from_gen(TsGen *g) {
  ts_gen_dup(g);
  return readable_over_iterator(g, 0, ts_gen_value_ops(g));
}

TsReadable *ts_readable_from_agen(TsAsyncGen *g) {
  ts_agen_dup(g);
  return readable_over_iterator(g, 1, tsi_agen_value_ops(g));
}

// `Readable.toWeb(rs)`, which is the stream that was underneath all along.
//
// Not a second object wrapping the first: the queue, the appetite reaching the
// source and the cancel are one mechanism here, and node's shape is the
// adapter over it. So a reader takes chunks from the same queue the listeners
// would have, which is the rule `for await` over a `Readable` already follows:
// a chunk arrives in one place or the other and never both.
TsStream *ts_readable_to_web(TsReadable *r) {
  if (r->from) return from_web(r, 1);
  ts_stream_dup(r->inner);
  return r->inner;
}

// ------------------------------------------------------------ a pipe source
//
// A stream over a descriptor the loop watches, where `FileSource` above is one
// a pool thread reads.
//
// The difference is not a preference. `pread` answers a file and cannot answer
// a pipe: a pipe is ready or it is not, and which of the two it is belongs to
// the poller. So the consumer's appetite maps onto the registration rather than
// onto a submitted read, and a read happens where the poller says there is
// something to read.
//
// Counted, and its own object rather than a field on the `Readable`, because
// what the poller holds has to be something whose lifetime this file controls:
// an event can name a watcher an earlier event in the same batch closed, which
// is what `deliver` holds a reference across the batch for. The registration
// takes one of its own, exactly as `readline.c` does, so a count that reached
// zero means the poller has already let go.
typedef struct TsPipeSource {
  int32_t rc;
  int32_t kind;
  int fd;
  // Borrowed: the stream holds this, so counting the other way would be a
  // cycle neither end could break. Cleared before the stream goes.
  TsStream *stream;
  int32_t watching;
  int32_t done;
  // Borrowed the same way, and cleared at the same point: what this is for is
  // deciding who reports the end. Where something is consuming the readable,
  // the readable reports it once it has handed the rest over; where nothing is,
  // the descriptor ending is as far as it will get and this is the only place
  // that can say so.
  TsReadable *owner;
} TsPipeSource;

// The descriptor has ended, which is not yet the `Readable` having emitted
// everything it holds. A readable being read reaches `readable_finish` on its
// own and tells then, one chunk at a time behind it; one that nothing is
// reading never gets there, so the end is reported here instead.
static void pipe_at_end(TsPipeSource *s) {
  TsReadable *r = s->owner;
  if (!r) return;
  if (!r->finished && (r->flowing || r->pulling)) return;
  readable_ended(r);
}

void tsi_pipe_source_dup(void *p) {
  TsPipeSource *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a pipe source whose count is already negative", s);
  if (s->kind != TS_OBJ_PIPE_SRC)
    rc_fail("dup of a pipe source with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void tsi_pipe_source_drop(void *p) {
  TsPipeSource *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a pipe source whose count is already negative", s);
  if (s->kind != TS_OBJ_PIPE_SRC)
    rc_fail("drop of a pipe source with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  if (s->fd >= 0) close(s->fd);
  ts_free(s, (int64_t)sizeof(TsPipeSource));
}

// What the poller should hold: readable, and only while the consumer has room
// and the descriptor has not ended.
static void pipe_sync(TsPipeSource *s, int want) {
  int mask = (s->fd >= 0 && !s->done && want) ? TS_POLL_READ : 0;
  int was = s->watching ? TS_POLL_READ : 0;
  if (mask == was) return;
  if (!tsi_loop_watch(s->fd, was, mask, s)) return;
  s->watching = mask ? 1 : 0;
  if (!was) tsi_pipe_source_dup(s);
  else if (!mask) tsi_pipe_source_drop(s);
}

static void pipe_want(void *source, int on) { pipe_sync(source, on); }

// The consumer will not read the rest, so the descriptor goes back now rather
// than when the last reference does. Nothing to wait for, which is what the
// null answer says.
static TsPromise *pipe_cancel(void *source) {
  TsPipeSource *s = source;
  s->done = 1;
  pipe_sync(s, 0);
  if (s->fd >= 0) {
    close(s->fd);
    s->fd = -1;
  }
  return NULL;
}

static const TsStreamSource pipe_source_ops = {pipe_want, pipe_cancel};

// The stream's own reference, given back when it goes. It clears the back
// pointer first, because a registration this file has not taken down yet would
// otherwise reach a stream that is being freed.
static void pipe_source_release(void *p) {
  TsPipeSource *s = p;
  s->done = 1;
  pipe_sync(s, 0);
  s->stream = NULL;
  // The readable is being freed around this call, so what is left of it is not
  // this source's to reach afterwards. Its own drop is what reports the end.
  s->owner = NULL;
  tsi_pipe_source_drop(s);
}

// The poller saying there is something to read. One read per event: the
// descriptor is non-blocking, so an empty one answers `EAGAIN` and the next
// event is what comes back.
void tsi_pipe_source_ready(void *tag, int32_t what) {
  (void)what;
  TsPipeSource *s = tag;
  if (s->done || s->fd < 0 || !s->stream) return;
  tsi_pipe_source_dup(s);
  for (;;) {
    char buf[TS_FS_CHUNK];
    ssize_t n = read(s->fd, buf, sizeof buf);
    if (n > 0) {
      if (!tsi_stream_push(s->stream, buf, n)) break;
      // The consumer may have filled up, in which case the source is told to
      // stop and this loop stops with it.
      if (!tsi_stream_wants(s->stream)) break;
      continue;
    }
    if (n == 0) {
      s->done = 1;
      pipe_sync(s, 0);
      close(s->fd);
      s->fd = -1;
      tsi_stream_close(s->stream);
      pipe_at_end(s);
      break;
    }
    if (errno == EINTR) continue;
    if (errno == EAGAIN || errno == EWOULDBLOCK) break;
    s->done = 1;
    pipe_sync(s, 0);
    tsi_stream_fail(s->stream, "the pipe could not be read");
    pipe_at_end(s);
    break;
  }
  tsi_pipe_source_drop(s);
}

static void pipe_nonblock(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

// A `Readable` over a descriptor the loop watches. The descriptor is this
// stream's from here: it is closed when the stream ends, is cancelled, or goes.
TsReadable *tsi_readable_over_pipe(int fd, void (*ended)(void *ctx), void *ctx) {
  pipe_nonblock(fd);
  TsPipeSource *s = ts_alloc((int64_t)sizeof(TsPipeSource));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_PIPE_SRC;
  s->fd = fd;
  TsReadable *r = readable_new(&ts_elem_array);
  r->ended = ended;
  r->ctx = ctx;
  s->owner = r;
  // Not idle, unlike the file source. A file has opened no read until somebody
  // asks; a child is writing whether or not anyone is listening, and a pipe
  // nobody registered never reports its end, so `close` would wait for a
  // stream that had already finished. So this one is registered at once and
  // the mark is what stops it: `tell_source` turns the registration off when
  // the queue fills and back on when a reader drains it, which is the same
  // backpressure node applies.
  r->inner = tsi_stream_new(s, &pipe_source_ops, TS_FS_CHUNK);
  s->stream = r->inner;
  tsi_stream_hold(r->inner, s, pipe_source_release);
  pipe_sync(s, 1);
  return r;
}

// ------------------------------------------------------------- the file sink
//
// The other direction, and the same argument from the other end: a sink is
// asked for one chunk at a time and what it has room for is what `write`
// answers with. Node's mark is 65536 for a write stream, as it is for every
// stream since node 22, which is what decides whether `ws.write(...)` says
// the caller may keep going.
#define TS_FS_WRITE_MARK 65536

typedef struct ChunkNode {
  struct ChunkNode *next;
  TsArray *chunk;
  int64_t off;
} ChunkNode;

typedef struct FileSink {
  int fd;
  TsWritable *inner;
  // The node-shaped writable this belongs to, borrowed: it holds the writable,
  // which holds this, so counting the other way would be a cycle neither end
  // could break. Cleared before the owner goes.
  struct TsNodeWritable *owner;
  ChunkNode *head, *tail;
  int64_t queued;
  int64_t pos;
  int writing;
  int closing;
  int failed;
  // Whether the sink is holding its owner up. Nothing outside keeps a
  // `Writable` alive while its bytes are still going out, so the sink does:
  // it takes a reference when there is work and gives it back at the terminal
  // state, which is the same point the listeners go and the same reason. A
  // reference held for the whole life of the sink would be a cycle, the owner
  // holding the writable and the writable holding this.
  int holding;
  char *path;
} FileSink;

typedef struct TsNodeWritable {
  int32_t rc;
  int32_t kind;
  TsWritable *inner;
  FileSink *sink;
  TsListener *on_drain;
  TsListener *on_finish;
  TsListener *on_error;
  TsListener *on_close;
  int32_t finished;
  // `end` has been called, after which a `write` is an error.
  int32_t ending;
  // Whether a `write` was told to stop, which is the only case node emits
  // `drain` for: a caller that never asked is not told it may go on.
  int32_t told_full;
  // An open that failed, reported a turn later for the reason the readable's
  // is: the listeners a program registers after the call are the ones that
  // hear it.
  char *open_error;
  // The same three the readable carries, and for the same reasons.
  TsPromise *done;
  int32_t done_how;
  void *done_error;
} TsNodeWritable;

static void writable_room_again(TsNodeWritable *w);
static void writable_done(TsNodeWritable *w, const char *why);
static void sink_pump(FileSink *s);
void ts_node_writable_dup(void *p);
void ts_node_writable_drop(void *p);

static void sink_hold(FileSink *s) {
  if (s->holding || !s->owner) return;
  ts_node_writable_dup(s->owner);
  s->holding = 1;
}

static void sink_let_go(FileSink *s) {
  if (!s->holding) return;
  s->holding = 0;
  if (s->owner) ts_node_writable_drop(s->owner);
}

typedef struct {
  TsWork w;
  FileSink *sink;
  ChunkNode *node;
  int64_t put;
  int err;
} SinkWrite;

static void sink_write_run(TsWork *k) {
  SinkWrite *q = (SinkWrite *)k;
  FileSink *s = q->sink;
  TsArray *a = q->node->chunk;
  int64_t want = a->len - q->node->off;
  for (;;) {
    ssize_t n = write(s->fd, a->data + q->node->off, (size_t)want);
    if (n >= 0) {
      q->put = n;
      return;
    }
    if (errno == EINTR) continue;
    q->err = errno;
    return;
  }
}

static void sink_write_done(TsWork *k) {
  SinkWrite *q = (SinkWrite *)k;
  FileSink *s = q->sink;
  s->writing = 0;
  if (q->err) {
    const char *code;
    const char *text;
    tsi_uv_error(q->err, &code, &text);
    char msg[4300];
    snprintf(msg, sizeof msg, "%s: %s, write", code, text);
    s->failed = 1;
    // Both, because the close is already past: a write that fails after the
    // sink was told to close leaves `tsi_writable_fail` nothing to do, and
    // what is waiting is the promise `close()` answered.
    tsi_writable_fail(s->inner, msg);
    tsi_writable_closed(s->inner, msg);
    if (s->owner) writable_done(s->owner, msg);
  } else {
    // A short write leaves the rest of the chunk where it is, which is what
    // makes this a loop over one chunk rather than one write per chunk.
    q->node->off += q->put;
    s->queued -= q->put;
    if (q->node->off >= q->node->chunk->len) {
      ChunkNode *n = s->head;
      s->head = n->next;
      if (!s->head) s->tail = NULL;
      ts_array_drop(n->chunk);
      free(n);
    }
    // Both halves are told: the stream, so a parked write or a `pipeTo` goes
    // on, and the owner, so a caller that was told to stop hears `drain`.
    tsi_writable_room(s->inner);
    if (s->owner) writable_room_again(s->owner);
    sink_pump(s);
  }
  ts_writable_drop(s->inner);
  free(q);
}

static void sink_pump(FileSink *s) {
  if (s->failed || s->writing) return;
  if (!s->head) {
    // Everything asked for has gone. A close that was waiting for that is what
    // `finish` is, and the descriptor goes back with it.
    if (s->closing && s->fd >= 0) {
      close(s->fd);
      s->fd = -1;
      if (s->owner) writable_done(s->owner, NULL);
      // And the web half, whose `close()` settles when the sink's close has
      // finished rather than when it was asked for. `Writable.toWeb` is what
      // reaches this: an awaited close followed by a `readFileSync` read
      // nothing before it did.
      tsi_writable_closed(s->inner, NULL);
    }
    return;
  }
  SinkWrite *q = calloc(1, sizeof *q);
  if (!q) {
    s->failed = 1;
    tsi_writable_fail(s->inner, "out of memory writing a file");
    return;
  }
  q->sink = s;
  q->node = s->head;
  q->w.run = sink_write_run;
  q->w.done = sink_write_done;
  s->writing = 1;
  ts_writable_dup(s->inner);
  if (!tsi_loop_submit(&q->w)) {
    s->writing = 0;
    s->failed = 1;
    ts_writable_drop(s->inner);
    free(q);
    tsi_writable_fail(s->inner, "could not start a file write");
  }
}

// The chunk is **borrowed**: `tsi_writable_write` drops it as soon as this
// returns, whatever the header above it says, so a sink that keeps one past
// the call has to take a reference of its own. This one keeps every chunk
// until a pool thread has written it.
static int file_sink_write(void *sink, void *chunk) {
  FileSink *s = sink;
  TsArray *a = chunk;
  if (s->failed || s->fd < 0 || !a) return 0;
  ChunkNode *n = calloc(1, sizeof *n);
  if (!n) return 0;
  ts_array_dup(a);
  n->chunk = a;
  sink_hold(s);
  if (s->tail) s->tail->next = n;
  else s->head = n;
  s->tail = n;
  s->queued += a->len;
  sink_pump(s);
  return 1;
}

static int file_sink_close(void *sink) {
  FileSink *s = sink;
  s->closing = 1;
  sink_hold(s);
  sink_pump(s);
  // Zero says the close is not finished. Whatever is queued may still be on a
  // pool thread, and `sink_pump` is what says so when the last of it lands.
  return s->failed || !s->head;
}

static void file_sink_abort(void *sink) {
  FileSink *s = sink;
  s->failed = 1;
  if (s->fd >= 0 && !s->writing) {
    close(s->fd);
    s->fd = -1;
  }
}

static int file_sink_wants(void *sink) {
  FileSink *s = sink;
  return !s->failed && s->queued < TS_FS_WRITE_MARK;
}

static const TsWritableSink file_sink_ops = {file_sink_write, file_sink_close,
                                             file_sink_abort, file_sink_wants};

static void file_sink_drop(void *p) {
  FileSink *s = p;
  while (s->head) {
    ChunkNode *n = s->head;
    s->head = n->next;
    ts_array_drop(n->chunk);
    free(n);
  }
  if (s->fd >= 0) close(s->fd);
  free(s->path);
  free(s);
}

// ---------------------------------------------------- the node-shaped writer
//
// The mirror of `TsReadable`: the web writable does the queueing and the
// appetite, and what this adds is node's events. `drain` is the one the shape
// exists for -- a caller that was told to stop is told when it may go on --
// and it is the sink saying so rather than the stream, because `pipeTo` uses
// the stream's own room hook and two users of one field is a fight.
void ts_node_writable_dup(void *p) {
  TsNodeWritable *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("dup of a Writable whose count is already negative", w);
  if (w->kind != TS_OBJ_NODE_WRITABLE)
    rc_fail("dup of a Writable with a corrupt kind, probably already freed", w);
#endif
  w->rc++;
}

// The listeners, released at the terminal state for the reason
// `readable_release` gives: a listener that captured the stream it is on is a
// cycle nothing here collects.
static void node_writable_release(TsNodeWritable *w) {
  tsi_listeners_free(&w->on_drain);
  tsi_listeners_free(&w->on_finish);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_close);
}

void ts_node_writable_drop(void *p) {
  TsNodeWritable *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("drop of a Writable whose count is already negative", w);
  if (w->kind != TS_OBJ_NODE_WRITABLE)
    rc_fail("drop of a Writable with a corrupt kind, probably already freed", w);
#endif
  if (--w->rc > 0) return;
  node_writable_release(w);
  // Let go before it finished, which is the premature close a `destroy` is.
  {
    void *err = tsi_error_new("Premature close");
    stream_done(&w->done, &w->done_how, &w->done_error, TS_DONE_FAILED, err);
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
  }
  if (w->done) ts_promise_drop(w->done);
  if (w->done_error && tsi_error_ops) tsi_error_ops->drop(w->done_error);
  free(w->open_error);
  // The sink outlives this where a write is still on a pool thread, so it is
  // told the owner has gone rather than left with a pointer to it.
  if (w->sink) w->sink->owner = NULL;
  if (w->inner) ts_writable_drop(w->inner);
  ts_free(w, (int64_t)sizeof(TsNodeWritable));
}

TS_ELEM_OPS(ts_elem_node_writable, void, ts_node_writable_dup,
            ts_node_writable_drop);

// A write has gone. Node emits `drain` where nothing is left waiting, which
// is later than the sink having room again, and only where a `write` was told
// to stop, which is what `told_full` records.
static void writable_room_again(TsNodeWritable *w) {
  if (!w || w->finished || w->ending) return;
  if (!w->sink || w->sink->queued > 0) return;
  if (!w->told_full) return;
  w->told_full = 0;
  tsi_emit0(&w->on_drain);
}

// The end, once: `finish` and then `close`, which is node's order, or an error
// and then `close` where the write failed.
static void writable_done(TsNodeWritable *w, const char *why) {
  if (!w || w->finished) return;
  w->finished = 1;
  if (why) {
    void *err = tsi_error_new(why);
    stream_done(&w->done, &w->done_how, &w->done_error, TS_DONE_FAILED, err);
    tsi_emit1(&w->on_error, err);
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
  } else {
    stream_done(&w->done, &w->done_how, &w->done_error, TS_DONE_ENDED, NULL);
    tsi_emit0(&w->on_finish);
  }
  tsi_emit0(&w->on_close);
  node_writable_release(w);
  // Last, because it may be the reference that was keeping `w` alive.
  if (w->sink) sink_let_go(w->sink);
}

#define TS_WRITABLE_ON(fn, slot)                                              \
  void fn(TsNodeWritable *w, void *cb, double mode, const TsElemOps *ops) {    \
    (void)ops;                                                                 \
    tsi_listen(&w->slot, cb, (int32_t)mode);                                   \
  }

TS_WRITABLE_ON(ts_writable_on_drain, on_drain)
TS_WRITABLE_ON(ts_writable_on_finish, on_finish)
TS_WRITABLE_ON(ts_writable_on_error, on_error)
TS_WRITABLE_ON(ts_writable_on_close, on_close)

// Whether the caller may keep writing without waiting for `drain`, which is
// node's answer rather than whether the bytes have gone.
// What node destroys a stream with where it is written to after `end`.
static void *write_after_end(void) {
  return tsi_coded_error("Error", "ERR_STREAM_WRITE_AFTER_END", "write after end");
}

void ts_node_writable_destroy(TsNodeWritable *w, void *err);

int32_t ts_node_writable_write(TsNodeWritable *w, TsArray *chunk) {
  if (!w->inner || w->finished) return 0;
  if (w->ending) {
    void *err = write_after_end();
    ts_node_writable_destroy(w, err);
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
    return 0;
  }
  if (chunk) ts_array_dup(chunk);
  tsi_writable_write(w->inner, chunk);
  int room = tsi_writable_wants(w->inner);
  if (!room) w->told_full = 1;
  return room;
}

// `end(chunk)` is that chunk written and then the end, which is node's.
void ts_node_writable_end(TsNodeWritable *w, TsArray *chunk) {
  if (!w->inner || w->finished || w->ending) return;
  if (chunk) ts_node_writable_write(w, chunk);
  w->ending = 1;
  tsi_writable_finish(w->inner);
}

static void writable_destroyed_drop(void *ctx) {
  Destroyed *d = ctx;
  if (d->err && tsi_error_ops) tsi_error_ops->drop(d->err);
  ts_promise_drop(d->turn);
  ts_node_writable_drop(d->stream);
  free(d);
}

static void writable_destroyed(void *ctx) {
  Destroyed *d = ctx;
  TsNodeWritable *w = d->stream;
  tsi_emit1(&w->on_error, d->err);
  tsi_emit0(&w->on_close);
  node_writable_release(w);
  // The sink's own reference, and `d` is still holding one until its drop.
  if (w->sink) sink_let_go(w->sink);
}

// `err` is `destroy(error)`'s, borrowed, and absent for a plain `destroy()`:
// with one, `finished` answers it and `error` goes out ahead of `close`, both
// a turn of the loop later, as the read half's do and for the same reason.
void ts_node_writable_destroy(TsNodeWritable *w, void *err) {
  if (w->finished) return;
  if (w->inner) tsi_writable_fail(w->inner, "the stream was destroyed");
  w->finished = 1;
  if (err) {
    stream_done(&w->done, &w->done_how, &w->done_error, TS_DONE_FAILED, err);
    ts_node_writable_dup(w);
    destroyed_later(w, err, writable_destroyed, writable_destroyed_drop);
    return;
  }
  {
    void *early = tsi_error_new("Premature close");
    stream_done(&w->done, &w->done_how, &w->done_error, TS_DONE_FAILED, early);
    if (early && tsi_error_ops) tsi_error_ops->drop(early);
  }
  tsi_emit0(&w->on_close);
  node_writable_release(w);
  // Last, because it may be the reference that was keeping this alive: a
  // stream destroyed with bytes still queued is holding itself up for a write
  // that will never happen.
  if (w->sink) sink_let_go(w->sink);
}

static void writable_failed_drop(void *ctx) { ts_node_writable_drop(ctx); }

static void writable_open_failed(void *ctx) {
  TsNodeWritable *w = ctx;
  writable_done(w, w->open_error);
}

static TsNodeWritable *writable_over(int fd, const char *path, FileSink **out) {
  TsNodeWritable *w = ts_alloc((int64_t)sizeof(TsNodeWritable));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_NODE_WRITABLE;
  FileSink *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory opening a write stream");
  s->fd = fd;
  s->path = path ? strdup(path) : NULL;
  s->owner = w;
  w->sink = s;
  w->inner = tsi_writable_new(s, &file_sink_ops, &ts_elem_array);
  s->inner = w->inner;
  tsi_writable_hold(w->inner, file_sink_drop);
  *out = s;
  return w;
}

// A `Writable` over a descriptor somebody else opened, which is what a child's
// standard input is. The sink is the file one unchanged: it writes on a pool
// thread and a socket to a child that is not reading blocks there rather than
// on the loop, which is the same bargain a slow file already makes.
TsNodeWritable *tsi_writable_over_fd(int fd) {
  FileSink *s = NULL;
  return writable_over(fd, NULL, &s);
}

TsNodeWritable *ts_create_write_stream(TsString *path) {
  const char *name = tsi_cstr(path);
  int fd = open(name, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0666);
  int why = errno;
  FileSink *s = NULL;
  TsNodeWritable *w = writable_over(fd, name, &s);
  if (fd < 0) {
    const char *code;
    const char *text;
    tsi_uv_error(why, &code, &text);
    char msg[4300];
    snprintf(msg, sizeof msg, "%s: %s, open '%s'", code, text, s->path);
    s->failed = 1;
    tsi_writable_fail(w->inner, msg);
    w->open_error = strdup(msg);
    ts_node_writable_dup(w);
    tsi_defer(writable_open_failed, w, writable_failed_drop);
  }
  return w;
}

// The write half over a `FileHandle`'s descriptor, taken the way the read
// half's is. The writes go through the descriptor's own offset rather than a
// position of their own, so a `fh.write` before this one is what decides where
// the stream starts, which is node's answer.
TsNodeWritable *ts_fh_create_write_stream(TsFileHandle *h) {
  int fd = tsi_fh_take(h);
  if (fd < 0) fh_descriptor_gone();
  FileSink *s = NULL;
  return writable_over(fd, NULL, &s);
}

// `Writable.toWeb(ws)`, the mirror of the read half's and the same argument:
// the web writable is the one doing the queueing, and node's shape is the
// events over it.
TsWritable *ts_node_writable_to_web(TsNodeWritable *w) {
  ts_writable_dup(w->inner);
  return w->inner;
}

// `rs.pipe(ws)`, which is `pipeTo` on the two web halves: the reads and the
// writes are already paced against each other there, and the destination is
// ended when the source runs out, which is node's default.
//
// The promise it answers is nobody's to await, so this one takes it: a
// rejection let go unhandled is fatal, and what a program can see instead is
// the `error` node puts on the destination.
typedef struct {
  TsNodeWritable *dst;
  TsPromise *p;
  // `pipeline`'s callback, or NULL for `pipe`, which reports a failure through
  // the destination alone.
  void *cb;
  // What `stream/promises`'s `pipeline` answers, and NULL for the other two.
  // The promise form reports through this rather than through a callback and
  // takes the destination down the same way, which is node's shape: what it
  // answers is the outcome and not the destination.
  TsPromise *out;
} PipeWatch;

static void pipe_watch_drop(void *ctx) {
  PipeWatch *w = ctx;
  ts_promise_drop(w->p);
  ts_node_writable_drop(w->dst);
  if (w->cb) ts_closure_drop(w->cb);
  if (w->out) ts_promise_drop(w->out);
  free(w);
}

static void call_cb(void *closure, void *a) {
  const TsClosureRef *f = closure;
  void (*call)(void *, void *, int64_t) = (void (*)(void *, void *, int64_t))f->code;
  call(f->env, a, 1);
}

static void pipe_settled(void *ctx) {
  PipeWatch *w = ctx;
  if (tsi_promise_state(w->p) != 2) {
    // Nothing at all where the pipe ran to the end, which is `undefined` and
    // not `null`: node's `pipeline` callback is handed no argument.
    if (w->cb) call_cb(w->cb, NULL);
    if (w->out) tsi_promise_settle_void(w->out);
    return;
  }
  // The reason is released through the pair it was rejected with. A stream
  // over a generator fails with whatever the generator threw, which need not
  // be an `Error`, and one of those cannot be handed to a listener or to a
  // callback, each of which was compiled to take one.
  const TsElemOps *ops = NULL;
  void *reason = tsi_promise_take_rejection(w->p, &ops);
  void *err = tsi_error_of(reason, ops);
  if (reason && !err && (w->cb || (w->out && tsi_listening(w->dst->on_error))))
    trap("a stream failed with a value that is not an Error, which a listener cannot be handed");
  // Only a `pipeline` takes the destination down with the source. Node's
  // `pipe` forwards no error at all, which its own documentation warns about
  // and is the whole reason `pipeline` exists: a destination there stays open
  // and a program may go on writing to it. The promise form is a `pipeline`
  // too and takes it down the same way.
  if ((w->cb || w->out) && !w->dst->finished) {
    w->dst->finished = 1;
    tsi_emit1(&w->dst->on_error, err);
    tsi_emit0(&w->dst->on_close);
    node_writable_release(w->dst);
  }
  // After the destination's own two, which is node's order: `error` and
  // `close` there, and then the callback.
  if (w->cb) call_cb(w->cb, err);
  if (w->out) {
    // Hands the reference over rather than lending it, which is what
    // `tsi_promise_take_rejection` produced.
    tsi_promise_reject_with(w->out, reason, ops);
    return;
  }
  if (reason && ops && ops->drop) ops->drop(reason);
}

static void pipe_watch(TsReadable *r, TsNodeWritable *dst, void *cb, TsPromise *out) {
  // A stream over an iterator is piped as node pipes one, by listening to it:
  // the web stream is made here and the pipe below holds it.
  TsStream *made = r->from && dst->inner ? from_web(r, cb || out) : NULL;
  TsStream *src = made ? made : r->inner;
  if (!src || !dst->inner) {
    // Nothing to pipe, so the promise form settles now rather than never:
    // a stream already finished has run to its end as far as a caller
    // awaiting one can tell.
    if (out) tsi_promise_settle_void(out);
    return;
  }
  PipeWatch *w = calloc(1, sizeof *w);
  if (!w) {
    if (made) ts_stream_drop(made);
    return;
  }
  w->dst = dst;
  ts_node_writable_dup(dst);
  if (cb) {
    ts_obj_dup(cb);
    w->cb = cb;
  }
  if (out) {
    ts_promise_dup(out);
    w->out = out;
  }
  w->p = ts_stream_pipe_to(src, dst->inner);
  if (made) ts_stream_drop(made);
  tsi_promise_continue(w->p, pipe_settled, w, pipe_watch_drop);
}

void ts_readable_pipe(TsReadable *r, TsNodeWritable *dst) {
  pipe_watch(r, dst, NULL, NULL);
}

// `pipeline(source, destination, callback)`, which is that pipe with the
// outcome reported to the callback as well: `undefined` where it ran to the
// end and the source's own error where it did not. Node answers the
// destination, which is what makes the result something a program can go on
// listening to.
void ts_stream_pipeline(TsReadable *r, TsNodeWritable *dst, void *cb) {
  pipe_watch(r, dst, cb, NULL);
}

// The same pipe under `node:stream/promises`, whose answer is the outcome
// rather than the destination: it resolves where the source ran out and the
// sink took everything, and rejects with the source's own error where it did
// not. A different member and not a wrapper for exactly that reason, and the
// destination is taken down either way, which is what makes it a `pipeline`.
// `stream/promises`'s `finished`, for each half.
//
// Two helpers rather than one because the argument's type says which it is,
// and nothing has to be asked at run time to find out; `crates/tsllvm/src/api/` names the
// pair and the lowering picks between them.
TsPromise *ts_readable_finished(TsReadable *r) {
  return stream_finished(&r->done, r->done_how, r->done_error);
}

TsPromise *ts_writable_finished(TsNodeWritable *w) {
  return stream_finished(&w->done, w->done_how, w->done_error);
}

TsPromise *ts_stream_pipeline_promise(TsReadable *r, TsNodeWritable *dst) {
  TsPromise *out = tsi_promise_for_void();
  pipe_watch(r, dst, NULL, out);
  return out;
}

// ------------------------------------------------------------------ a duplex
//
// node's `Duplex`: one of each half, back to back, which a program holds as
// one object. A zlib stream is the first, and what it is made of is in
// `zlib.c`; this is the shape, which is whose listeners hear what.
//
// `data` and `end` are the read half's and `finish` and `drain` the write
// half's. `error` and `close` are said once for the pair, and they are kept on
// the read half: every way a duplex ends reaches that half, one that ran out
// by its last read and one that failed by `ts_duplex_destroy`, so there is one
// list and no second place to forget.
struct TsDuplex {
  int32_t rc;
  int32_t kind;
  TsReadable *readable;
  TsNodeWritable *writable;
  // Whoever is behind the two halves. It holds a pointer back here for
  // `finish` and `drain`, borrowed, so it is told when the last reference has
  // gone; and it is what is doing the work, so it is told to stop.
  void *maker;
  const TsDuplexMaker *made;
};

void ts_duplex_dup(void *p) {
  TsDuplex *d = p;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("dup of a duplex whose count is already negative", d);
#endif
  d->rc++;
}

void ts_duplex_drop(void *p) {
  TsDuplex *d = p;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("drop of a duplex whose count is already negative", d);
#endif
  if (--d->rc > 0) return;
  d->made->gone(d->maker);
  ts_readable_drop(d->readable);
  ts_node_writable_drop(d->writable);
  ts_free(d, (int64_t)sizeof(TsDuplex));
}

TS_ELEM_OPS(ts_elem_duplex, void, ts_duplex_dup, ts_duplex_drop);

TsDuplex *tsi_duplex_new(int32_t kind, TsStream *out, TsWritable *in,
                         void *maker, const TsDuplexMaker *made) {
  TsDuplex *d = ts_alloc((int64_t)sizeof(TsDuplex));
  memset(d, 0, sizeof *d);
  d->rc = 1;
  d->kind = kind;
  d->readable = readable_new(&ts_elem_array);
  d->readable->inner = out;
  TsNodeWritable *w = ts_alloc((int64_t)sizeof(TsNodeWritable));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_NODE_WRITABLE;
  w->inner = in;
  d->writable = w;
  d->maker = maker;
  d->made = made;
  return d;
}

void *tsi_duplex_maker(TsDuplex *d) { return d->maker; }

// Each half, counted, for a call that takes one: `rs.pipe(duplex)` pipes into
// the write half and `duplex.pipe(ws)` out of the read half, and both are the
// pipe that is already there.
TsReadable *ts_duplex_readable(TsDuplex *d) {
  ts_readable_dup(d->readable);
  return d->readable;
}

TsNodeWritable *ts_duplex_writable(TsDuplex *d) {
  ts_node_writable_dup(d->writable);
  return d->writable;
}

#define TS_DUPLEX_ON(fn, half, to)                                            \
  void fn(TsDuplex *d, void *cb, double mode, const TsElemOps *ops) {          \
    to(d->half, cb, mode, ops);                                                \
  }

TS_DUPLEX_ON(ts_duplex_on_data, readable, ts_readable_on_data)
TS_DUPLEX_ON(ts_duplex_on_end, readable, ts_readable_on_end)
TS_DUPLEX_ON(ts_duplex_on_error, readable, ts_readable_on_error)
TS_DUPLEX_ON(ts_duplex_on_close, readable, ts_readable_on_close)
TS_DUPLEX_ON(ts_duplex_on_finish, writable, ts_writable_on_finish)
TS_DUPLEX_ON(ts_duplex_on_drain, writable, ts_writable_on_drain)

void ts_duplex_pause(TsDuplex *d) { ts_readable_pause(d->readable); }
void ts_duplex_resume(TsDuplex *d) { ts_readable_resume(d->readable); }

void ts_duplex_destroy(TsDuplex *d, void *err);

int32_t ts_duplex_write(TsDuplex *d, TsArray *chunk) {
  TsNodeWritable *w = d->writable;
  // After `end`, which destroys the pair rather than the half.
  if (w->ending && !d->readable->finished) {
    void *err = write_after_end();
    ts_duplex_destroy(d, err);
    if (err && tsi_error_ops) tsi_error_ops->drop(err);
    return 0;
  }
  return ts_node_writable_write(w, chunk);
}

void ts_duplex_end(TsDuplex *d, TsArray *chunk) {
  ts_node_writable_end(d->writable, chunk);
}

// node's `destroyed`, which a stream that ran to its end is too: it destroys
// itself once both halves have finished.
int32_t ts_duplex_destroyed(TsDuplex *d) { return d->readable->finished; }

// The write half has taken everything and the maker has flushed it: `finish`.
void tsi_duplex_finished(TsDuplex *d) {
  TsNodeWritable *w = d->writable;
  if (w->finished) return;
  w->finished = 1;
  stream_done(&w->done, &w->done_how, &w->done_error, TS_DONE_ENDED, NULL);
  ts_node_writable_dup(w);
  tsi_emit0(&w->on_finish);
  node_writable_release(w);
  ts_node_writable_drop(w);
}

// Nothing is waiting to be written any more. node says `drain` there, and
// only to a caller a `write` told to stop.
void tsi_duplex_drained(TsDuplex *d) {
  TsNodeWritable *w = d->writable;
  if (w->finished || !w->told_full) return;
  w->told_full = 0;
  tsi_emit0(&w->on_drain);
}

// `error` and `close`, a tick after the `destroy` that caused them, which is
// where node's `emitErrorCloseNT` puts them, and only then the reads: a
// `for await` over a destroyed stream learns of it from those two events in
// node, so a listener hears `close` before the loop throws.
typedef struct {
  TsReadable *r;
  // What the reads reject with, and what `error` is handed where the program
  // gave one: a plain `destroy()` rejects them and says nothing.
  void *why;
  int said;
} DuplexClosed;

static void duplex_closed_drop(void *ctx) {
  DuplexClosed *c = ctx;
  if (c->why && tsi_error_ops) tsi_error_ops->drop(c->why);
  ts_readable_drop(c->r);
  free(c);
}

static void duplex_closed(void *ctx) {
  DuplexClosed *c = ctx;
  if (c->said) tsi_emit1(&c->r->on_error, c->why);
  tsi_emit0(&c->r->on_close);
  readable_release(c->r);
  readable_ended(c->r);
  void *why = c->why;
  c->why = NULL;
  tsi_stream_abort(c->r->inner, why, tsi_error_ops);
}

// `destroy(error)`, which is also how the maker says the stream failed: node's
// zlib reports a stream it cannot read by destroying itself with the error.
// `err` is borrowed, and absent for a plain `destroy()`.
//
// Both halves stop here. A write still queued is given up, and whatever the
// read half was holding is let go unread, which is node's rule for a
// destroyed stream; a read that is waiting rejects once the two events have
// gone out, with the error or with node's premature close where there is
// none.
void ts_duplex_destroy(TsDuplex *d, void *err) {
  TsReadable *r = d->readable;
  TsNodeWritable *w = d->writable;
  if (r->finished) return;
  DuplexClosed *c = calloc(1, sizeof *c);
  if (!c) trap("out of memory destroying a stream");
  c->r = r;
  ts_readable_dup(r);
  c->said = err != NULL;
  if (err) {
    if (tsi_error_ops) tsi_error_ops->dup(err);
    c->why = err;
  } else {
    c->why = tsi_coded_error("Error", "ERR_STREAM_PREMATURE_CLOSE", "Premature close");
  }
  if (!w->finished) {
    w->finished = 1;
    stream_done(&w->done, &w->done_how, &w->done_error, TS_DONE_FAILED, c->why);
    node_writable_release(w);
  }
  r->finished = 1;
  r->flowing = 0;
  stream_done(&r->done, &r->done_how, &r->done_error, TS_DONE_FAILED, c->why);
  tsi_stream_discard(r->inner);
  tsi_defer_tick(duplex_closed, c, duplex_closed_drop);
  // Last, because the maker may be holding the reference that was keeping
  // `d` alive and lets go of it here.
  d->made->stop(d->maker);
}

// What `for await` steps, and what it owes the stream on the way out: one
// that was read to the end has ended, and one left early is destroyed, which
// is what node's iterator does to its stream.
TsPromise *ts_duplex_step(TsDuplex *d) { return ts_stream_read(d->readable->inner); }

void ts_duplex_abandon(TsDuplex *d) {
  if (!d || d->readable->finished) return;
  if (tsi_stream_ended(d->readable->inner)) {
    readable_finish(d->readable);
    return;
  }
  ts_duplex_destroy(d, NULL);
}

static TsPromise *duplex_step(void *d) { return ts_duplex_step(d); }

void *ts_duplex_values(TsDuplex *d) {
  ts_duplex_dup(d);
  return tsi_agen_over(duplex_step, d, ts_duplex_drop, d->readable->chunk_ops);
}
