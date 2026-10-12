// The Streams Standard, in one unit: the chunks a source has produced, the
// read waiting for one, the sink a writer hands them to, and the transform
// that is one of each back to back.
//
// The queue here is the least of it. What makes this a stream rather than a
// queue with a promise on it is `want`: when the queue reaches its mark the
// source is told to stop, and when a reader takes it back below the source is
// told to carry on. An HTTP body maps that onto `http_arm`, so a consumer that
// stops reading stops the reads and the bytes pile up in a socket buffer the
// kernel bounds rather than in a list this process does not.
//
// The writable half is the same argument from the other end, and `pipeTo` is
// where the two meet: the next chunk is read only once the sink has taken the
// last one, so a slow sink holds the source up rather than being handed what
// it has not asked for.
//
// A chunk handed to a program is a copy. The bytes arrive in the loop's read
// buffer and the next read overwrites it, which is the same argument
// `msg_detach` answers for a request kept past its turn and the same answer.
// What a BYOB reader would buy is that the copy lands in the program's own
// buffer rather than in one this allocated first, and that is why byte streams
// exist; it is not built yet.
//
// A chunk is not always bytes. A `TextDecoderStream` reads out as a
// `ReadableStream<string>`, so a stream carries the counting pair for one
// chunk and hands it to the promise a read answers: the value is the promise's
// until it is dropped, and a promise given the wrong pair releases through the
// wrong destructor.
#include "stream.h"

#include "async.h"
#include "collections.h"
#include "encoding.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <stdlib.h>
#include <string.h>

enum {
  // Readable, which includes a stream whose source has said there is no more
  // and whose queue has not run out yet. That distinction is the whole of what
  // `closing` below is for: closing a stream is not closing it, it is saying
  // nothing further will be added, and a consumer still gets what is there.
  // Cancelling one of those throws the rest away, where cancelling a stream
  // that had already run out does nothing.
  STREAM_OPEN = 0,
  STREAM_CLOSED = 1,
  // The consumer said it will not read the rest. Nothing queued is readable.
  STREAM_CANCELLED = 2,
  STREAM_ERRORED = 3,
};

// Defined with the program-made streams below, and reached from the read above
// them: a read is what asks a source of the program's own for more.
static void maybe_pull(TsStream *s);

typedef struct StreamChunk {
  void *value;
  int64_t size;
  struct StreamChunk *next;
} StreamChunk;

struct TsStream {
  int32_t rc;
  int32_t kind;
  int32_t state;
  // Whether a reader holds this stream. Two consumers reading alternate chunks
  // is a wrong answer rather than a missing feature, so the second one to ask
  // is refused.
  int32_t locked;
  StreamChunk *head;
  StreamChunk *tail;
  int64_t queued;
  int64_t mark;
  // A read that arrived before a chunk did. One at a time: the lock is what
  // makes that true, and a second one is refused rather than queued.
  TsPromise *pending;
  // Settles when the stream closes and rejects when it errors, which is what
  // `reader.closed` answers. Built on the first ask, so a stream nobody asks
  // pays nothing for it.
  TsPromise *closed;
  // Borrowed. `tsi_stream_detach` is how the source says it has gone.
  void *source;
  const TsStreamSource *ops;
  // Kept for as long as the stream exists rather than until its source is
  // finished, which is what a `tee` needs: the machinery reading behind two
  // branches outlives both of their closings.
  void *holder;
  void (*holder_drop)(void *holder);
  // The counting pair for one chunk, and what the promise a read answers is
  // given.
  const TsElemOps *chunk_ops;
  // Whether the mark counts bytes or chunks. A body counts bytes, because what
  // it is bounding is memory; a stream a program made counts chunks, because
  // that is the standard's default strategy and `desiredSize` is observable.
  int32_t count_bytes;
  // The source has said there is no more. The state does not follow until the
  // queue has run out.
  int32_t closing;
  int32_t wanting;
  // Whether anything has been taken out of it or given up on. That is what the
  // standard means by a disturbed body, and it is what `bodyUsed` answers:
  // holding a stream is not reading one, so taking `body` disturbs nothing.
  int32_t disturbed;
  // A stream the program produces. `pull` is asked for more when the queue is
  // below the mark, which is the same appetite `want` carries to a source the
  // runtime owns: one is a call and the other is an `epoll_ctl`, and nothing
  // above this line knows which.
  //
  // These are closures and this holds them, so it takes a reference on each.
  // A helper borrows its arguments and dups whatever it keeps; copying a
  // `TsClosureRef` out by value takes the environment without counting it and
  // the release pass then frees it underneath.
  void *pull;
  void *on_cancel;
  int32_t pulling;
  // Owned. It used to be borrowed, on a rule the header stated and two
  // callers broke: `ts_create_read_stream` fails a stream with a `char[4300]`
  // on its own frame, so a `for await` over a file that is not there read a
  // message out of a frame that had already gone. A copy per failure is a
  // cost only a stream that failed pays.
  char *failure;
};

// The three shapes a source, a sink or a transformer is called in. Every one
// of them answers nothing, which is what `crates/tsllvm/src/api/stream.rs` declares and why:
// `void` and `Promise<void>` do not agree about whether anything comes back, so
// a callback written one way and called the other reads a return register
// nobody wrote.
static void call0(void *closure) {
  const TsClosureRef *f = closure;
  void (*call)(void *, int64_t) = (void (*)(void *, int64_t))f->code;
  call(f->env, 0);
}

static void call1(void *closure, void *a) {
  const TsClosureRef *f = closure;
  void (*call)(void *, void *, int64_t) = (void (*)(void *, void *, int64_t))f->code;
  call(f->env, a, 1);
}

static void call2(void *closure, void *a, void *b) {
  const TsClosureRef *f = closure;
  void (*call)(void *, void *, void *, int64_t) =
      (void (*)(void *, void *, void *, int64_t))f->code;
  call(f->env, a, b, 2);
}

void ts_stream_dup(void *p) {
  TsStream *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a stream whose count is already negative", s);
  if (s->kind != TS_OBJ_STREAM)
    rc_fail("dup of a stream with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

static void chunks_free(TsStream *s) {
  StreamChunk *c = s->head;
  while (c) {
    StreamChunk *next = c->next;
    s->chunk_ops->drop(c->value);
    free(c);
    c = next;
  }
  s->head = NULL;
  s->tail = NULL;
  s->queued = 0;
}

// The promise `reader.closed` answers, settled where the stream ends.
static void settle_closed(TsStream *s, const char *why) {
  if (!s->closed) return;
  TsPromise *p = s->closed;
  s->closed = NULL;
  if (why) tsi_promise_settle_error(p, why);
  else tsi_promise_settle_void(p);
  ts_promise_drop(p);
}

void ts_stream_drop(void *p) {
  TsStream *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a stream whose count is already negative", s);
  if (s->kind != TS_OBJ_STREAM)
    rc_fail("drop of a stream with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  // A stream dropped with bytes still coming tells its source so, which is
  // what stops a connection reading a body nobody is going to look at.
  if (s->state == STREAM_OPEN && s->source && s->ops && s->ops->cancel) {
    void *src = s->source;
    const TsStreamSource *ops = s->ops;
    s->source = NULL;
    TsPromise *waited = ops->cancel(src);
    if (waited) ts_promise_drop(waited);
  }
  chunks_free(s);
  if (s->pending) ts_promise_drop(s->pending);
  settle_closed(s, NULL);
  if (s->pull) ts_closure_drop(s->pull);
  if (s->on_cancel) ts_closure_drop(s->on_cancel);
  if (s->holder_drop) s->holder_drop(s->holder);
  free(s->failure);
  ts_free(s, (int64_t)sizeof(TsStream));
}

TS_ELEM_OPS(ts_elem_stream, void, ts_stream_dup, ts_stream_drop);

static TsStream *stream_make(void *source, const TsStreamSource *ops,
                             int64_t mark, const TsElemOps *chunk_ops,
                             int count_bytes) {
  TsStream *s = ts_alloc((int64_t)sizeof(TsStream));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_STREAM;
  s->mark = mark > 0 ? mark : 1;
  s->source = source;
  s->ops = ops;
  s->chunk_ops = chunk_ops;
  s->count_bytes = count_bytes;
  s->wanting = 1;
  return s;
}

TsStream *tsi_stream_new(void *source, const TsStreamSource *ops, int64_t mark) {
  return stream_make(source, ops, mark, &ts_elem_array, 1);
}

// The same, for a source that has not started. `tsi_stream_new` is for one
// that is already producing -- an HTTP body's connection is armed for reading
// before its stream exists, so `wanting` starts true there and the first read
// tells the source nothing -- and a file has opened no read until somebody
// asks for one, so for that one the first read has to be what says so.
TsStream *tsi_stream_new_idle(void *source, const TsStreamSource *ops,
                              int64_t mark) {
  TsStream *s = stream_make(source, ops, mark, &ts_elem_array, 1);
  s->wanting = 0;
  return s;
}

TsStream *tsi_stream_new_of(void *source, const TsStreamSource *ops,
                            int64_t mark, const TsElemOps *chunk_ops) {
  TsStream *s = stream_make(source, ops, mark, chunk_ops, 0);
  // A body's connection is already armed for reading when its stream is made,
  // so `wanting` starts true there and the first read tells the source
  // nothing. These sources have not started: a `tee` reads nothing until a
  // branch is read and a transform's readable holds nobody up until it is
  // full, so the first read has to be the thing that says so.
  s->wanting = 0;
  return s;
}

void tsi_stream_hold(TsStream *s, void *holder, void (*drop)(void *holder)) {
  if (!s) return;
  s->holder = holder;
  s->holder_drop = drop;
}

int tsi_stream_disturbed(TsStream *s) { return s && s->disturbed; }

// Everything a stream is holding, in one buffer, for a reader that has to
// answer now rather than a chunk at a time. Only a stream whose source has
// finished can answer: one still being filled has nothing to say yet, and
// saying the wrong thing is worse than saying so.
char *tsi_stream_take_all(TsStream *s, int64_t *n) {
  *n = 0;
  // A stream whose source has finished, which includes one still holding what
  // it was given: `closing` is the source saying there is no more, and the
  // state does not follow until the queue has run out. Only a stream still
  // being filled has nothing to say.
  if (!s || (s->state == STREAM_OPEN && !s->closing)) return NULL;
  s->disturbed = 1;
  int64_t total = 0;
  for (StreamChunk *c = s->head; c; c = c->next) {
    total += ((TsArray *)c->value)->len;
  }
  char *out = malloc((size_t)total + 1);
  if (!out) return NULL;
  int64_t at = 0;
  while (s->head) {
    StreamChunk *c = s->head;
    s->head = c->next;
    TsArray *a = c->value;
    memcpy(out + at, a->data, (size_t)a->len);
    at += a->len;
    ts_array_drop(a);
    free(c);
  }
  s->tail = NULL;
  s->queued = 0;
  if (s->closing) {
    s->state = STREAM_CLOSED;
    settle_closed(s, NULL);
  }
  out[at] = 0;
  *n = at;
  return out;
}

// Whether a stream's source may still hand it more: the one case in which
// `tsi_stream_take_all` has nothing to say yet.
int tsi_stream_filling(TsStream *s) {
  return s && s->state == STREAM_OPEN && !s->closing;
}

int tsi_stream_wants(TsStream *s) {
  return s && s->state == STREAM_OPEN && !s->closing && s->queued < s->mark;
}

// The source is told only when the answer changes, because for an HTTP body
// telling it is an `epoll_ctl` and the common case is that nothing changed.
static void tell_source(TsStream *s) {
  if (!s->source || !s->ops || !s->ops->want) return;
  int on = tsi_stream_wants(s);
  if (on == s->wanting) return;
  s->wanting = on;
  s->ops->want(s->source, on);
}

void tsi_stream_detach(TsStream *s) {
  if (!s) return;
  s->source = NULL;
  s->ops = NULL;
}

int tsi_stream_push_value(TsStream *s, void *v, int64_t nbytes) {
  if (!s) return 0;
  if (s->state != STREAM_OPEN || s->closing) {
    if (v) s->chunk_ops->drop(v);
    return 0;
  }
  // A read already waiting takes this chunk without it ever being queued,
  // which is every chunk of a stream a program is keeping up with.
  if (s->pending) {
    TsPromise *waiting = s->pending;
    s->pending = NULL;
    tsi_promise_settle_ptr(waiting, v);
    // Settling does not consume the promise: the reference taken when the read
    // was parked is this one, and letting it go is what stops a stream leaking
    // a promise per chunk.
    ts_promise_drop(waiting);
    tell_source(s);
    return 1;
  }
  StreamChunk *c = calloc(1, sizeof *c);
  if (!c) {
    s->chunk_ops->drop(v);
    return 0;
  }
  c->value = v;
  c->size = s->count_bytes ? nbytes : 1;
  if (s->tail) s->tail->next = c;
  else s->head = c;
  s->tail = c;
  s->queued += c->size;
  tell_source(s);
  return 1;
}

int tsi_stream_push(TsStream *s, const char *p, int64_t n) {
  if (!s || s->state != STREAM_OPEN || s->closing) return 0;
  if (n <= 0) return 1;
  TsArray *a = ts_array_new(1, n, NULL);
  memcpy(a->data, p, (size_t)n);
  return tsi_stream_push_value(s, a, n);
}

void tsi_stream_close(TsStream *s) {
  if (!s || s->state != STREAM_OPEN || s->closing) return;
  s->closing = 1;
  s->source = NULL;
  s->ops = NULL;
  // Only once there is nothing left to hand over. A stream with chunks still
  // queued is still readable, which is what makes cancelling one of those
  // throw the rest away rather than do nothing.
  if (!s->head) {
    s->state = STREAM_CLOSED;
    if (s->pending) {
      TsPromise *waiting = s->pending;
      s->pending = NULL;
      tsi_promise_end(waiting);
      ts_promise_drop(waiting);
    }
    settle_closed(s, NULL);
  }
}

void tsi_stream_fail(TsStream *s, const char *message) {
  if (!s || s->state != STREAM_OPEN) return;
  s->state = STREAM_ERRORED;
  // Copied before the old one goes, so failing a stream with its own message
  // is not a read of what was just freed.
  char *owned = message ? strdup(message) : NULL;
  free(s->failure);
  s->failure = owned;
  s->source = NULL;
  s->ops = NULL;
  chunks_free(s);
  if (s->pending) {
    TsPromise *waiting = s->pending;
    s->pending = NULL;
    tsi_promise_settle_error(waiting, message);
    ts_promise_drop(waiting);
  }
  settle_closed(s, message);
}

// ------------------------------------------------------------ the surface

int32_t ts_stream_locked(TsStream *s) { return s ? s->locked : 0; }

// One chunk, or the end of the stream, as a promise and a question about
// whether that promise ended it. That is the pair `for await` already lowers
// to, written for an async generator and reused here unchanged: the loop asks
// `ts_stream_read` for a promise, awaits it, and asks `ts_stream_read_done`
// whether it was the last.
TsPromise *ts_stream_read(TsStream *s) {
  TsPromise *p = tsi_promise_for(s ? s->chunk_ops : &ts_elem_array);
  if (!s) {
    tsi_promise_end(p);
    return p;
  }
  s->disturbed = 1;
  if (s->state == STREAM_ERRORED) {
    tsi_promise_settle_error(p, s->failure ? s->failure : "the stream failed");
    return p;
  }
  if (s->head) {
    StreamChunk *c = s->head;
    s->head = c->next;
    if (!s->head) s->tail = NULL;
    s->queued -= c->size;
    void *v = c->value;
    free(c);
    if (!s->head && s->closing) {
      s->state = STREAM_CLOSED;
      settle_closed(s, NULL);
    }
    tsi_promise_settle_ptr(p, v);
    tell_source(s);
    maybe_pull(s);
    return p;
  }
  if (s->closing || s->state != STREAM_OPEN) {
    if (s->state == STREAM_OPEN) {
      s->state = STREAM_CLOSED;
      settle_closed(s, NULL);
    }
    tsi_promise_end(p);
    return p;
  }
  if (s->pending) {
    // Two reads outstanding at once is what the lock exists to make
    // impossible, so reaching here is a program that got past it.
    tsi_promise_settle_error(p, "the stream already has a read outstanding");
    return p;
  }
  s->pending = p;
  ts_promise_dup(p);
  tell_source(s);
  // A source of the program's own is asked here rather than told: it may
  // enqueue before it returns, and the read above is then already settled.
  maybe_pull(s);
  return p;
}

int32_t ts_stream_read_done(TsPromise *p) { return tsi_promise_ended(p); }

int64_t tsi_stream_queued(const TsStream *s) { return s ? s->queued : 0; }

// The consumer will not read the rest. Whatever is queued is dropped and the
// source is told, which for an HTTP body is what stops the connection reading
// one nobody wants.
TsPromise *ts_stream_cancel(TsStream *s) {
  TsPromise *deferred = NULL;
  if (s) s->disturbed = 1;
  if (s && s->state == STREAM_OPEN) {
    s->state = STREAM_CANCELLED;
    void *src = s->source;
    const TsStreamSource *ops = s->ops;
    s->source = NULL;
    s->ops = NULL;
    chunks_free(s);
    if (s->pending) {
      TsPromise *waiting = s->pending;
      s->pending = NULL;
      tsi_promise_end(waiting);
      ts_promise_drop(waiting);
    }
    settle_closed(s, NULL);
    // A source may have something to finish before the cancel is done. Only a
    // `tee` does today, and what it is waiting for is the other branch.
    if (src && ops && ops->cancel) deferred = ops->cancel(src);
    if (s->on_cancel) call0(s->on_cancel);
  }
  if (deferred) return deferred;
  TsPromise *p = tsi_promise_for_void();
  tsi_promise_settle_void(p);
  return p;
}

// The lock the specification requires, which `for await` takes for the length
// of the loop and gives back on the way out. Two consumers reading alternate
// chunks is a wrong answer rather than a missing feature, so the second one to
// ask is refused by name.
void ts_stream_lock(TsStream *s) {
  if (!s) return;
  if (s->locked) {
    tsi_throw_message("this ReadableStream is already locked to a reader");
  }
  s->locked = 1;
}

void ts_stream_unlock(TsStream *s) {
  if (s) s->locked = 0;
}

// `reader.closed`, which settles when the stream closes and rejects when it
// errors. One promise per stream, built on the first ask.
static TsPromise *stream_closed_promise(TsStream *s) {
  if (!s || s->state == STREAM_ERRORED) {
    TsPromise *p = tsi_promise_for_void();
    if (s) tsi_promise_settle_error(p, s->failure ? s->failure : "the stream failed");
    else tsi_promise_settle_void(p);
    return p;
  }
  if (s->state != STREAM_OPEN) {
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_settle_void(p);
    return p;
  }
  if (!s->closed) s->closed = tsi_promise_for_void();
  ts_promise_dup(s->closed);
  return s->closed;
}

// ---------------------------------------------------- a stream a program makes
//
// `new ReadableStream({ start, pull, cancel }, { highWaterMark })`. The
// underlying source is an object literal whose fields are functions, read at
// the call site: the compiler lowers each to a closure and hands the three
// over, so nothing here looks anything up by name and a field this does not
// have is an error there rather than a default.
//
// The controller a program enqueues through is this same object under a second
// type, which is what `Socket` and `Listener` are: nothing at run time tells
// them apart and what the split buys is that `controller.getReader()` does not
// compile.

// Ask the source for more, if it has somewhere to put it and is not already
// being asked. A `pull` enqueues before it returns, in which case the read
// that prompted it finds the chunk already there.
//
// It is called as what it is, a function answering nothing, and that is why
// `crates/tsllvm/src/api/stream.rs` declares it that way rather than as `Awaitable<Void>`.
// The awaitable is what `serve`'s handler uses and it works there because both
// its arms answer a pointer; `void` and `Promise<void>` do not agree about
// even that, so a source written one way and called the other reads a return
// register nobody wrote. An `async pull` is refused by name for the same
// reason, in `infer.rs`, rather than being called and hoped about.
//
// The lock is what makes one at a time enough: a reader may not have two reads
// outstanding, so a pull is never asked for while the last one's chunk is
// still on its way.
static void maybe_pull(TsStream *s) {
  if (!s->pull || s->pulling || !tsi_stream_wants(s)) return;
  s->pulling = 1;
  ts_stream_dup(s);
  call1(s->pull, s);
  s->pulling = 0;
  ts_stream_drop(s);
}

TsStream *ts_stream_new_from(void *start, void *pull, void *cancel, double mark,
                             const TsElemOps *chunk_ops) {
  int64_t hwm = mark > 0 ? (int64_t)mark : 1;
  TsStream *s = stream_make(NULL, NULL, hwm, chunk_ops, 0);
  if (pull) {
    ts_obj_dup(pull);
    s->pull = pull;
  }
  if (cancel) {
    ts_obj_dup(cancel);
    s->on_cancel = cancel;
  }
  if (start) {
    // Called before anything can read, which is what `start` is for: a source
    // that knows everything already enqueues it here and closes.
    call1(start, s);
  }
  return s;
}

// The controller, which is the stream under a second type.
//
// Enqueueing into a stream that is closed, cancelled or errored is a
// `TypeError` rather than a chunk quietly dropped: the standard says so, both
// engines do it, and a source that has got its own state wrong is worth
// stopping for.
void ts_controller_enqueue(TsStream *s, void *chunk) {
  if (!s || !chunk) return;
  if (s->state != STREAM_OPEN || s->closing) {
    tsi_throw_message("Invalid state: ReadableStream is already closed");
  }
  s->chunk_ops->dup(chunk);
  // One, because a stream a program made counts chunks: `count_bytes` is what
  // decides, and only a body ever sets it.
  tsi_stream_push_value(s, chunk, 1);
}

void ts_controller_close(TsStream *s) {
  if (s && (s->state != STREAM_OPEN || s->closing)) {
    tsi_throw_message("Invalid state: ReadableStream is already closed");
  }
  tsi_stream_close(s);
}

void ts_controller_error(TsStream *s, TsString *why) {
  tsi_stream_fail(s, why ? tsi_cstr(why) : "the stream was errored");
}

double ts_controller_desired(TsStream *s) {
  if (!s || s->state != STREAM_OPEN || s->closing) return 0;
  return (double)(s->mark - s->queued);
}

// ------------------------------------------------------------- the reader
//
// An object of its own rather than the stream under a second type, which is
// what `Socket` and `Listener` are and what this could have been. What the
// second object buys is the one thing that pattern cannot express: a reader
// that has given its lock back is finished, and using it again is a
// `TypeError` rather than a read that happens to work because the stream is
// the same object it always was. Getting that wrong is two consumers reading
// alternate chunks, which is a wrong answer rather than a missing feature.

typedef struct TsReader {
  int32_t rc;
  int32_t kind;
  int32_t released;
  int32_t pad;
  TsStream *stream;
} TsReader;

void ts_reader_dup(void *p) {
  TsReader *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("dup of a reader whose count is already negative", r);
  if (r->kind != TS_OBJ_READER)
    rc_fail("dup of a reader with a corrupt kind, probably already freed", r);
#endif
  r->rc++;
}

void ts_reader_drop(void *p) {
  TsReader *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("drop of a reader whose count is already negative", r);
  if (r->kind != TS_OBJ_READER)
    rc_fail("drop of a reader with a corrupt kind, probably already freed", r);
#endif
  if (--r->rc > 0) return;
  // A reader dropped without releasing leaves the stream locked, which is what
  // the specification says: the lock belongs to the reader and letting go of
  // the reader is not letting go of the lock.
  if (r->stream) ts_stream_drop(r->stream);
  ts_free(r, (int64_t)sizeof(TsReader));
}

TS_ELEM_OPS(ts_elem_reader, void, ts_reader_dup, ts_reader_drop);

TsReader *ts_stream_get_reader(TsStream *s) {
  ts_stream_lock(s);
  TsReader *r = ts_alloc((int64_t)sizeof(TsReader));
  memset(r, 0, sizeof *r);
  r->rc = 1;
  r->kind = TS_OBJ_READER;
  r->stream = s;
  if (s) ts_stream_dup(s);
  return r;
}

// The same pair `for await` uses, through the reader's lock. A released reader
// answers a rejected promise rather than the next chunk, which is what stops a
// handle that has been given up reading a stream somebody else now holds.
TsPromise *ts_reader_read(TsReader *r) {
  if (!r || r->released) {
    TsPromise *p = tsi_promise_for_array();
    tsi_promise_settle_error(
        p, "This ReadableStreamDefaultReader reader has been released and cannot be used to read from its previous owner stream");
    return p;
  }
  return ts_stream_read(r->stream);
}

int32_t ts_reader_read_done(TsPromise *p) { return tsi_promise_ended(p); }

void ts_reader_release(TsReader *r) {
  if (!r || r->released) return;
  r->released = 1;
  ts_stream_unlock(r->stream);
}

TsPromise *ts_reader_cancel(TsReader *r) {
  if (!r || r->released) {
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_settle_error(
        p, "This ReadableStreamDefaultReader reader has been released and cannot be used to cancel its previous owner stream");
    return p;
  }
  return ts_stream_cancel(r->stream);
}

TsPromise *ts_reader_closed(TsReader *r) {
  if (!r) return stream_closed_promise(NULL);
  if (r->released) {
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_settle_error(
        p, "This ReadableStreamDefaultReader reader has been released and cannot be used to monitor the closing of its previous owner stream");
    return p;
  }
  return stream_closed_promise(r->stream);
}

// ----------------------------------------------------------- the writable
//
// A sink is asked for one chunk at a time and `desiredSize` is what says
// whether it wants another, which is what `pipeTo` reads between two reads.
//
// A sink a program wrote answers nothing, exactly as a source's `pull` does and
// for exactly the same reason. With a synchronous sink the queue never holds
// anything: a write is the sink's call and the promise it answers has settled
// before it is handed back, which is what the standard says a stream with an
// empty queue does. An `async write` is a compile error naming it.

enum { WRITABLE_OPEN = 0, WRITABLE_CLOSED = 1, WRITABLE_ERRORED = 2 };

// A write the sink had no room for.
//
// This is what makes `await writer.write(chunk)` mean what the standard says
// it means. A transform whose readable half nobody is reading has no room, and
// a write into it settles when the room appears rather than now: a program
// that writes in a loop is held up by its own consumer, which is the whole
// point of a writable stream. Answering immediately instead would run away
// with memory on a program node holds still.
typedef struct WriteReq {
  void *chunk;
  TsPromise *p;
  struct WriteReq *next;
} WriteReq;

struct TsWritable {
  int32_t rc;
  int32_t kind;
  int32_t state;
  int32_t locked;
  int64_t mark;
  const TsElemOps *chunk_ops;
  // A sink the runtime owns, which is a transform's readable half. Released
  // through `sink_drop`, because the writable is the only thing holding it.
  void *sink;
  const TsWritableSink *sops;
  void (*sink_drop)(void *sink);
  // A sink a program wrote. Closures, so this takes a reference on each.
  void *on_write;
  void *on_close;
  void *on_abort;
  TsPromise *closed;
  // Writes the sink had no room for, oldest first, and the `ready` nobody can
  // be given until it does.
  WriteReq *wq_head;
  WriteReq *wq_tail;
  TsPromise *ready_p;
  // A `close` that arrived while writes were still parked. The standard says
  // it waits for them, so this is what it waits as.
  int32_t closing;
  int32_t flushing;
  TsPromise *close_p;
  // What to tell when the sink has room again. A `pipeTo` whose destination is
  // full has nothing else to wake it: the source is not the thing that changed.
  void (*on_room)(void *ctx);
  void *room_ctx;
  // Owned, for the reason the readable's is.
  char *failure;
};

static void writable_flush(TsWritable *w);

void ts_writable_dup(void *p) {
  TsWritable *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("dup of a writable whose count is already negative", w);
  if (w->kind != TS_OBJ_WRITABLE)
    rc_fail("dup of a writable with a corrupt kind, probably already freed", w);
#endif
  w->rc++;
}

static void writable_settle_closed(TsWritable *w, const char *why) {
  if (!w->closed) return;
  TsPromise *p = w->closed;
  w->closed = NULL;
  if (why) tsi_promise_settle_error(p, why);
  else tsi_promise_settle_void(p);
  ts_promise_drop(p);
}

void ts_writable_drop(void *p) {
  TsWritable *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("drop of a writable whose count is already negative", w);
  if (w->kind != TS_OBJ_WRITABLE)
    rc_fail("drop of a writable with a corrupt kind, probably already freed", w);
#endif
  if (--w->rc > 0) return;
  writable_settle_closed(w, NULL);
  // A write still parked when the stream goes is released rather than
  // rejected. Rejecting a promise nobody is left to await is a fatal unhandled
  // rejection, and the only way to reach here with one parked is a program
  // that let go of both the writer and the stream.
  while (w->wq_head) {
    WriteReq *r = w->wq_head;
    w->wq_head = r->next;
    if (r->chunk) w->chunk_ops->drop(r->chunk);
    ts_promise_drop(r->p);
    free(r);
  }
  w->wq_tail = NULL;
  if (w->ready_p) ts_promise_drop(w->ready_p);
  if (w->close_p) ts_promise_drop(w->close_p);
  if (w->on_write) ts_closure_drop(w->on_write);
  if (w->on_close) ts_closure_drop(w->on_close);
  if (w->on_abort) ts_closure_drop(w->on_abort);
  if (w->sink_drop) w->sink_drop(w->sink);
  free(w->failure);
  ts_free(w, (int64_t)sizeof(TsWritable));
}

TS_ELEM_OPS(ts_elem_writable, void, ts_writable_dup, ts_writable_drop);

TsWritable *tsi_writable_new(void *sink, const TsWritableSink *ops,
                             const TsElemOps *chunk_ops) {
  TsWritable *w = ts_alloc((int64_t)sizeof(TsWritable));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WRITABLE;
  w->mark = 1;
  w->chunk_ops = chunk_ops;
  w->sink = sink;
  w->sops = ops;
  return w;
}

// The sink is the writable's to free, which is what a sink nobody else holds
// needs: `tsi_stream_hold` is the same seam on the readable side, and until
// this existed only a transform set the field and it did that from inside this
// file.
void tsi_writable_hold(TsWritable *w, void (*sink_drop)(void *sink)) {
  if (w) w->sink_drop = sink_drop;
}

int tsi_writable_wants(TsWritable *w) {
  if (!w || w->state != WRITABLE_OPEN) return 0;
  if (w->sops && w->sops->wants) return w->sops->wants(w->sink);
  return 1;
}

// The sink has room again, which is the only thing that can restart either of
// the two that stop when it has none: a parked write and a `pipeTo`.
static void writable_room(TsWritable *w) {
  if (!w) return;
  writable_flush(w);
  if (w->on_room) w->on_room(w->room_ctx);
}

// The sink has room again, said from outside. A sink whose writes finish on
// another thread is the case: nothing inside this file knows when one lands,
// and what is waiting on it is a parked write and a `pipeTo`.
void tsi_writable_room(TsWritable *w) { writable_room(w); }

// Hand the sink as much of what is parked as it will take, then settle
// whatever that unblocked.
//
// Re-entrant, because giving the sink a chunk is what makes room appear
// somewhere else: a transform's write pushes into its readable, a read of that
// readable says so, and the way back is through here. The guard is what stops
// the second pass walking a queue the first is in the middle of.
static void writable_flush(TsWritable *w) {
  if (w->flushing) return;
  w->flushing = 1;
  while (w->wq_head && w->state == WRITABLE_OPEN && tsi_writable_wants(w)) {
    WriteReq *r = w->wq_head;
    w->wq_head = r->next;
    if (!w->wq_head) w->wq_tail = NULL;
    int ok = tsi_writable_write(w, r->chunk);
    if (ok) tsi_promise_settle_void(r->p);
    else {
      tsi_promise_settle_error(
          r->p, w->failure ? w->failure : "the stream would not take the chunk");
    }
    ts_promise_drop(r->p);
    free(r);
  }
  // Anything still parked when the stream ends is refused rather than left
  // pending. A promise nobody will ever settle is a program that stops with
  // nothing said.
  if (w->state != WRITABLE_OPEN) {
    while (w->wq_head) {
      WriteReq *r = w->wq_head;
      w->wq_head = r->next;
      if (r->chunk) w->chunk_ops->drop(r->chunk);
      tsi_promise_settle_error(
          r->p, w->failure ? w->failure : "the stream is closed");
      ts_promise_drop(r->p);
      free(r);
    }
    w->wq_tail = NULL;
  }
  if (w->ready_p && (w->state != WRITABLE_OPEN || tsi_writable_wants(w))) {
    TsPromise *p = w->ready_p;
    w->ready_p = NULL;
    if (w->state == WRITABLE_ERRORED) {
      tsi_promise_settle_error(p, w->failure ? w->failure : "the stream is errored");
    } else {
      tsi_promise_settle_void(p);
    }
    ts_promise_drop(p);
  }
  if (w->closing && !w->wq_head) {
    w->closing = 0;
    // The close settles when the *sink*'s close has finished, which
    // `tsi_writable_closed` is what says: a file sink is still writing on a
    // pool thread when it is asked.
    tsi_writable_finish(w);
  }
  w->flushing = 0;
}

int tsi_writable_write(TsWritable *w, void *chunk) {
  if (!w) return 0;
  if (w->state != WRITABLE_OPEN) {
    if (chunk) w->chunk_ops->drop(chunk);
    return 0;
  }
  if (w->sops && w->sops->write) {
    int ok = w->sops->write(w->sink, chunk);
    w->chunk_ops->drop(chunk);
    if (!ok) tsi_writable_fail(w, "the transform's readable side is closed");
    return ok;
  }
  // The sink borrows the chunk and the controller, which is this writable
  // under a second type.
  if (w->on_write) call2(w->on_write, chunk, w);
  w->chunk_ops->drop(chunk);
  return w->state == WRITABLE_OPEN;
}

void tsi_writable_finish(TsWritable *w) {
  if (!w || w->state != WRITABLE_OPEN) return;
  w->state = WRITABLE_CLOSED;
  // A sink whose close is not finished when it returns says so, and calls
  // `tsi_writable_closed` when it is. Everything else here has always been
  // synchronous and answers one.
  int done = 1;
  if (w->sops && w->sops->close) done = w->sops->close(w->sink);
  else if (w->on_close) call0(w->on_close);
  if (done) tsi_writable_closed(w, NULL);
}

void tsi_writable_closed(TsWritable *w, const char *why) {
  if (!w) return;
  writable_settle_closed(w, why);
  if (!w->close_p) return;
  TsPromise *p = w->close_p;
  w->close_p = NULL;
  if (why) tsi_promise_settle_error(p, why);
  else tsi_promise_settle_void(p);
  ts_promise_drop(p);
}

void tsi_writable_fail(TsWritable *w, const char *why) {
  if (!w || w->state != WRITABLE_OPEN) return;
  w->state = WRITABLE_ERRORED;
  char *owned = why ? strdup(why) : NULL;
  free(w->failure);
  w->failure = owned;
  if (w->sops && w->sops->abort) w->sops->abort(w->sink, why);
  else if (w->on_abort) call0(w->on_abort);
  tsi_writable_closed(w, why);
  writable_flush(w);
}

// `new WritableStream({ start, write, close, abort }, { highWaterMark })`. The
// mark is kept for `desiredSize` alone: a synchronous sink never queues, so
// there is nothing for it to bound.
TsWritable *ts_writable_new_from(void *start, void *write, void *close,
                                 void *abort, double mark,
                                 const TsElemOps *chunk_ops) {
  TsWritable *w = tsi_writable_new(NULL, NULL, chunk_ops);
  w->mark = mark > 0 ? (int64_t)mark : 1;
  if (write) {
    ts_obj_dup(write);
    w->on_write = write;
  }
  if (close) {
    ts_obj_dup(close);
    w->on_close = close;
  }
  if (abort) {
    ts_obj_dup(abort);
    w->on_abort = abort;
  }
  if (start) call1(start, w);
  return w;
}

int32_t ts_writable_locked(TsWritable *w) { return w ? w->locked : 0; }

void ts_writable_lock(TsWritable *w) {
  if (!w) return;
  if (w->locked) {
    tsi_throw_message("this WritableStream is already locked to a writer");
  }
  w->locked = 1;
}

void ts_writable_unlock(TsWritable *w) {
  if (w) w->locked = 0;
}

// What the standard answers for every operation on a writable that has reached
// a terminal state, and it is one sentence for all of them: a close on a
// closed stream, a close on an aborted one, and a write to either. `name` is
// what tells a program which error it caught, there being one `Error` class
// here, and node answers a `TypeError` for each.
static TsPromise *writable_invalid(TsPromise *p) {
  static const char *why = "Invalid state: WritableStream is closed";
  void *err = tsi_error_named("TypeError", why);
  if (err) tsi_promise_reject_owned(p, err);
  else tsi_promise_settle_error(p, why);
  return p;
}

// What both spellings of a close settle on: whatever the sink has not taken
// yet, and then the sink's own close. A close behind parked writes waits for
// them, which is what the standard says and what makes closing a transform
// nobody is reading yet mean the same here as it does there; a close in front
// of a sink still writing waits for that, which is what a file needs.
static TsPromise *writable_close_with(TsWritable *s, TsPromise *p) {
  if (s && s->state == WRITABLE_OPEN) {
    if (s->close_p) {
      tsi_promise_settle_error(p, "Cannot close a stream that is already closing");
      return p;
    }
    s->closing = 1;
    s->close_p = p;
    ts_promise_dup(p);
    writable_flush(s);
    return p;
  }
  // One that has already reached a terminal state is the standard's error
  // rather than a second close. This used to resolve, so `await w.close()`
  // twice said nothing where node rejects both times over.
  return writable_invalid(p);
}

TsPromise *ts_writable_close(TsWritable *w) {
  TsPromise *p = tsi_promise_for_void();
  if (w && w->locked) {
    tsi_promise_settle_error(p, "Cannot close a locked stream");
    return p;
  }
  return writable_close_with(w, p);
}

TsPromise *ts_writable_abort(TsWritable *w) {
  TsPromise *p = tsi_promise_for_void();
  if (w && w->locked) {
    tsi_promise_settle_error(p, "Cannot abort a locked stream");
    return p;
  }
  tsi_writable_fail(w, "the stream was aborted");
  tsi_promise_settle_void(p);
  return p;
}

// The controller, which is the writable under a second type. `error` is the
// one member the standard gives it that this can answer; `signal` is an
// `AbortSignal` the runtime would have to raise, and it is declared and not
// built.
void ts_wcontroller_error(TsWritable *w, TsString *why) {
  tsi_writable_fail(w, why ? tsi_cstr(why) : "the stream was errored");
}

// ------------------------------------------------------------- the writer

typedef struct TsWriter {
  int32_t rc;
  int32_t kind;
  int32_t released;
  int32_t pad;
  TsWritable *stream;
} TsWriter;

void ts_writer_dup(void *p) {
  TsWriter *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("dup of a writer whose count is already negative", w);
  if (w->kind != TS_OBJ_WRITER)
    rc_fail("dup of a writer with a corrupt kind, probably already freed", w);
#endif
  w->rc++;
}

void ts_writer_drop(void *p) {
  TsWriter *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("drop of a writer whose count is already negative", w);
  if (w->kind != TS_OBJ_WRITER)
    rc_fail("drop of a writer with a corrupt kind, probably already freed", w);
#endif
  if (--w->rc > 0) return;
  if (w->stream) ts_writable_drop(w->stream);
  ts_free(w, (int64_t)sizeof(TsWriter));
}

TS_ELEM_OPS(ts_elem_writer, void, ts_writer_dup, ts_writer_drop);

TsWriter *ts_writable_get_writer(TsWritable *s) {
  ts_writable_lock(s);
  TsWriter *w = ts_alloc((int64_t)sizeof(TsWriter));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WRITER;
  w->stream = s;
  if (s) ts_writable_dup(s);
  return w;
}

// A released writer is finished with, exactly as a released reader is: the
// handle is refused rather than quietly working because the stream is the same
// object it always was.
static TsPromise *writer_released(const char *what) {
  TsPromise *p = tsi_promise_for_void();
  tsi_promise_settle_error(p, what);
  return p;
}

TsPromise *ts_writer_write(TsWriter *w, void *chunk) {
  if (!w || w->released) {
    return writer_released("Cannot write to a stream using a released writer");
  }
  TsPromise *p = tsi_promise_for_void();
  TsWritable *s = w->stream;
  if (!s || s->state == WRITABLE_ERRORED) {
    tsi_promise_settle_error(
        p, s && s->failure ? s->failure : "the stream is errored");
    return p;
  }
  if (s->state != WRITABLE_OPEN || s->closing) {
    return writable_invalid(p);
  }
  // Parked and then flushed rather than written here, because whether the sink
  // has room is not this call's to decide: the flush is the one place that
  // knows, and it is also where the room appearing later arrives.
  WriteReq *r = calloc(1, sizeof *r);
  if (!r) trap("out of memory writing to a stream");
  if (chunk) s->chunk_ops->dup(chunk);
  r->chunk = chunk;
  r->p = p;
  ts_promise_dup(p);
  if (s->wq_tail) s->wq_tail->next = r;
  else s->wq_head = r;
  s->wq_tail = r;
  writable_flush(s);
  return p;
}

TsPromise *ts_writer_close(TsWriter *w) {
  if (!w || w->released) {
    return writer_released("Cannot close a stream using a released writer");
  }
  return writable_close_with(w->stream, tsi_promise_for_void());
}

TsPromise *ts_writer_abort(TsWriter *w) {
  if (!w || w->released) {
    return writer_released("Cannot abort a stream using a released writer");
  }
  TsPromise *p = tsi_promise_for_void();
  tsi_writable_fail(w->stream, "the stream was aborted");
  tsi_promise_settle_void(p);
  return p;
}

void ts_writer_release(TsWriter *w) {
  if (!w || w->released) return;
  w->released = 1;
  ts_writable_unlock(w->stream);
}

// How much the sink has room for. A synchronous sink never queues, so this is
// the whole of the mark while there is room and zero once there is not, which
// is the standard's answer for an empty queue.
double ts_writer_desired(TsWriter *w) {
  if (!w || w->released || !w->stream) return 0;
  TsWritable *s = w->stream;
  if (s->state != WRITABLE_OPEN) return 0;
  int64_t parked = 0;
  for (WriteReq *r = s->wq_head; r; r = r->next) parked++;
  return (double)(s->mark - parked);
}

// Settles when the sink has room, which for a sink that takes everything is
// now and for a transform nobody is reading is when somebody does.
TsPromise *ts_writer_ready(TsWriter *w) {
  if (!w || w->released) {
    return writer_released(
        "Cannot use a released writer to monitor the readiness of its previous owner stream");
  }
  TsWritable *s = w->stream;
  if (s && s->state == WRITABLE_ERRORED) {
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_settle_error(p, s->failure ? s->failure : "the stream is errored");
    return p;
  }
  if (!s || s->state != WRITABLE_OPEN || (!s->wq_head && tsi_writable_wants(s))) {
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_settle_void(p);
    return p;
  }
  if (!s->ready_p) s->ready_p = tsi_promise_for_void();
  ts_promise_dup(s->ready_p);
  return s->ready_p;
}

TsPromise *ts_writer_closed(TsWriter *w) {
  if (!w || w->released) {
    return writer_released(
        "Cannot use a released writer to monitor the closing of its previous owner stream");
  }
  TsWritable *s = w->stream;
  if (!s || s->state == WRITABLE_CLOSED) {
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_settle_void(p);
    return p;
  }
  if (s->state == WRITABLE_ERRORED) {
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_settle_error(p, s->failure ? s->failure : "the stream is errored");
    return p;
  }
  if (!s->closed) s->closed = tsi_promise_for_void();
  ts_promise_dup(s->closed);
  return s->closed;
}

// ----------------------------------------------------------- the transform
//
// One of each back to back: chunks written into the writable half come out of
// the readable half, whatever the transformer did with them on the way.
//
// The controller a transformer enqueues through is the readable half under a
// second type, which is what makes `TransformStreamDefaultController` need no
// object of its own: `enqueue`, `error` and `desiredSize` are the readable
// controller's, and `terminate` is its `close`.
//
// Ownership runs one way and there is no cycle in it. A `TransformStream` holds
// its two halves; the writable holds the sink below, which holds the readable.
// Nothing points back up, so dropping the pair leaves whichever half the
// program kept working on its own. The readable's own `source` is that sink,
// borrowed, and the sink detaches it before it goes.

enum {
  TRANSFORM_FN = 0,
  TRANSFORM_DECODE = 1,
  TRANSFORM_ENCODE = 2,
  // A codec somebody else owns: bytes in, bytes out, and three function
  // pointers. `CompressionStream` is the one, and the indirection is what
  // keeps zlib off the path of every program that touches a stream.
  TRANSFORM_CODEC = 3,
};

typedef struct {
  int32_t mode;
  TsStream *out;
  // Borrowed: the writable owns this sink, so the pointer back to it can never
  // outlive what it points at.
  TsWritable *owner;
  void *on_transform;
  void *on_flush;
  // The `TextDecoder` a `TextDecoderStream` is, which carries the state a
  // chunked decode needs between calls: an incomplete sequence at the end of
  // one chunk is held back until the next one brings the rest.
  void *coder;
  // The same for a codec this file knows nothing about: its state and the
  // three steps over it.
  const TsCodecOps *codec;
  void *codec_ctx;
} TransformSink;

// A codec's answer, enqueued. An empty array is nothing at all, which is what
// a chunk that compressed to nothing is: `Z_NO_FLUSH` holds bytes back until
// there is a block worth writing.
static int codec_push(TransformSink *t, TsArray *a) {
  if (!a) return 1;
  if (a->len == 0) {
    ts_array_drop(a);
    return 1;
  }
  return tsi_stream_push_value(t->out, a, a->len);
}

static int transform_write(void *sink, void *chunk) {
  TransformSink *t = sink;
  switch (t->mode) {
    case TRANSFORM_DECODE: {
      TsString *s = ts_decoder_decode(t->coder, chunk, 1);
      // A chunk that was all continuation bytes decodes to nothing, and the
      // standard says nothing is enqueued for it.
      if (s && s->len == 0) {
        ts_str_drop(s);
        return 1;
      }
      return tsi_stream_push_value(t->out, s, 1);
    }
    case TRANSFORM_ENCODE: {
      TsArray *a = ts_encode_utf8(chunk);
      if (a && a->len == 0) {
        ts_array_drop(a);
        return 1;
      }
      return tsi_stream_push_value(t->out, a, a ? a->len : 0);
    }
    case TRANSFORM_CODEC: {
      // The chunk is borrowed, as it is in every arm here: the writable drops
      // it after this returns.
      const char *why = NULL;
      TsArray *a = t->codec->step(t->codec_ctx, chunk, &why);
      if (!a) {
        tsi_stream_fail(t->out, why ? why : "the codec failed");
        return 0;
      }
      return codec_push(t, a);
    }
    default:
      if (t->on_transform) call2(t->on_transform, chunk, t->out);
      // A transformer that terminated or errored its readable half has ended
      // the writable one too, which is what the standard says and what makes
      // the next write a rejected promise rather than a chunk into nothing.
      return t->out->state == STREAM_OPEN && !t->out->closing;
  }
}

static int transform_close(void *sink) {
  TransformSink *t = sink;
  if (t->mode == TRANSFORM_DECODE) {
    // The final call, which is what turns an incomplete sequence held back
    // from the last chunk into the replacement character the standard says.
    TsString *s = ts_decoder_decode(t->coder, NULL, 0);
    if (s && s->len > 0) tsi_stream_push_value(t->out, s, 1);
    else if (s) ts_str_drop(s);
  } else if (t->mode == TRANSFORM_CODEC) {
    const char *why = NULL;
    TsArray *a = t->codec->finish(t->codec_ctx, &why);
    if (!a) {
      tsi_stream_fail(t->out, why ? why : "the codec failed");
      return 1;
    }
    codec_push(t, a);
  } else if (t->on_flush) {
    call1(t->on_flush, t->out);
  }
  tsi_stream_close(t->out);
  // Nothing of a transform's close outlives the call: pushing into its
  // readable half is the whole of it.
  return 1;
}

static void transform_abort(void *sink, const char *why) {
  TransformSink *t = sink;
  tsi_stream_fail(t->out, why ? why : "the transform was aborted");
}

static int transform_wants(void *sink) {
  TransformSink *t = sink;
  return tsi_stream_wants(t->out);
}

static const TsWritableSink transform_ops = {transform_write, transform_close,
                                             transform_abort, transform_wants};

// The readable half telling the writable half that it has room, which is what
// carries backpressure across a transform: a `pipeThrough` whose consumer has
// stopped reading stops reading its own source.
static void transform_readable_want(void *source, int on) {
  TransformSink *t = source;
  if (on) writable_room(t->owner);
}

static TsPromise *transform_readable_cancel(void *source) {
  TransformSink *t = source;
  tsi_writable_fail(t->owner, "the transform's readable side was cancelled");
  return NULL;
}

static const TsStreamSource transform_readable_source = {
    transform_readable_want, transform_readable_cancel};

static void transform_sink_drop(void *sink) {
  TransformSink *t = sink;
  if (t->out) {
    // The sink is going, so the readable may no longer reach back to it.
    tsi_stream_detach(t->out);
    ts_stream_drop(t->out);
  }
  if (t->on_transform) ts_closure_drop(t->on_transform);
  if (t->on_flush) ts_closure_drop(t->on_flush);
  if (t->coder) ts_coder_drop(t->coder);
  if (t->codec) t->codec->drop(t->codec_ctx);
  free(t);
}

struct TsTransform {
  int32_t rc;
  int32_t kind;
  int32_t pad0;
  int32_t pad1;
  TsStream *readable;
  TsWritable *writable;
};

void ts_transform_dup(void *p) {
  TsTransform *t = p;
  if (!t || t->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (t->rc < 0) rc_fail("dup of a transform whose count is already negative", t);
  if (t->kind != TS_OBJ_TRANSFORM)
    rc_fail("dup of a transform with a corrupt kind, probably already freed", t);
#endif
  t->rc++;
}

void ts_transform_drop(void *p) {
  TsTransform *t = p;
  if (!t || t->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (t->rc < 0) rc_fail("drop of a transform whose count is already negative", t);
  if (t->kind != TS_OBJ_TRANSFORM)
    rc_fail("drop of a transform with a corrupt kind, probably already freed", t);
#endif
  if (--t->rc > 0) return;
  if (t->readable) ts_stream_drop(t->readable);
  if (t->writable) ts_writable_drop(t->writable);
  ts_free(t, (int64_t)sizeof(TsTransform));
}

TS_ELEM_OPS(ts_elem_transform, void, ts_transform_dup, ts_transform_drop);

static TsTransform *transform_make(int mode, void *on_transform, void *on_flush,
                                   void *coder, const TsElemOps *out_ops,
                                   const TsElemOps *in_ops, int64_t mark) {
  TransformSink *sink = calloc(1, sizeof *sink);
  if (!sink) trap("out of memory building a TransformStream");
  sink->mode = mode;
  sink->out = tsi_stream_new_of(sink, &transform_readable_source, mark, out_ops);
  sink->on_transform = on_transform;
  sink->on_flush = on_flush;
  sink->coder = coder;

  TsTransform *t = ts_alloc((int64_t)sizeof(TsTransform));
  memset(t, 0, sizeof *t);
  t->rc = 1;
  t->kind = TS_OBJ_TRANSFORM;
  t->readable = sink->out;
  ts_stream_dup(t->readable);
  t->writable = tsi_writable_new(sink, &transform_ops, in_ops);
  t->writable->sink_drop = transform_sink_drop;
  sink->owner = t->writable;
  return t;
}

TsTransform *ts_transform_new_from(void *start, void *transform, void *flush,
                                   double mark, const TsElemOps *in_ops,
                                   const TsElemOps *out_ops) {
  int64_t hwm = mark > 0 ? (int64_t)mark : 1;
  if (transform) ts_obj_dup(transform);
  if (flush) ts_obj_dup(flush);
  TsTransform *t = transform_make(TRANSFORM_FN, transform, flush, NULL, out_ops,
                                  in_ops, hwm);
  if (start) call1(start, t->readable);
  return t;
}

// `new TextDecoderStream(label, { fatal, ignoreBOM })`, which is the decoder
// already in `runtime/encoding.c` with the chunked path it already carries
// turned on. The readable half is a stream of strings, which is why a stream
// holds the counting pair for its chunk rather than assuming bytes.
TsTransform *ts_decoder_stream_new(TsString *label, int32_t fatal,
                                   int32_t ignore_bom) {
  void *coder = ts_decoder_new(label, fatal, ignore_bom);
  return transform_make(TRANSFORM_DECODE, NULL, NULL, coder, &ts_elem_str,
                        &ts_elem_array, 1);
}

TsTransform *ts_encoder_stream_new(void) {
  void *coder = ts_encoder_new();
  return transform_make(TRANSFORM_ENCODE, NULL, NULL, coder, &ts_elem_array,
                        &ts_elem_str, 1);
}

TsTransform *tsi_transform_new_codec(const TsCodecOps *ops, void *ctx) {
  TsTransform *t = transform_make(TRANSFORM_CODEC, NULL, NULL, NULL,
                                  &ts_elem_array, &ts_elem_array, 1);
  TransformSink *sink = (TransformSink *)t->writable->sink;
  sink->codec = ops;
  sink->codec_ctx = ctx;
  return t;
}

TsStream *tsi_transform_readable(TsTransform *t) { return t ? t->readable : NULL; }
TsWritable *tsi_transform_writable(TsTransform *t) { return t ? t->writable : NULL; }

TsStream *ts_transform_readable(TsTransform *t) {
  if (!t) return NULL;
  ts_stream_dup(t->readable);
  return t->readable;
}

TsWritable *ts_transform_writable(TsTransform *t) {
  if (!t) return NULL;
  ts_writable_dup(t->writable);
  return t->writable;
}

// The encoding streams under the same two accessors, because they are the same
// object: a `TextDecoderStream` is a transform whose transformer is a decoder.
TsString *ts_transform_encoding(TsTransform *t) {
  TransformSink *sink = t ? (TransformSink *)t->writable->sink : NULL;
  if (sink && sink->coder) return ts_coder_encoding(sink->coder);
  return ts_str_new_lit("utf-8");
}

int32_t ts_transform_fatal(TsTransform *t) {
  TransformSink *sink = t ? (TransformSink *)t->writable->sink : NULL;
  return sink && sink->coder ? ts_coder_fatal(sink->coder) : 0;
}

int32_t ts_transform_ignore_bom(TsTransform *t) {
  TransformSink *sink = t ? (TransformSink *)t->writable->sink : NULL;
  return sink && sink->coder ? ts_coder_ignore_bom(sink->coder) : 0;
}

// --------------------------------------------------------------------- tee
//
// Two branches over one source, which is the one piece of this that needs no
// type of its own: both branches are `ReadableStream`s and what is between
// them is machinery neither can see.
//
// A chunk goes to both branches as the same object rather than as two copies,
// which is what the standard says and what a counted value makes free. The
// source is read only when at least one branch has room, so a branch nobody
// reads does not pull the whole stream into memory; what that costs instead is
// that a branch nobody reads holds the other one up, which is the trade the
// standard makes as well.

typedef struct TsTee TsTee;

typedef struct {
  TsTee *tee;
  int32_t which;
} TeeSide;

struct TsTee {
  int32_t refs;
  int32_t reading;
  int32_t cancelled[2];
  // Borrowed. A branch tells the tee it has gone through its holder, which is
  // what clears this.
  TsStream *branch[2];
  TsStream *source;
  const TsElemOps *chunk_ops;
  // What both branches' cancels settle with, once both have given up.
  TsPromise *cancel_p;
  TeeSide side[2];
};

static void tee_pump(TsTee *t);

static void tee_release(TsTee *t) {
  if (--t->refs > 0) return;
  if (t->source) ts_stream_drop(t->source);
  if (t->cancel_p) ts_promise_drop(t->cancel_p);
  free(t);
}

static void tee_side_release(void *p) {
  TeeSide *side = p;
  TsTee *t = side->tee;
  t->branch[side->which] = NULL;
  tee_release(t);
}

static void tee_want(void *p, int on) {
  TeeSide *side = p;
  if (on) tee_pump(side->tee);
}

// A branch giving up, which is not the same as the tee giving up: the source
// is still being read for the other branch until it gives up too, and the
// standard settles the cancel only once both have. One promise serves both
// branches, because there is only one thing either of them is waiting for.
static TsPromise *tee_cancel(void *p) {
  TeeSide *side = p;
  TsTee *t = side->tee;
  t->cancelled[side->which] = 1;
  if (!t->cancel_p) t->cancel_p = tsi_promise_for_void();
  TsPromise *out = t->cancel_p;
  ts_promise_dup(out);
  if (t->cancelled[0] && t->cancelled[1]) {
    if (t->source) {
      TsPromise *done = ts_stream_cancel(t->source);
      ts_promise_drop(done);
    }
    tsi_promise_settle_void(out);
  }
  return out;
}

static void tee_settle_cancel(TsTee *t);

// Both branches' cancels are done, whatever made them done. The standard has
// two ways in: both branches giving up, and the source running out while one
// of them already had, which is what makes `await branch.cancel()` on a stream
// that then finishes settle rather than wait for a second cancel nobody wrote.
static void tee_settle_cancel(TsTee *t) {
  if (!t->cancel_p) return;
  tsi_promise_settle_void(t->cancel_p);
}

static const TsStreamSource tee_source = {tee_want, tee_cancel};

typedef struct {
  TsTee *tee;
  TsPromise *promise;
} TeePull;

static void tee_pull_drop(void *p) {
  TeePull *w = p;
  ts_promise_drop(w->promise);
  tee_release(w->tee);
  free(w);
}

static void tee_chunk(void *ctx) {
  TeePull *w = ctx;
  TsTee *t = w->tee;
  t->reading = 0;
  // The state and not whether it settled, for the reason `pipe_chunk` gives:
  // a source that failed left both branches open with nothing coming.
  if (tsi_promise_state(w->promise) == 2) {
    for (int i = 0; i < 2; i++) {
      if (t->branch[i]) tsi_stream_fail(t->branch[i], "the stream failed");
    }
    return;
  }
  if (ts_stream_read_done(w->promise)) {
    for (int i = 0; i < 2; i++) {
      if (t->branch[i]) tsi_stream_close(t->branch[i]);
    }
    // A branch that gave up while the other was still reading has been waiting
    // for the other to give up too. The source running out ends the wait, and
    // the standard says so explicitly rather than leaving it pending.
    if (t->cancelled[0] || t->cancelled[1]) tee_settle_cancel(t);
    return;
  }
  uint64_t bits = ts_promise_take_value(w->promise);
  void *v = NULL;
  memcpy(&v, &bits, sizeof v);
  if (!v) return;
  // The same chunk object to both branches rather than two copies. The
  // reference this took goes to the first that takes it; the second gets one of
  // its own.
  int handed = 0;
  for (int i = 0; i < 2; i++) {
    if (!t->branch[i] || t->cancelled[i]) continue;
    if (handed) t->chunk_ops->dup(v);
    if (tsi_stream_push_value(t->branch[i], v, 1)) handed = 1;
  }
  if (!handed) t->chunk_ops->drop(v);
  tee_pump(t);
}

static void tee_pump(TsTee *t) {
  if (t->reading || !t->source) return;
  int wanted = 0;
  for (int i = 0; i < 2; i++) {
    if (t->branch[i] && !t->cancelled[i] && tsi_stream_wants(t->branch[i]))
      wanted = 1;
  }
  if (!wanted) return;
  TeePull *w = calloc(1, sizeof *w);
  if (!w) trap("out of memory reading a teed stream");
  t->reading = 1;
  t->refs++;
  w->tee = t;
  w->promise = ts_stream_read(t->source);
  tsi_promise_continue(w->promise, tee_chunk, w, tee_pull_drop);
}

// Two branches, in an array of two, because a tuple is a layout the compiler
// lays out and the runtime does not know: `crates/tsllvm/build.rs` reads the two out and
// builds the pair the standard's signature promises.
TsArray *ts_stream_tee(TsStream *s) {
  ts_stream_lock(s);
  TsTee *t = calloc(1, sizeof *t);
  if (!t) trap("out of memory teeing a stream");
  t->refs = 2;
  t->source = s;
  t->chunk_ops = s->chunk_ops;
  ts_stream_dup(s);
  TsArray *out = ts_array_new(TS_PTR, 2, &ts_elem_stream);
  for (int i = 0; i < 2; i++) {
    t->side[i].tee = t;
    t->side[i].which = i;
    TsStream *b = tsi_stream_new_of(&t->side[i], &tee_source, 1, s->chunk_ops);
    tsi_stream_hold(b, &t->side[i], tee_side_release);
    t->branch[i] = b;
    ts_store_ptr(out->data + (size_t)i * (size_t)TS_PTR, b);
  }
  return out;
}

// ------------------------------------------------------------------ piping
//
// A read, a write, and the next read only once the sink has taken the last one.
// That last clause is the whole of the backpressure: a sink that is behind
// holds the source up rather than being handed what it has not asked for, and
// `writable_room` is how it says it is ready again.

typedef struct {
  int32_t refs;
  int32_t running;
  int32_t finished;
  int32_t pad;
  TsStream *src;
  TsWritable *dst;
  // NULL for a `pipeThrough`, which has nowhere to put a rejection: a failure
  // reaches the program through the readable half, which is where it is
  // looking. A promise nobody holds and nobody handles would be a fatal
  // unhandled rejection instead.
  TsPromise *done;
  // Whether the destination's own close is what settles `done`. The standard
  // says a `pipeTo` fulfils once the sink's close algorithm has completed, and
  // a file's has not when it is asked: `stat` after an awaited `pipeTo` was
  // three chunks short of the file.
  int handed_over;
} TsPipe;

// The read in flight. It is a struct of its own rather than a field on the
// pipe because the next pump starts before the last step's drop runs, and a
// field would have been overwritten by then: what got released would be the
// read that had just begun.
typedef struct {
  TsPipe *pipe;
  TsPromise *promise;
} PipeStep;

static void pipe_pump(TsPipe *p);

static void pipe_release(TsPipe *p) {
  if (--p->refs > 0) return;
  if (p->src) ts_stream_drop(p->src);
  if (p->dst) ts_writable_drop(p->dst);
  if (p->done) ts_promise_drop(p->done);
  free(p);
}

static void pipe_step_drop(void *ctx) {
  PipeStep *st = ctx;
  ts_promise_drop(st->promise);
  pipe_release(st->pipe);
  free(st);
}

static void pipe_room(void *ctx) { pipe_pump(ctx); }

// Both ends are unlocked on the way out, whichever way out it was. A pipe that
// finished leaves the source readable and the sink writable again, which is
// what makes `pipeTo` something a program can do twice.
static void pipe_finish(TsPipe *p, const char *why) {
  if (p->finished) return;
  p->finished = 1;
  if (p->dst && p->dst->on_room == pipe_room && p->dst->room_ctx == p) {
    p->dst->on_room = NULL;
    p->dst->room_ctx = NULL;
  }
  ts_stream_unlock(p->src);
  ts_writable_unlock(p->dst);
  if (p->done && !p->handed_over) {
    if (why) tsi_promise_settle_error(p->done, why);
    else tsi_promise_settle_void(p->done);
  }
  pipe_release(p);
}

static void pipe_chunk(void *ctx) {
  PipeStep *st = ctx;
  TsPipe *p = st->pipe;
  p->running = 0;
  if (p->finished) return;
  // `tsi_promise_state` and not `ts_promise_settled`: the second answers
  // whether it settled and never which way, so this compared 1 against 2 and a
  // source that failed was piped as a source that ended. `pipeTo` resolved
  // where it had to reject, and `pipeThrough` left the readable half of the
  // transform open with nothing coming, which is a program that never exits.
  if (tsi_promise_state(st->promise) == 2) {
    // The source's own message rather than a sentence about it: a file that is
    // not there says which one, and that is what the destination's `error` and
    // a `pipeline` callback both hand over. Copied, because failing the
    // destination is what frees nothing here but could.
    char *why = p->src->failure ? strdup(p->src->failure) : NULL;
    tsi_writable_fail(p->dst, why ? why : "the source stream failed");
    pipe_finish(p, why ? why : "the source stream failed");
    free(why);
    return;
  }
  if (ts_stream_read_done(st->promise)) {
    // The destination is told there is no more, and what settles this pipe is
    // its close having *finished* rather than having been asked for. A file
    // sink is still writing on a pool thread at this point, so settling here
    // answered a program that then read a file three chunks short.
    TsWritable *w = p->dst;
    if (p->done && w && w->state == WRITABLE_OPEN && !w->close_p) {
      w->close_p = p->done;
      ts_promise_dup(p->done);
      p->handed_over = 1;
    }
    tsi_writable_finish(w);
    pipe_finish(p, NULL);
    return;
  }
  uint64_t bits = ts_promise_take_value(st->promise);
  void *v = NULL;
  memcpy(&v, &bits, sizeof v);
  if (!v) {
    pipe_finish(p, NULL);
    return;
  }
  if (!tsi_writable_write(p->dst, v)) {
    TsPromise *c = ts_stream_cancel(p->src);
    ts_promise_drop(c);
    pipe_finish(p, p->dst->failure ? p->dst->failure
                                   : "the destination stream would not take the chunk");
    return;
  }
  pipe_pump(p);
}

static void pipe_pump(TsPipe *p) {
  if (p->running || p->finished) return;
  if (!tsi_writable_wants(p->dst)) {
    // A destination that is closed or errored ends the pipe; one that is
    // merely full is waited for, and `writable_room` is what says it is ready.
    if (p->dst->state != WRITABLE_OPEN) {
      TsPromise *c = ts_stream_cancel(p->src);
      ts_promise_drop(c);
      // Its own message where it has one, for the reason the source's branch
      // gives: a `createWriteStream` into a directory that is not there says
      // which path, and `pipeline`'s callback is what hands that over.
      pipe_finish(p, p->dst->failure ? p->dst->failure
                                     : "the destination stream is closed");
    }
    return;
  }
  PipeStep *st = calloc(1, sizeof *st);
  if (!st) trap("out of memory piping a stream");
  p->running = 1;
  p->refs++;
  st->pipe = p;
  st->promise = ts_stream_read(p->src);
  tsi_promise_continue(st->promise, pipe_chunk, st, pipe_step_drop);
}

// Answers the promise the pipe settles, or NULL where nobody is going to hold
// one. The pipe can finish inside the first pump, so this holds a reference of
// its own across it rather than reading a field out of a freed struct.
static TsPromise *pipe_start(TsStream *s, TsWritable *w, int want_done) {
  ts_stream_lock(s);
  ts_writable_lock(w);
  TsPipe *p = calloc(1, sizeof *p);
  if (!p) trap("out of memory piping a stream");
  p->refs = 2;
  p->src = s;
  ts_stream_dup(s);
  p->dst = w;
  ts_writable_dup(w);
  TsPromise *done = NULL;
  if (want_done) {
    p->done = tsi_promise_for_void();
    done = p->done;
    ts_promise_dup(done);
  }
  w->on_room = pipe_room;
  w->room_ctx = p;
  pipe_pump(p);
  pipe_release(p);
  return done;
}

TsPromise *ts_stream_pipe_to(TsStream *s, TsWritable *w) {
  return pipe_start(s, w, 1);
}

// `pipeThrough` over a pair that is not a transform this runtime made: the
// pipe into its writable half, with nobody holding the promise. The readable
// half is the caller's to hand back, being a member it reads off the pair.
void ts_stream_pipe_into(TsStream *s, TsWritable *w) { pipe_start(s, w, 0); }

// `pipeThrough` is `pipeTo` into the transform's writable half with the
// readable half handed back, which is the whole of it.
TsStream *ts_stream_pipe_through(TsStream *s, TsTransform *t) {
  TsWritable *w = tsi_transform_writable(t);
  if (!w) return NULL;
  pipe_start(s, w, 0);
  return ts_transform_readable(t);
}
