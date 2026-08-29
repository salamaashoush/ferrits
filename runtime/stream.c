// `ReadableStream`: the chunks a source has produced, the read waiting for
// one, and the appetite that reaches back to whatever is producing them.
//
// The queue here is the least of it. What makes this a stream rather than a
// queue with a promise on it is `want`: when the queue reaches its mark the
// source is told to stop, and when a reader takes it back below the source is
// told to carry on. An HTTP body maps that onto `http_arm`, so a consumer that
// stops reading stops the reads and the bytes pile up in a socket buffer the
// kernel bounds rather than in a list this process does not.
//
// A chunk handed to a program is a copy. The bytes arrive in the loop's read
// buffer and the next read overwrites it, which is the same argument
// `msg_detach` answers for a request kept past its turn and the same answer.
// What a BYOB reader would buy is that the copy lands in the program's own
// buffer rather than in one this allocated first, and that is why byte streams
// exist; it is not built yet.
#include "stream.h"

#include "async.h"
#include "collections.h"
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
  TsArray *bytes;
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
  // Borrowed. `tsi_stream_detach` is how the source says it has gone.
  void *source;
  const TsStreamSource *ops;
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
  const char *failure;
};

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
    ts_array_drop(c->bytes);
    free(c);
    c = next;
  }
  s->head = NULL;
  s->tail = NULL;
  s->queued = 0;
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
    s->source = NULL;
    s->ops->cancel(src);
  }
  chunks_free(s);
  if (s->pending) ts_promise_drop(s->pending);
  if (s->pull) ts_closure_drop(s->pull);
  if (s->on_cancel) ts_closure_drop(s->on_cancel);
  ts_free(s, (int64_t)sizeof(TsStream));
}

TS_ELEM_OPS(ts_elem_stream, void, ts_stream_dup, ts_stream_drop);

TsStream *tsi_stream_new(void *source, const TsStreamSource *ops, int64_t mark) {
  TsStream *s = ts_alloc((int64_t)sizeof(TsStream));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_STREAM;
  s->mark = mark > 0 ? mark : 1;
  s->source = source;
  s->ops = ops;
  s->wanting = 1;
  return s;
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
  int64_t total = s->queued;
  char *out = malloc((size_t)total + 1);
  if (!out) return NULL;
  int64_t at = 0;
  while (s->head) {
    StreamChunk *c = s->head;
    s->head = c->next;
    memcpy(out + at, c->bytes->data, (size_t)c->bytes->len);
    at += c->bytes->len;
    ts_array_drop(c->bytes);
    free(c);
  }
  s->tail = NULL;
  s->queued = 0;
  if (s->closing) s->state = STREAM_CLOSED;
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

int tsi_stream_push(TsStream *s, const char *p, int64_t n) {
  if (!s || s->state != STREAM_OPEN || s->closing) return 0;
  if (n <= 0) return 1;
  // A read already waiting takes these bytes without them ever being queued,
  // which is every chunk of a stream a program is keeping up with.
  TsArray *a = ts_array_new(1, n, NULL);
  memcpy(a->data, p, (size_t)n);
  if (s->pending) {
    TsPromise *waiting = s->pending;
    s->pending = NULL;
    tsi_promise_settle_array(waiting, a);
    // Settling does not consume the promise: the reference taken when the read
    // was parked is this one, and letting it go is what stops a stream leaking
    // a promise per chunk.
    ts_promise_drop(waiting);
    tell_source(s);
    return 1;
  }
  StreamChunk *c = calloc(1, sizeof *c);
  if (!c) {
    ts_array_drop(a);
    return 0;
  }
  c->bytes = a;
  if (s->tail) s->tail->next = c;
  else s->head = c;
  s->tail = c;
  s->queued += n;
  tell_source(s);
  return 1;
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
  }
}

void tsi_stream_fail(TsStream *s, const char *message) {
  if (!s || s->state != STREAM_OPEN) return;
  s->state = STREAM_ERRORED;
  s->failure = message;
  s->source = NULL;
  s->ops = NULL;
  chunks_free(s);
  if (s->pending) {
    TsPromise *waiting = s->pending;
    s->pending = NULL;
    tsi_promise_settle_error(waiting, message);
    ts_promise_drop(waiting);
  }
}

// ------------------------------------------------------------ the surface

int32_t ts_stream_locked(TsStream *s) { return s ? s->locked : 0; }

// One chunk, or the end of the stream, as a promise and a question about
// whether that promise ended it. That is the pair `for await` already lowers
// to, written for an async generator and reused here unchanged: the loop asks
// `ts_stream_read` for a promise, awaits it, and asks `ts_stream_read_done`
// whether it was the last.
TsPromise *ts_stream_read(TsStream *s) {
  TsPromise *p = tsi_promise_for_array();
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
    s->queued -= c->bytes->len;
    TsArray *a = c->bytes;
    free(c);
    if (!s->head && s->closing) s->state = STREAM_CLOSED;
    tsi_promise_settle_array(p, a);
    tell_source(s);
    maybe_pull(s);
    return p;
  }
  if (s->closing || s->state != STREAM_OPEN) {
    s->state = s->state == STREAM_OPEN ? STREAM_CLOSED : s->state;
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

// The consumer will not read the rest. Whatever is queued is dropped and the
// source is told, which for an HTTP body is what stops the connection reading
// one nobody wants.
TsPromise *ts_stream_cancel(TsStream *s) {
  TsPromise *p = tsi_promise_for_void();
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
    if (src && ops && ops->cancel) ops->cancel(src);
    if (s->on_cancel) {
      const TsClosureRef *f = s->on_cancel;
      void (*call)(void *) = (void (*)(void *))f->code;
      call(f->env);
    }
  }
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

// ---------------------------------------------------- a stream a program makes
//
// `new ReadableStream({ start, pull, cancel })`. The underlying source is an
// object literal whose fields are functions, read at the call site: the
// compiler lowers each to a closure and hands the three over, so nothing here
// looks anything up by name and a field this does not have is an error there
// rather than a default.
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
// `src/api/stream.rs` declares it that way rather than as `Awaitable<Void>`.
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
  const TsClosureRef *f = s->pull;
  void (*call)(void *, void *) = (void (*)(void *, void *))f->code;
  ts_stream_dup(s);
  call(f->env, s);
  s->pulling = 0;
  ts_stream_drop(s);
}

TsStream *ts_stream_new_from(void *start, void *pull, void *cancel) {
  TsStream *s = tsi_stream_new(NULL, NULL, 1);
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
    const TsClosureRef *f = start;
    void (*call)(void *, void *) = (void (*)(void *, void *))f->code;
    call(f->env, s);
  }
  return s;
}

// The controller, which is the stream under a second type.
void ts_controller_enqueue(TsStream *s, TsArray *chunk) {
  if (!s || !chunk) return;
  tsi_stream_push(s, chunk->data, chunk->len);
}

void ts_controller_close(TsStream *s) { tsi_stream_close(s); }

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
