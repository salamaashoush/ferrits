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
static void pull_if_needed(TsStream *s);

typedef struct StreamChunk {
  void *value;
  uint64_t bits;
  int32_t is_bits;
  int64_t size;
  struct StreamChunk *next;
} StreamChunk;

void ts_promise_resolve(TsPromise *p, uint64_t v);
void ts_iter_close(void *value);

// A read parked behind another one. A reader may ask again before its last
// read is answered, and the standard answers them in the order they came.
typedef struct ReadWait {
  TsPromise *p;
  struct ReadWait *next;
} ReadWait;

// What a stream failed with, which is the value its source handed `error` and
// not a sentence about it: an `Error` keeps its identity and its class, a
// string stays a string, and every read of the stream from then on rejects
// with the same one. The pair is the one it is counted by, exactly as a
// rejected promise carries its own. No pair at all is a program that declares
// no `Error` for a failure of the runtime's own to be.
typedef struct {
  void *value;
  const TsElemOps *ops;
} StreamReason;

static StreamReason reason_of(const char *message) {
  StreamReason r = {tsi_error_new(message), tsi_error_ops};
  return r;
}

static void reason_release(StreamReason *r) {
  if (r->value && r->ops && r->ops->drop) r->ops->drop(r->value);
  r->value = NULL;
  r->ops = NULL;
}

// The reason stays the stream's, so each promise rejected with it takes a
// reference of its own.
static void reason_reject(TsPromise *p, const StreamReason *r) {
  if (!r->ops) {
    tsi_promise_settle_error(p, "the stream failed");
    return;
  }
  if (r->value && r->ops->dup) r->ops->dup(r->value);
  tsi_promise_reject_with(p, r->value, r->ops);
}

static StreamReason reason_share(const StreamReason *r) {
  if (r->value && r->ops && r->ops->dup) r->ops->dup(r->value);
  return *r;
}

// What a promise rejected with, as a reason somebody else is about to keep.
static StreamReason reason_taken(TsPromise *p) {
  StreamReason r = {NULL, NULL};
  r.value = tsi_promise_take_rejection(p, &r.ops);
  return r;
}

// What `tsi_guarded` caught, taken out of the two thread-locals it was left
// in, as the reason a stream is about to fail with or a throw to carry on.
static StreamReason thrown_taken(void) {
  StreamReason r = {tsi_exc, tsi_exc_ops};
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  return r;
}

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
  // The reads that arrived before a chunk did, oldest first. The first has a
  // slot of its own because one is all a consumer that awaits each read ever
  // has outstanding, so the common case allocates nothing for it.
  TsPromise *pending;
  ReadWait *later_head;
  ReadWait *later_tail;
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
  // The standard's three flags for a source of the program's own. `started`
  // is its `start` having finished, before which nothing is pulled; `pulling`
  // is a pull whose outcome has not been looked at yet, and `pull_again` is a
  // second one asked for while it was, which is made when it has.
  int32_t started;
  int32_t pulling;
  int32_t pull_again;
  // Which of the source's callbacks answer a promise, as `SOURCE_*` bits. The
  // compiler says, because it is the side that knows: see `call1_promise`.
  int32_t answers;
  // A stream whose source only borrows it, and can take it going away inside
  // any call it makes into it, may outlive its last holder for as long as a
  // read is waiting: `lingers` is that it may and `lingering` is that it is.
  // A `tee`'s branches are the ones. Without it a branch whose reader asked
  // and was let go was freed with the read still parked, and the promise the
  // program was awaiting never settled.
  int32_t lingers;
  int32_t lingering;
  // The promise an `async start` or an `async pull` answered, kept until the
  // continuation parked on it has read which way it settled.
  TsPromise *start_wait;
  TsPromise *pull_wait;
  StreamReason reason;
};

// Which callbacks of a source answer a promise, in the order
// `crates/ferrits/src/build/new.rs` writes the bits.
enum { SOURCE_START = 1, SOURCE_PULL = 2, SOURCE_CANCEL = 4 };
// And of a sink's, in the same order.
enum { SINK_START = 1, SINK_WRITE = 2, SINK_CLOSE = 4 };

// The shapes a source, a sink or a transformer is called in. A callback
// answers nothing unless the compiler said otherwise: `void` and
// `Promise<void>` do not agree about whether anything comes back, so one
// written one way and called the other reads a return register nobody wrote.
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

// A callback whose type answers a promise, called for it. Only the compiler
// can say which this is: a closure carries no word about what it returns, so
// the `SOURCE_*` bit it passed is the whole of the evidence, and it reads that
// off the type of the function written in the literal.
static TsPromise *call1_promise(void *closure, void *a) {
  const TsClosureRef *f = closure;
  TsPromise *(*call)(void *, void *, int64_t) =
      (TsPromise *(*)(void *, void *, int64_t))f->code;
  return call(f->env, a, 1);
}

static TsPromise *call0_promise(void *closure) {
  const TsClosureRef *f = closure;
  TsPromise *(*call)(void *, int64_t) = (TsPromise *(*)(void *, int64_t))f->code;
  return call(f->env, 0);
}

static TsPromise *call2_promise(void *closure, void *a, void *b) {
  const TsClosureRef *f = closure;
  TsPromise *(*call)(void *, void *, void *, int64_t) =
      (TsPromise *(*)(void *, void *, void *, int64_t))f->code;
  return call(f->env, a, b, 2);
}

void ts_stream_dup(void *p) {
  TsStream *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a stream whose count is already negative", s);
  if ((s->kind & TS_KIND_MASK) != TS_OBJ_STREAM)
    rc_fail("dup of a stream with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

static void chunks_free(TsStream *s) {
  StreamChunk *c = s->head;
  while (c) {
    StreamChunk *next = c->next;
    if (s->chunk_ops && s->chunk_ops->drop) {
      if (c->is_bits) {
        void *vp = NULL;
        memcpy(&vp, &c->bits, sizeof vp);
        if (vp) s->chunk_ops->drop(vp);
      } else if (c->value) {
        s->chunk_ops->drop(c->value);
      }
    }
    free(c);
    c = next;
  }
  s->head = NULL;
  s->tail = NULL;
  s->queued = 0;
}

// A read with nothing to answer it yet, which holds a reference until
// something does.
static void read_park(TsStream *s, TsPromise *p) {
  ts_promise_dup(p);
  if (!s->pending) {
    s->pending = p;
    return;
  }
  ReadWait *w = calloc(1, sizeof *w);
  if (!w) trap("out of memory reading a stream");
  w->p = p;
  if (s->later_tail) s->later_tail->next = w;
  else s->later_head = w;
  s->later_tail = w;
}

// The oldest parked read, its reference handed over, or NULL.
static TsPromise *read_take(TsStream *s) {
  TsPromise *p = s->pending;
  ReadWait *w = s->later_head;
  if (!p || !w) {
    s->pending = NULL;
    return p;
  }
  s->pending = w->p;
  s->later_head = w->next;
  if (!s->later_head) s->later_tail = NULL;
  free(w);
  return p;
}

// The stream as an `AsyncIterable`, which is what `values()` answers and what
// a stream is where a program asks for one: an async generator whose step is
// this stream's own read. It holds the stream, and an iteration left early
// leaves the stream as it stands, to be cancelled with its last reference.
static TsPromise *stream_step(void *s) { return ts_stream_read(s); }

void *ts_stream_values(TsStream *s) {
  ts_stream_dup(s);
  return tsi_agen_over(stream_step, s, ts_stream_drop, s ? s->chunk_ops : &ts_elem_array);
}

// Every read still waiting is told there is nothing more.
static void reads_end(TsStream *s) {
  for (TsPromise *p; (p = read_take(s));) {
    tsi_promise_end(p);
    ts_promise_drop(p);
  }
}

// The promise `reader.closed` answers, settled where the stream ends. A
// stream that failed rejects it, and that rejection is nobody's to handle:
// the standard marks it so, and a program that asked for `closed` and awaits
// its reads instead has still been told.
static void settle_closed(TsStream *s) {
  if (!s->closed) return;
  TsPromise *p = s->closed;
  s->closed = NULL;
  if (s->state == STREAM_ERRORED) {
    tsi_promise_handled(p);
    reason_reject(p, &s->reason);
  } else {
    tsi_promise_settle_void(p);
  }
  ts_promise_drop(p);
}

// Everything a stream holds but its block, its source's two callbacks and
// its `closed` promise, which each way of letting go of one treats apart.
static void stream_let_go(TsStream *s) {
  chunks_free(s);
  for (TsPromise *waiting; (waiting = read_take(s));) ts_promise_drop(waiting);
  if (s->start_wait) ts_promise_drop(s->start_wait);
  if (s->pull_wait) ts_promise_drop(s->pull_wait);
  if (s->holder_drop) s->holder_drop(s->holder);
  reason_release(&s->reason);
}

// The standard's `ReadableStreamDefaultControllerClearAlgorithms`, run once
// nothing can call them again: a stream that closed, failed or was cancelled
// lets go of its source's functions. Those are what capture the controller,
// which is this stream, so holding them past the end kept every stream whose
// source wrote `start(c) { controller = c }` alive by a cycle.
static void stream_clear_algorithms(TsStream *s) {
  void *pull = s->pull, *cancel = s->on_cancel;
  s->pull = NULL;
  s->on_cancel = NULL;
  if (pull) ts_closure_drop(pull);
  if (cancel) ts_closure_drop(cancel);
}

// The collector's half. A stream a program's source feeds holds that source's
// closures, and is walked through to them; a stream the runtime feeds holds
// none and is not walked at all.
int32_t tsi_stream_traced(const void *p) {
  const TsStream *s = p;
  return s->pull != NULL || s->on_cancel != NULL;
}

void tsi_stream_trace(void *p, TsTrace *t) {
  TsStream *s = p;
  if (s->pull) tsi_trace_push(t, tsi_child_of(s->pull, TS_CHILD_OBJECT));
  if (s->on_cancel) tsi_trace_push(t, tsi_child_of(s->on_cancel, TS_CHILD_OBJECT));
}

// What a stream the collector proved unreachable lets go of. Nothing is told:
// a stream nobody can reach has no reader to settle and no source to cancel,
// which is what node's collector does with one too.
void tsi_stream_release(void *p) {
  TsStream *s = p;
  void *pull = s->pull, *cancel = s->on_cancel;
  s->pull = NULL;
  s->on_cancel = NULL;
  if (pull && !tsi_doomed(tsi_child_of(pull, TS_CHILD_OBJECT))) ts_closure_drop(pull);
  if (cancel && !tsi_doomed(tsi_child_of(cancel, TS_CHILD_OBJECT))) ts_closure_drop(cancel);
  if (s->closed) ts_promise_drop(s->closed);
  s->closed = NULL;
  stream_let_go(s);
}

void tsi_stream_free(void *p) { ts_free(p, (int64_t)sizeof(TsStream)); }

void ts_stream_drop(void *p) {
  TsStream *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a stream whose count is already negative", s);
  if ((s->kind & TS_KIND_MASK) != TS_OBJ_STREAM)
    rc_fail("drop of a stream with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  // A read is still waiting and what fills this stream is still going to
  // answer it: the program let go of the stream and kept the promise, which
  // is all `await branch.getReader().read()` is. The stream stays, held by
  // nothing but itself, until `linger_end` finds that read answered.
  if (s->lingers && s->pending && s->state == STREAM_OPEN && s->source) {
    s->rc = 1;
    s->lingering = 1;
    return;
  }
  // A stream dropped with bytes still coming tells its source so, which is
  // what stops a connection reading a body nobody is going to look at.
  if (s->state == STREAM_OPEN && s->source && s->ops && s->ops->cancel) {
    void *src = s->source;
    const TsStreamSource *ops = s->ops;
    s->source = NULL;
    TsPromise *waited = ops->cancel(src);
    if (waited) ts_promise_drop(waited);
  }
  settle_closed(s);
  if (s->pull) ts_closure_drop(s->pull);
  if (s->on_cancel) ts_closure_drop(s->on_cancel);
  stream_let_go(s);
  ts_free(s, (int64_t)sizeof(TsStream));
}

TS_ELEM_OPS(ts_elem_stream, void, ts_stream_dup, ts_stream_drop);

// The read a stream outlived its last holder for has its answer, so the
// stream goes now. Last in whatever answered it: nothing touches the stream
// after this.
static void linger_end(TsStream *s) {
  if (!s->lingering || s->pending) return;
  s->lingering = 0;
  ts_stream_drop(s);
}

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

int tsi_stream_ended(const TsStream *s) { return s && s->state == STREAM_CLOSED; }

void tsi_stream_set_mark(TsStream *s, int64_t mark) {
  if (s) s->mark = mark > 0 ? mark : 1;
}

void tsi_stream_discard(TsStream *s) {
  if (s && s->state == STREAM_OPEN) chunks_free(s);
}

int tsi_stream_whole(const TsStream *s) {
  if (!s || s->chunk_ops != &ts_elem_array || s->state == STREAM_ERRORED) return 0;
  return s->state != STREAM_OPEN || s->closing;
}

int tsi_stream_of_strings(const TsStream *s) {
  return s && s->chunk_ops == &ts_elem_str;
}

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
  if (!s || s->chunk_ops != &ts_elem_array || (s->state == STREAM_OPEN && !s->closing)) return NULL;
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
    stream_clear_algorithms(s);
    settle_closed(s);
  }
  out[at] = 0;
  *n = at;
  return out;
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
    if (v && s->chunk_ops && s->chunk_ops->drop) s->chunk_ops->drop(v);
    return 0;
  }
  // A read already waiting takes this chunk without it ever being queued,
  // which is every chunk of a stream a program is keeping up with.
  TsPromise *waiting = read_take(s);
  if (waiting) {
    tsi_promise_settle_ptr(waiting, v);
    // Settling does not consume the promise: the reference taken when the read
    // was parked is this one, and letting it go is what stops a stream leaking
    // a promise per chunk.
    ts_promise_drop(waiting);
    tell_source(s);
    linger_end(s);
    return 1;
  }
  StreamChunk *c = calloc(1, sizeof *c);
  if (!c) {
    if (v && s->chunk_ops && s->chunk_ops->drop) s->chunk_ops->drop(v);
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

static int stream_push_bits(TsStream *s, uint64_t bits) {
  if (!s) return 0;
  if (s->state != STREAM_OPEN || s->closing) {
    if (s->chunk_ops && s->chunk_ops->drop) {
      void *vp = NULL;
      memcpy(&vp, &bits, sizeof vp);
      if (vp) s->chunk_ops->drop(vp);
    }
    return 0;
  }
  TsPromise *waiting = read_take(s);
  if (waiting) {
    ts_promise_resolve(waiting, bits);
    ts_promise_drop(waiting);
    tell_source(s);
    linger_end(s);
    return 1;
  }
  StreamChunk *c = calloc(1, sizeof *c);
  if (!c) {
    if (s->chunk_ops && s->chunk_ops->drop) {
      void *vp = NULL;
      memcpy(&vp, &bits, sizeof vp);
      if (vp) s->chunk_ops->drop(vp);
    }
    return 0;
  }
  c->bits = bits;
  c->is_bits = 1;
  c->size = 1;
  if (s->tail) s->tail->next = c;
  else s->head = c;
  s->tail = c;
  s->queued += 1;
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
    stream_clear_algorithms(s);
    reads_end(s);
    settle_closed(s);
  }
  linger_end(s);
}

// The stream is over with this as the reason, the reference handed over.
// Whatever was queued goes, and every read still waiting is rejected with the
// reason, as every later one is.
static void stream_fail_with(TsStream *s, StreamReason reason) {
  if (!s || s->state != STREAM_OPEN) {
    reason_release(&reason);
    return;
  }
  s->state = STREAM_ERRORED;
  s->reason = reason;
  s->source = NULL;
  s->ops = NULL;
  stream_clear_algorithms(s);
  chunks_free(s);
  for (TsPromise *waiting; (waiting = read_take(s));) {
    reason_reject(waiting, &s->reason);
    ts_promise_drop(waiting);
  }
  settle_closed(s);
  linger_end(s);
}

void tsi_stream_fail(TsStream *s, const char *message) {
  if (!s || s->state != STREAM_OPEN) return;
  stream_fail_with(s, reason_of(message));
}

void tsi_stream_fail_with(TsStream *s, void *value, const TsElemOps *ops) {
  StreamReason reason = {value, ops};
  stream_fail_with(s, reason);
}

void tsi_stream_abort(TsStream *s, void *value, const TsElemOps *ops) {
  StreamReason reason = {value, ops};
  if (!s || s->state != STREAM_OPEN) {
    reason_release(&reason);
    return;
  }
  s->disturbed = 1;
  // The source first, while the stream it borrows is still open: failing a
  // stream lets go of its source, and one that was never told to stop goes on
  // holding its descriptor and its place with the poller.
  if (s->source && s->ops && s->ops->cancel) {
    TsPromise *p = s->ops->cancel(s->source);
    if (p) ts_promise_drop(p);
  }
  stream_fail_with(s, reason);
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
    reason_reject(p, &s->reason);
    return p;
  }
  if (s->head) {
    StreamChunk *c = s->head;
    s->head = c->next;
    if (!s->head) s->tail = NULL;
    s->queued -= c->size;
    void *v = c->value;
    uint64_t bits = c->bits;
    int32_t is_bits = c->is_bits;
    free(c);
    if (!s->head && s->closing) {
      s->state = STREAM_CLOSED;
      stream_clear_algorithms(s);
      settle_closed(s);
    }
    if (is_bits) ts_promise_resolve(p, bits);
    else tsi_promise_settle_ptr(p, v);
    tell_source(s);
    pull_if_needed(s);
    return p;
  }
  if (s->closing || s->state != STREAM_OPEN) {
    if (s->state == STREAM_OPEN) {
      s->state = STREAM_CLOSED;
      stream_clear_algorithms(s);
      settle_closed(s);
    }
    tsi_promise_end(p);
    return p;
  }
  read_park(s, p);
  tell_source(s);
  // A source of the program's own is asked here rather than told: it may
  // enqueue before it returns, and the read above is then already settled.
  pull_if_needed(s);
  return p;
}

int32_t ts_stream_read_done(TsPromise *p) { return tsi_promise_ended(p); }

int64_t tsi_stream_queued(const TsStream *s) { return s ? s->queued : 0; }

typedef struct {
  void *cancel;
  int32_t answers;
  TsPromise *out;
} CancelCall;

static void cancel_call(void *ctx) {
  CancelCall *c = ctx;
  if (c->answers & SOURCE_CANCEL) c->out = call0_promise(c->cancel);
  else call0(c->cancel);
}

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
    reads_end(s);
    settle_closed(s);
    // A source may have something to finish before the cancel is done. Only a
    // `tee` does today, and what it is waiting for is the other branch.
    if (src && ops && ops->cancel) deferred = ops->cancel(src);
    if (s->on_cancel) {
      ts_stream_dup(s);
      void *cancel = s->on_cancel;
      ts_obj_dup(cancel);
      CancelCall c = {cancel, s->answers, NULL};
      int threw = tsi_guarded(cancel_call, &c);
      ts_closure_drop(cancel);
      if (threw) {
        StreamReason thrown = thrown_taken();
        if (deferred) ts_promise_drop(deferred);
        deferred = tsi_promise_for_void();
        tsi_promise_reject_with(deferred, thrown.value, thrown.ops);
      } else if (c.out) {
        if (deferred) ts_promise_drop(deferred);
        deferred = c.out;
      }
      stream_clear_algorithms(s);
      ts_stream_drop(s);
    } else {
      stream_clear_algorithms(s);
    }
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
    if (s) {
      tsi_promise_handled(p);
      reason_reject(p, &s->reason);
    } else {
      tsi_promise_settle_void(p);
    }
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

// What a step that runs a turn later holds the stream by, given back when the
// step is over whether or not it ran.
static void stream_unhold(void *ctx) { ts_stream_drop(ctx); }

static void pull_call(void *ctx) {
  TsStream *s = ctx;
  if (s->answers & SOURCE_PULL) s->pull_wait = call1_promise(s->pull, s);
  else call1(s->pull, s);
}

// A pull's outcome, read a turn after it had one.
//
// A pull that answered nothing has finished by the time it returns, and is
// still looked at a turn later rather than there. That is node's ordering and
// it can be seen: a source asked again from inside its own `enqueue` is asked
// at the turn's end, once, however many chunks it put in.
static void pull_settled(void *ctx) {
  TsStream *s = ctx;
  TsPromise *p = s->pull_wait;
  s->pull_wait = NULL;
  s->pulling = 0;
  if (p && tsi_promise_state(p) == 2) {
    stream_fail_with(s, reason_taken(p));
  } else if (s->pull_again) {
    s->pull_again = 0;
    pull_if_needed(s);
  }
  if (p) ts_promise_drop(p);
}

// Ask the source for more, where the standard says to: it has started, the
// stream is still open, and either a read is waiting or the queue is below
// its mark. The second half is what keeps a source one chunk ahead of a
// consumer that is keeping up.
//
// One pull at a time, and that includes an `async` one for as long as its
// promise is pending: whatever asks in the meantime is remembered as one more
// pull to make when this one is over. A pull that throws, or whose promise
// rejects, fails the stream with what it threw.
static void pull_if_needed(TsStream *s) {
  if (!s->pull || !s->started || s->state != STREAM_OPEN || s->closing) return;
  if (!s->pending && s->queued >= s->mark) return;
  if (s->pulling) {
    s->pull_again = 1;
    return;
  }
  s->pulling = 1;
  // Held until the outcome has been read, which is a turn from now at the
  // soonest and may be long after the program let go of the stream. The
  // function is held across its own call, since closing the stream from
  // inside it lets go of it.
  ts_stream_dup(s);
  void *pull = s->pull;
  ts_obj_dup(pull);
  if (tsi_guarded(pull_call, s)) {
    StreamReason thrown = thrown_taken();
    s->pull_wait = tsi_promise_for_void();
    tsi_promise_reject_with(s->pull_wait, thrown.value, thrown.ops);
  }
  ts_closure_drop(pull);
  if (s->pull_wait) tsi_promise_continue(s->pull_wait, pull_settled, s, stream_unhold);
  else tsi_defer(pull_settled, s, stream_unhold);
}

static void stream_started(void *ctx) {
  TsStream *s = ctx;
  s->started = 1;
  pull_if_needed(s);
}

// An `async start`, in the three turns node takes over one: a job that adopts
// the promise `start` answered, that promise's own reaction, and the reaction
// on the promise that adopted it. Only the last starts the stream, or fails it
// with what `start` rejected with.
static void start_finish(void *ctx) {
  TsStream *s = ctx;
  TsPromise *p = s->start_wait;
  s->start_wait = NULL;
  if (tsi_promise_state(p) == 2) stream_fail_with(s, reason_taken(p));
  else stream_started(s);
  ts_promise_drop(p);
}

static void start_settled(void *ctx) {
  TsStream *s = ctx;
  ts_stream_dup(s);
  tsi_defer(start_finish, s, stream_unhold);
}

static void start_adopt(void *ctx) {
  TsStream *s = ctx;
  ts_stream_dup(s);
  tsi_promise_continue(s->start_wait, start_settled, s, stream_unhold);
}

typedef struct {
  TsStream *s;
  void *start;
} StartCall;

static void start_call(void *ctx) {
  StartCall *c = ctx;
  if (c->s->answers & SOURCE_START) c->s->start_wait = call1_promise(c->start, c->s);
  else call1(c->start, c->s);
}

TsStream *ts_stream_new_from(void *start, void *pull, void *cancel, double mark,
                             const TsElemOps *chunk_ops, int32_t answers) {
  int64_t hwm = mark > 0 ? (int64_t)mark : 1;
  TsStream *s = stream_make(NULL, NULL, hwm, chunk_ops, 0);
  s->answers = answers;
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
    // that knows everything already enqueues it here and closes. One that
    // throws has thrown out of the constructor, and the stream nobody was
    // handed goes with it.
    StartCall c = {s, start};
    if (tsi_guarded(start_call, &c)) {
      StreamReason thrown = thrown_taken();
      ts_stream_drop(s);
      ts_throw(thrown.value, thrown.ops);
    }
  }
  // Nothing is pulled until `start` is over, and that is a turn away even for
  // one that answered nothing: a reader taken on the line after the
  // constructor is in place before the first pull, which is the standard's
  // order and node's.
  if (s->start_wait) {
    ts_stream_dup(s);
    tsi_defer(start_adopt, s, stream_unhold);
  } else if (s->pull) {
    ts_stream_dup(s);
    tsi_defer(stream_started, s, stream_unhold);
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
  // A chunk that went straight to a waiting read left the queue as it was, so
  // the source may be wanted again already.
  pull_if_needed(s);
}

// Defined with the transform, whose controller is this one under another
// name: ending the readable half through it ends the writable half as well.
static void transform_ended(void *source, const TsStreamSource *ops,
                            const StreamReason *why);

void ts_controller_close(TsStream *s) {
  if (s && (s->state != STREAM_OPEN || s->closing)) {
    tsi_throw_message("Invalid state: ReadableStream is already closed");
  }
  if (!s) return;
  void *source = s->source;
  const TsStreamSource *ops = s->ops;
  tsi_stream_close(s);
  transform_ended(source, ops, NULL);
}

// `controller.error(e)`, where `e` is whatever the source says went wrong and
// arrives as the `unknown` it was written as. It is borrowed, so the stream
// takes a reference of its own; `undefined` is a reason like any other.
void ts_controller_error(TsStream *s, void *reason) {
  if (!s || s->state != STREAM_OPEN) return;
  void *source = s->source;
  const TsStreamSource *ops = s->ops;
  StreamReason given = {reason, tsi_unknown_ops};
  stream_fail_with(s, reason_share(&given));
  transform_ended(source, ops, &given);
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
// A sink a program wrote answers nothing. A source's `pull` may answer a
// promise because the stream waits on one pull at a time and that is a flag;
// waiting on a sink's `write` is a queue of writes in flight, which is not
// built, so with a synchronous sink the queue never holds anything: a write is
// the sink's call and the promise it answers has settled before it is handed
// back, which is what the standard says a stream with an empty queue does. An
// `async write` is a compile error naming it.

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
  // Which of those answer a promise, `SINK_*` in the order the builder writes
  // the bits, and what is in flight on one: a `start` nothing is written
  // before, and a `write` the next one waits behind.
  int32_t answers;
  TsPromise *start_wait;
  TsPromise *write_wait;
  struct WriteReq *in_flight;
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
  // What it failed with, which is the readable's rule from the other end:
  // every write, `ready` and `closed` from then on rejects with this value.
  StreamReason reason;
  // Lazily allocated `AbortSignal` exposed by `WritableStreamDefaultController.signal`.
  TsSignal *signal;
  int32_t aborted;
};

static void writable_flush(TsWritable *w);
static void writable_let_go(TsWritable *w);
static void writable_fail_with(TsWritable *w, StreamReason reason, int abort);
static void writable_write_async(TsWritable *w, struct WriteReq *r);
static void writable_close_settled(void *ctx);
static void writable_unhold(void *ctx);

void ts_writable_dup(void *p) {
  TsWritable *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("dup of a writable whose count is already negative", w);
  if ((w->kind & TS_KIND_MASK) != TS_OBJ_WRITABLE)
    rc_fail("dup of a writable with a corrupt kind, probably already freed", w);
#endif
  w->rc++;
}

// `writer.closed`, settled where the stream ends. `why` is what it ended
// with, or NULL where it closed, and a rejection here is marked as taken for
// the reason the readable's is.
static void writable_settle_closed(TsWritable *w, const StreamReason *why) {
  if (!w->closed) return;
  TsPromise *p = w->closed;
  w->closed = NULL;
  if (why) {
    tsi_promise_handled(p);
    reason_reject(p, why);
  } else {
    tsi_promise_settle_void(p);
  }
  ts_promise_drop(p);
}

// What an operation on a writable that will not take it rejects with: the
// reason the stream failed with where it failed, and a sentence of this
// file's own where it only closed.
static void writable_reject(TsPromise *p, const TsWritable *w, const char *otherwise) {
  if (w && w->state == WRITABLE_ERRORED) reason_reject(p, &w->reason);
  else tsi_promise_settle_error(p, otherwise);
}

void ts_writable_drop(void *p) {
  TsWritable *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("drop of a writable whose count is already negative", w);
  if ((w->kind & TS_KIND_MASK) != TS_OBJ_WRITABLE)
    rc_fail("drop of a writable with a corrupt kind, probably already freed", w);
#endif
  if (--w->rc > 0) return;
  writable_settle_closed(w, NULL);
  if (w->on_write) ts_closure_drop(w->on_write);
  if (w->on_close) ts_closure_drop(w->on_close);
  if (w->on_abort) ts_closure_drop(w->on_abort);
  if (w->signal) ts_signal_drop(w->signal);
  writable_let_go(w);
  ts_free(w, (int64_t)sizeof(TsWritable));
}

// Everything a writable holds but its block, its sink's callbacks and its
// `closed` promise.
//
// A write still parked when the stream goes is released rather than
// rejected. Rejecting a promise nobody is left to await is a fatal unhandled
// rejection, and the only way to reach here with one parked is a program that
// let go of both the writer and the stream.
static void writable_let_go(TsWritable *w) {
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
  if (w->sink_drop) w->sink_drop(w->sink);
  reason_release(&w->reason);
}

// `WritableStreamDefaultControllerClearAlgorithms`: a sink's functions go
// once nothing can call them, for the reason a source's do.
static void writable_clear_algorithms(TsWritable *w) {
  void *write = w->on_write, *close = w->on_close, *abort = w->on_abort;
  w->on_write = NULL;
  w->on_close = NULL;
  w->on_abort = NULL;
  if (write) ts_closure_drop(write);
  if (close) ts_closure_drop(close);
  if (abort) ts_closure_drop(abort);
}

int32_t tsi_writable_traced(const void *p) {
  const TsWritable *w = p;
  return w->on_write != NULL || w->on_close != NULL || w->on_abort != NULL;
}

void tsi_writable_trace(void *p, TsTrace *t) {
  TsWritable *w = p;
  if (w->on_write) tsi_trace_push(t, tsi_child_of(w->on_write, TS_CHILD_OBJECT));
  if (w->on_close) tsi_trace_push(t, tsi_child_of(w->on_close, TS_CHILD_OBJECT));
  if (w->on_abort) tsi_trace_push(t, tsi_child_of(w->on_abort, TS_CHILD_OBJECT));
}

void tsi_writable_release(void *p) {
  TsWritable *w = p;
  void *fs[3] = {w->on_write, w->on_close, w->on_abort};
  w->on_write = NULL;
  w->on_close = NULL;
  w->on_abort = NULL;
  for (int i = 0; i < 3; i++) {
    if (fs[i] && !tsi_doomed(tsi_child_of(fs[i], TS_CHILD_OBJECT))) ts_closure_drop(fs[i]);
  }
  if (w->closed) ts_promise_drop(w->closed);
  w->closed = NULL;
  writable_let_go(w);
}

void tsi_writable_free(void *p) { ts_free(p, (int64_t)sizeof(TsWritable)); }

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
  if (w->start_wait || w->write_wait) return 0;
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
    if (!w->sops && w->on_write && (w->answers & SINK_WRITE)) {
      writable_write_async(w, r);
      continue;
    }
    int ok = tsi_writable_write(w, r->chunk);
    if (ok) tsi_promise_settle_void(r->p);
    else writable_reject(r->p, w, "the stream would not take the chunk");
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
      writable_reject(r->p, w, "the stream is closed");
      ts_promise_drop(r->p);
      free(r);
    }
    w->wq_tail = NULL;
  }
  if (w->ready_p && (w->state != WRITABLE_OPEN || tsi_writable_wants(w))) {
    TsPromise *p = w->ready_p;
    w->ready_p = NULL;
    if (w->state == WRITABLE_ERRORED) {
      tsi_promise_handled(p);
      reason_reject(p, &w->reason);
    } else {
      tsi_promise_settle_void(p);
    }
    ts_promise_drop(p);
  }
  if (w->closing && !w->wq_head && !w->write_wait && !w->start_wait) {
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
  // under a second type. A sink that errored its own stream while it had the
  // chunk still took it: the standard fulfils that write and rejects the ones
  // after it.
  if (w->on_write) {
    void *write = w->on_write;
    ts_obj_dup(write);
    call2(write, chunk, w);
    ts_closure_drop(write);
  }
  w->chunk_ops->drop(chunk);
  return 1;
}

void tsi_writable_finish(TsWritable *w) {
  if (!w || w->state != WRITABLE_OPEN) return;
  w->state = WRITABLE_CLOSED;
  // A sink whose close is not finished when it returns says so, and calls
  // `tsi_writable_closed` when it is. Everything else here has always been
  // synchronous and answers one.
  int done = 1;
  if (w->sops && w->sops->close) {
    done = w->sops->close(w->sink);
  } else if (w->on_close && (w->answers & SINK_CLOSE)) {
    // `close()` settles with the sink's close. The slot `start` used is free
    // by now, nothing being written or closed before that settles.
    void *close = w->on_close;
    ts_obj_dup(close);
    w->start_wait = call0_promise(close);
    ts_closure_drop(close);
    ts_writable_dup(w);
    if (w->start_wait) tsi_promise_continue(w->start_wait, writable_close_settled, w, writable_unhold);
    else tsi_defer(writable_close_settled, w, writable_unhold);
    done = 0;
  } else if (w->on_close) {
    void *close = w->on_close;
    ts_obj_dup(close);
    call0(close);
    ts_closure_drop(close);
  }
  // Closed now, so no sink function is called again.
  writable_clear_algorithms(w);
  if (done) tsi_writable_closed(w, NULL);
}

static void writable_closed_with(TsWritable *w, const StreamReason *why) {
  writable_settle_closed(w, why);
  if (!w->close_p) return;
  TsPromise *p = w->close_p;
  w->close_p = NULL;
  if (why) reason_reject(p, why);
  else tsi_promise_settle_void(p);
  ts_promise_drop(p);
}

void tsi_writable_closed(TsWritable *w, const char *why) {
  if (!w) return;
  if (!why) {
    writable_closed_with(w, NULL);
    return;
  }
  // A stream that failed has its reason already, and a close that failed
  // behind it is the same failure. Only a sink whose close went wrong after
  // the stream had closed has nothing but the sentence.
  if (w->state == WRITABLE_ERRORED) {
    writable_closed_with(w, &w->reason);
    return;
  }
  StreamReason said = reason_of(why);
  writable_closed_with(w, &said);
  reason_release(&said);
}

// The writable is over with this as the reason, the reference handed over.
//
// `abort` is whether a sink the program wrote is told. Its `abort` is for a
// stream somebody gave up on, a writer or a pipe whose source failed; a sink
// that calls `controller.error` is the one saying so and the standard does not
// say it back. A sink the runtime owns is told either way, because that is the
// only way a transform's readable half hears of it.
static void writable_fail_with(TsWritable *w, StreamReason reason, int abort) {
  if (!w || w->state != WRITABLE_OPEN) {
    reason_release(&reason);
    return;
  }
  w->state = WRITABLE_ERRORED;
  w->reason = reason;
  if (abort) {
    w->aborted = 1;
    if (w->signal && !ts_signal_aborted(w->signal)) {
      if (w->reason.value && w->reason.ops == tsi_error_ops) {
        ts_signal_abort(w->signal, w->reason.value, tsi_error_ops);
      } else {
        ts_signal_abort_default(w->signal);
      }
    }
  }
  if (w->sops && w->sops->abort) {
    w->sops->abort(w->sink);
  } else if (abort && w->on_abort) {
    void *on_abort = w->on_abort;
    ts_obj_dup(on_abort);
    call0(on_abort);
    ts_closure_drop(on_abort);
  }
  writable_clear_algorithms(w);
  writable_closed_with(w, &w->reason);
  writable_flush(w);
}

void tsi_writable_fail(TsWritable *w, const char *why) {
  if (!w || w->state != WRITABLE_OPEN) return;
  writable_fail_with(w, reason_of(why), 1);
}

// A sink's `write` that answered a promise: the write it was handed settles
// with that promise, and the next one waits for it, which is the standard's
// one write in flight at a time. A rejection fails the stream with the reason
// and is not told back to the sink, the sink being the one that said so.
static void writable_unhold(void *ctx) { ts_writable_drop(ctx); }

static void writable_write_settled(void *ctx) {
  TsWritable *w = ctx;
  TsPromise *p = w->write_wait;
  WriteReq *r = w->in_flight;
  w->write_wait = NULL;
  w->in_flight = NULL;
  if (p && tsi_promise_state(p) == 2) {
    StreamReason why = reason_taken(p);
    if (r) {
      tsi_promise_handled(r->p);
      reason_reject(r->p, &why);
    }
    writable_fail_with(w, why, 0);
  } else if (r) {
    tsi_promise_settle_void(r->p);
  }
  if (r) {
    ts_promise_drop(r->p);
    free(r);
  }
  if (p) ts_promise_drop(p);
  writable_flush(w);
}

static void writable_write_async(TsWritable *w, WriteReq *r) {
  void *chunk = r->chunk;
  r->chunk = NULL;
  void *write = w->on_write;
  ts_obj_dup(write);
  TsPromise *p = call2_promise(write, chunk, w);
  ts_closure_drop(write);
  w->chunk_ops->drop(chunk);
  w->in_flight = r;
  w->write_wait = p;
  ts_writable_dup(w);
  if (p) tsi_promise_continue(p, writable_write_settled, w, writable_unhold);
  else tsi_defer(writable_write_settled, w, writable_unhold);
}

static void writable_start_settled(void *ctx) {
  TsWritable *w = ctx;
  TsPromise *p = w->start_wait;
  w->start_wait = NULL;
  if (p && tsi_promise_state(p) == 2) writable_fail_with(w, reason_taken(p), 0);
  if (p) ts_promise_drop(p);
  writable_flush(w);
}

static void writable_close_settled(void *ctx) {
  TsWritable *w = ctx;
  TsPromise *p = w->start_wait;
  w->start_wait = NULL;
  if (p && tsi_promise_state(p) == 2) {
    StreamReason why = reason_taken(p);
    writable_closed_with(w, &why);
    reason_release(&why);
  } else {
    tsi_writable_closed(w, NULL);
  }
  if (p) ts_promise_drop(p);
}

// `new WritableStream({ start, write, close, abort }, { highWaterMark })`. The
// mark is kept for `desiredSize` alone: a synchronous sink never queues, so
// there is nothing for it to bound.
TsWritable *ts_writable_new_from(void *start, void *write, void *close,
                                 void *abort, double mark,
                                 const TsElemOps *chunk_ops, int32_t answers) {
  TsWritable *w = tsi_writable_new(NULL, NULL, chunk_ops);
  w->answers = answers;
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
  if (start && (answers & SINK_START)) {
    // Nothing is written before an `async start` has fulfilled.
    w->start_wait = call1_promise(start, w);
    ts_writable_dup(w);
    if (w->start_wait) tsi_promise_continue(w->start_wait, writable_start_settled, w, writable_unhold);
    else tsi_defer(writable_start_settled, w, writable_unhold);
  } else if (start) {
    call1(start, w);
  }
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
void ts_wcontroller_error(TsWritable *w, void *reason) {
  StreamReason given = {reason, tsi_unknown_ops};
  writable_fail_with(w, reason_share(&given), 0);
}

TsSignal *ts_wcontroller_signal(TsWritable *w);
TsSignal *ts_wcontroller_signal(TsWritable *w) {
  if (!w) return ts_signal_new();
  if (!w->signal) {
    w->signal = ts_signal_new();
    if (w->aborted) {
      if (w->reason.value && w->reason.ops == tsi_error_ops) {
        ts_signal_abort(w->signal, w->reason.value, tsi_error_ops);
      } else {
        ts_signal_abort_default(w->signal);
      }
    }
  }
  ts_signal_dup(w->signal);
  return w->signal;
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
    writable_reject(p, s, "the stream is errored");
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
    tsi_promise_handled(p);
    reason_reject(p, &s->reason);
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
    tsi_promise_handled(p);
    reason_reject(p, &s->reason);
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
      // the writable one too, and `transform_ended` is where: it is the
      // controller that says so, from inside this call or from anywhere else.
      // Either way this write was taken, which is what the standard fulfils,
      // and it is the ones after it that are refused.
      return 1;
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

// The writable half failed, so the readable half fails with what it failed
// with: a source that errored reaches whoever is reading the far end of a
// `pipeThrough` as the value it errored with.
static void transform_abort(void *sink) {
  TransformSink *t = sink;
  stream_fail_with(t->out, reason_share(&t->owner->reason));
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

// A transformer ended its readable half through the controller, which ends
// the writable half with it: with the reason it gave `error`, or with the
// standard's own `TypeError` where it terminated. Without this a transformer
// that errored its stream from `start` left the writable half open over a
// readable half that would take nothing, and a write into it waited for ever.
static void transform_ended(void *source, const TsStreamSource *ops,
                            const StreamReason *why) {
  if (ops != &transform_readable_source) return;
  TransformSink *t = source;
  if (why) {
    writable_fail_with(t->owner, reason_share(why), 0);
    return;
  }
  StreamReason over = {
      tsi_error_named("TypeError", "Invalid state: TransformStream has been terminated"),
      tsi_error_ops};
  writable_fail_with(t->owner, over, 0);
}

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
    StreamReason why = reason_taken(w->promise);
    for (int i = 0; i < 2; i++) {
      if (t->branch[i]) stream_fail_with(t->branch[i], reason_share(&why));
    }
    reason_release(&why);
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
  if (!t->chunk_ops) {
    for (int i = 0; i < 2; i++) {
      if (!t->branch[i] || t->cancelled[i]) continue;
      stream_push_bits(t->branch[i], bits);
    }
    tee_pump(t);
    return;
  }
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
// lays out and the runtime does not know: `crates/ferrits/build.rs` reads the two out and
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
    // Borrowed by the tee, which reads `t->branch` afresh after every call
    // into one and so takes it going away inside that call.
    b->lingers = 1;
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
static void pipe_finish(TsPipe *p, const StreamReason *why) {
  if (p->finished) return;
  p->finished = 1;
  if (p->dst && p->dst->on_room == pipe_room && p->dst->room_ctx == p) {
    p->dst->on_room = NULL;
    p->dst->room_ctx = NULL;
  }
  ts_stream_unlock(p->src);
  ts_writable_unlock(p->dst);
  if (p->done && !p->handed_over) {
    if (why) reason_reject(p->done, why);
    else tsi_promise_settle_void(p->done);
  }
  pipe_release(p);
}

// The destination will take no more, so the pipe ends with what it failed
// with: a `createWriteStream` into a directory that is not there says which
// path, and `pipeline`'s callback is what hands that over. One that had only
// closed has nothing to say for itself and gets this file's sentence.
static void pipe_refused(TsPipe *p, const char *otherwise) {
  TsPromise *c = ts_stream_cancel(p->src);
  ts_promise_drop(c);
  if (p->dst->state == WRITABLE_ERRORED) {
    pipe_finish(p, &p->dst->reason);
    return;
  }
  StreamReason said = reason_of(otherwise);
  pipe_finish(p, &said);
  reason_release(&said);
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
    // The source's own reason rather than a sentence about it: a file that is
    // not there says which one, a source a program errored hands over the
    // value it was errored with, and that is what the destination is aborted
    // with and what this pipe and a `pipeline` callback both reject with.
    StreamReason why = reason_taken(st->promise);
    writable_fail_with(p->dst, reason_share(&why), 1);
    pipe_finish(p, &why);
    reason_release(&why);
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
    pipe_refused(p, "the destination stream would not take the chunk");
    return;
  }
  pipe_pump(p);
}

static void pipe_pump(TsPipe *p) {
  if (p->running || p->finished) return;
  if (!tsi_writable_wants(p->dst)) {
    // A destination that is closed or errored ends the pipe; one that is
    // merely full is waited for, and `writable_room` is what says it is ready.
    if (p->dst->state != WRITABLE_OPEN) pipe_refused(p, "the destination stream is closed");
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

// ------------------------------------------------------------ inspection
//
// How node's `util.inspect` prints a stream: its lock, its state and whether
// it is a byte stream, which a body always is and a stream a program made is
// not. A cancelled stream reads as closed there, nothing being left to read.
void ts_ins_brace(TsString *name);
void ts_ins_begin(int32_t kind);
void ts_ins_key(TsString *s);
void ts_ins_bool(int32_t b);
void ts_ins_str(TsString *s);
void ts_ins_word(TsString *s);
void ts_ins_end(void);
void tsi_ins_fresh(void);
int32_t ts_ins_limit(int32_t limit);
int32_t tsi_ins_restart_depth(void);

static void ins_lit(void (*put)(TsString *), const char *text) {
  TsString *s = ts_str_new_lit(text);
  put(s);
  ts_str_drop(s);
}

// The fields of a stream that is there, or of the one a body that has not
// been asked for yet would be: unlocked and readable, or where the body was
// read some other way, locked by that reader and closed; bytes either way.
void tsi_ins_stream_parts(const TsStream *s, int32_t bytes, int32_t read) {
  int32_t limit = tsi_ins_restart_depth();
  ins_lit(ts_ins_brace, "ReadableStream ");
  ts_ins_begin(0);
  tsi_ins_fresh();
  ins_lit(ts_ins_key, "locked");
  ts_ins_bool(s ? s->locked : read);
  ins_lit(ts_ins_key, "state");
  const char *state = read ? "closed" : "readable";
  if (s && s->state == STREAM_ERRORED) state = "errored";
  else if (s && (s->state == STREAM_CLOSED || s->state == STREAM_CANCELLED)) state = "closed";
  ins_lit(ts_ins_str, state);
  ins_lit(ts_ins_key, "supportsBYOB");
  ts_ins_bool(s ? s->count_bytes : bytes);
  ts_ins_end();
  ts_ins_limit(limit);
}

void ts_ins_stream(TsStream *s) { tsi_ins_stream_parts(s, 0, 0); }

// ------------------------------------------------------------ ReadableStream.from

// 1. From a dense TsArray (arrays, snapshotted sets, string chars, typed arrays).
typedef struct {
  TsStream *s;
  TsArray *arr;
  int64_t idx;
  int32_t done;
} StreamArraySrc;

static void array_src_want(void *ctx, int on) {
  StreamArraySrc *src = ctx;
  if (!on || src->done || !src->s || !src->arr) return;
  TsStream *s = src->s;
  ts_stream_dup(s);
  while (!src->done && tsi_stream_wants(s)) {
    if (src->idx >= src->arr->len) {
      src->done = 1;
      tsi_stream_close(s);
      break;
    }
    int64_t i = src->idx++;
    int64_t esz = src->arr->elem_size;
    uint64_t bits = 0;
    size_t copy_n = (size_t)(esz < (int64_t)sizeof(bits) ? esz : (int64_t)sizeof(bits));
    memcpy(&bits, src->arr->data + i * esz, copy_n);
    if (s->chunk_ops && s->chunk_ops->dup) {
      void *vp = NULL;
      memcpy(&vp, &bits, sizeof vp);
      if (vp) s->chunk_ops->dup(vp);
    }
    stream_push_bits(s, bits);
  }
  ts_stream_drop(s);
}

static TsPromise *array_src_cancel(void *ctx) {
  StreamArraySrc *src = ctx;
  src->done = 1;
  src->s = NULL;
  if (src->arr) {
    ts_array_drop(src->arr);
    src->arr = NULL;
  }
  return NULL;
}

static void array_src_drop(void *ctx) {
  StreamArraySrc *src = ctx;
  if (src->arr) ts_array_drop(src->arr);
  free(src);
}

static const TsStreamSource array_src_ops = {array_src_want, array_src_cancel};

TsStream *ts_stream_from_array(TsArray *arr, const TsElemOps *chunk_ops);
TsStream *ts_stream_from_array(TsArray *arr, const TsElemOps *chunk_ops) {
  StreamArraySrc *src = calloc(1, sizeof *src);
  if (!src) trap("out of memory in ReadableStream.from");
  if (arr) ts_array_dup(arr);
  src->arr = arr;
  TsStream *s = tsi_stream_new_of(src, &array_src_ops, 1, chunk_ops);
  src->s = s;
  tsi_stream_hold(s, src, array_src_drop);
  return s;
}

// 2. From a TsIter (lazy iterator helper chain).
typedef struct {
  TsStream *s;
  TsIter *it;
  int32_t done;
} StreamIterSrc;

static void iter_src_want(void *ctx, int on) {
  StreamIterSrc *src = ctx;
  if (!on || src->done || !src->s || !src->it) return;
  TsStream *s = src->s;
  ts_stream_dup(s);
  while (!src->done && tsi_stream_wants(s)) {
    void *slot = ts_iter_next_slot(src->it);
    if (!slot) {
      src->done = 1;
      tsi_stream_close(s);
      break;
    }
    int64_t width = tsi_iter_slot_width(src->it);
    uint64_t bits = 0;
    size_t copy_n = (size_t)(width < (int64_t)sizeof(bits) ? width : (int64_t)sizeof(bits));
    memcpy(&bits, slot, copy_n);
    if (s->chunk_ops && s->chunk_ops->dup) {
      void *vp = NULL;
      memcpy(&vp, &bits, sizeof vp);
      if (vp) s->chunk_ops->dup(vp);
    }
    stream_push_bits(s, bits);
  }
  ts_stream_drop(s);
}

static TsPromise *iter_src_cancel(void *ctx) {
  StreamIterSrc *src = ctx;
  src->done = 1;
  src->s = NULL;
  if (src->it) ts_iter_close(src->it);
  return NULL;
}

static void iter_src_drop(void *ctx) {
  StreamIterSrc *src = ctx;
  if (src->it) ts_iter_drop(src->it);
  free(src);
}

static const TsStreamSource iter_src_ops = {iter_src_want, iter_src_cancel};

TsStream *ts_stream_from_iter(TsIter *it, const TsElemOps *chunk_ops);
TsStream *ts_stream_from_iter(TsIter *it, const TsElemOps *chunk_ops) {
  StreamIterSrc *src = calloc(1, sizeof *src);
  if (!src) trap("out of memory in ReadableStream.from");
  if (it) ts_iter_dup(it);
  src->it = it;
  TsStream *s = tsi_stream_new_of(src, &iter_src_ops, 1, chunk_ops);
  src->s = s;
  tsi_stream_hold(s, src, iter_src_drop);
  return s;
}

// 3. From a synchronous generator (TsGen).
typedef struct {
  TsStream *s;
  TsGen *g;
  int32_t done;
  int32_t yielded;
} StreamGenSrc;

static void gen_src_next_call(void *ctx) {
  StreamGenSrc *src = ctx;
  src->yielded = ts_gen_next(src->g);
}

static void gen_src_close_call(void *ctx) {
  StreamGenSrc *src = ctx;
  ts_gen_close(src->g);
}

static void gen_src_want(void *ctx, int on) {
  StreamGenSrc *src = ctx;
  if (!on || src->done || !src->s || !src->g) return;
  TsStream *s = src->s;
  ts_stream_dup(s);
  while (!src->done && tsi_stream_wants(s)) {
    src->yielded = 0;
    if (tsi_guarded(gen_src_next_call, src)) {
      src->done = 1;
      stream_fail_with(s, thrown_taken());
      break;
    }
    if (!src->yielded) {
      src->done = 1;
      tsi_stream_close(s);
      break;
    }
    uint64_t bits = ts_gen_value(src->g);
    stream_push_bits(s, bits);
  }
  ts_stream_drop(s);
}

static TsPromise *gen_src_cancel(void *ctx) {
  StreamGenSrc *src = ctx;
  if (src->done || !src->g) {
    src->s = NULL;
    return NULL;
  }
  src->done = 1;
  src->s = NULL;
  if (tsi_guarded(gen_src_close_call, src)) {
    StreamReason thrown = thrown_taken();
    TsPromise *p = tsi_promise_for_void();
    tsi_promise_reject_with(p, thrown.value, thrown.ops);
    return p;
  }
  return NULL;
}

static void gen_src_drop(void *ctx) {
  StreamGenSrc *src = ctx;
  if (src->g) ts_gen_drop(src->g);
  free(src);
}

static const TsStreamSource gen_src_ops = {gen_src_want, gen_src_cancel};

TsStream *ts_stream_from_gen(TsGen *g, const TsElemOps *chunk_ops);
TsStream *ts_stream_from_gen(TsGen *g, const TsElemOps *chunk_ops) {
  StreamGenSrc *src = calloc(1, sizeof *src);
  if (!src) trap("out of memory in ReadableStream.from");
  if (g) ts_gen_dup(g);
  src->g = g;
  TsStream *s = tsi_stream_new_of(src, &gen_src_ops, 1, chunk_ops);
  src->s = s;
  tsi_stream_hold(s, src, gen_src_drop);
  return s;
}

// 4. From an async generator (TsAsyncGen).
typedef struct {
  TsStream *s;
  TsAsyncGen *g;
  TsPromise *step;
  int32_t pulling;
  int32_t done;
} StreamAgenSrc;

static void agen_src_pump(StreamAgenSrc *src);

static void agen_src_step_call(void *ctx) {
  StreamAgenSrc *src = ctx;
  src->step = ts_agen_step(src->g);
}

typedef struct {
  TsAsyncGen *g;
  TsPromise *out;
} AgenCancelCall;

static void agen_src_cancel_call(void *ctx) {
  AgenCancelCall *c = ctx;
  c->out = ts_agen_resume(c->g, 1, 0, NULL);
}

static void agen_src_step_settled(void *ctx) {
  TsStream *s = ctx;
  StreamAgenSrc *src = s->holder;
  if (!src) return;
  src->pulling = 0;
  TsPromise *step = src->step;
  src->step = NULL;
  if (!step) return;
  if (src->done || s->state != STREAM_OPEN) {
    ts_promise_drop(step);
    return;
  }
  if (tsi_promise_state(step) == 2) {
    src->done = 1;
    stream_fail_with(s, reason_taken(step));
    ts_promise_drop(step);
    return;
  }
  if (ts_agen_step_done(step)) {
    src->done = 1;
    tsi_stream_close(s);
    ts_promise_drop(step);
    return;
  }
  uint64_t bits = ts_promise_take_value(step);
  ts_promise_drop(step);
  stream_push_bits(s, bits);
  if (!src->done && tsi_stream_wants(s)) agen_src_pump(src);
}

static void agen_src_pump(StreamAgenSrc *src) {
  if (src->pulling || src->done || !src->s || !src->g) return;
  if (!tsi_stream_wants(src->s)) return;
  TsStream *s = src->s;
  src->pulling = 1;
  ts_stream_dup(s);
  if (tsi_guarded(agen_src_step_call, src)) {
    src->pulling = 0;
    src->done = 1;
    stream_fail_with(s, thrown_taken());
    ts_stream_drop(s);
    return;
  }
  if (!src->step) {
    src->pulling = 0;
    src->done = 1;
    tsi_stream_close(s);
    ts_stream_drop(s);
    return;
  }
  tsi_promise_continue(src->step, agen_src_step_settled, s, stream_unhold);
}

static void agen_src_want(void *ctx, int on) {
  StreamAgenSrc *src = ctx;
  if (!on) return;
  agen_src_pump(src);
}

static void agen_cancel_settled(void *ctx) {
  TsPromise *out = ctx;
  tsi_promise_settle_void(out);
}

static void agen_cancel_drop(void *ctx) {
  ts_promise_drop(ctx);
}

static TsPromise *agen_src_cancel(void *ctx) {
  StreamAgenSrc *src = ctx;
  if (src->done || !src->g) {
    src->s = NULL;
    return NULL;
  }
  src->done = 1;
  src->s = NULL;
  AgenCancelCall c = {src->g, NULL};
  if (tsi_guarded(agen_src_cancel_call, &c)) {
    StreamReason thrown = thrown_taken();
    reason_release(&thrown);
    return NULL;
  }
  if (!c.out) return NULL;
  TsPromise *done = tsi_promise_for_void();
  ts_promise_dup(done);
  tsi_promise_continue(c.out, agen_cancel_settled, done, agen_cancel_drop);
  ts_promise_drop(c.out);
  return done;
}

static void agen_src_drop(void *ctx) {
  StreamAgenSrc *src = ctx;
  if (src->step) ts_promise_drop(src->step);
  if (src->g) ts_agen_drop(src->g);
  free(src);
}

static const TsStreamSource agen_src_ops = {agen_src_want, agen_src_cancel};

TsStream *ts_stream_from_agen(TsAsyncGen *g, const TsElemOps *chunk_ops);
TsStream *ts_stream_from_agen(TsAsyncGen *g, const TsElemOps *chunk_ops) {
  StreamAgenSrc *src = calloc(1, sizeof *src);
  if (!src) trap("out of memory in ReadableStream.from");
  if (g) ts_agen_dup(g);
  src->g = g;
  TsStream *s = tsi_stream_new_of(src, &agen_src_ops, 1, chunk_ops);
  s->lingers = 1;
  src->s = s;
  tsi_stream_hold(s, src, agen_src_drop);
  return s;
}

// 5. From another ReadableStream (wraps and pulls lazily; forwards cancel).
typedef struct {
  TsStream *s;
  TsStream *inner;
  TsPromise *step;
  int32_t pulling;
  int32_t done;
} StreamWrapSrc;

static void wrap_src_pump(StreamWrapSrc *src);

static void wrap_src_settled(void *ctx) {
  TsStream *s = ctx;
  StreamWrapSrc *src = s->holder;
  if (!src) return;
  src->pulling = 0;
  TsPromise *step = src->step;
  src->step = NULL;
  if (!step) return;
  if (src->done || s->state != STREAM_OPEN) {
    ts_promise_drop(step);
    return;
  }
  if (tsi_promise_state(step) == 2) {
    src->done = 1;
    stream_fail_with(s, reason_taken(step));
    ts_promise_drop(step);
    return;
  }
  if (ts_stream_read_done(step)) {
    src->done = 1;
    tsi_stream_close(s);
    ts_promise_drop(step);
    return;
  }
  uint64_t bits = ts_promise_take_value(step);
  ts_promise_drop(step);
  stream_push_bits(s, bits);
  if (!src->done && tsi_stream_wants(s)) wrap_src_pump(src);
}

static void wrap_src_pump(StreamWrapSrc *src) {
  if (src->pulling || src->done || !src->s || !src->inner) return;
  if (!tsi_stream_wants(src->s)) return;
  TsStream *s = src->s;
  src->pulling = 1;
  ts_stream_dup(s);
  src->step = ts_stream_read(src->inner);
  tsi_promise_continue(src->step, wrap_src_settled, s, stream_unhold);
}

static void wrap_src_want(void *ctx, int on) {
  StreamWrapSrc *src = ctx;
  if (!on) return;
  wrap_src_pump(src);
}

static TsPromise *wrap_src_cancel(void *ctx) {
  StreamWrapSrc *src = ctx;
  if (src->done || !src->inner) {
    src->s = NULL;
    return NULL;
  }
  src->done = 1;
  src->s = NULL;
  return ts_stream_cancel(src->inner);
}

static void wrap_src_drop(void *ctx) {
  StreamWrapSrc *src = ctx;
  if (src->step) ts_promise_drop(src->step);
  if (src->inner) ts_stream_drop(src->inner);
  free(src);
}

static const TsStreamSource wrap_src_ops = {wrap_src_want, wrap_src_cancel};

TsStream *ts_stream_from_stream(TsStream *inner, const TsElemOps *chunk_ops);
TsStream *ts_stream_from_stream(TsStream *inner, const TsElemOps *chunk_ops) {
  StreamWrapSrc *src = calloc(1, sizeof *src);
  if (!src) trap("out of memory in ReadableStream.from");
  if (inner) ts_stream_dup(inner);
  src->inner = inner;
  TsStream *s = tsi_stream_new_of(src, &wrap_src_ops, 1, chunk_ops);
  s->lingers = 1;
  src->s = s;
  tsi_stream_hold(s, src, wrap_src_drop);
  return s;
}
