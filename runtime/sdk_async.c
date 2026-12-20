// Public C/C++ Native Package SDK (`<ferrits.h>`): asynchronous / event-loop half.
//
// Separate translation unit from `runtime/sdk.c` so programs that link
// synchronous native packages never pull in the event loop or threadpool.

#include "include/ferrits.h"

#include "arraybuffer.h"
#include "async.h"
#include "collections.h"
#include "except.h"
#include "pool.h"
#include "rt.h"

#include <stdlib.h>

extern const TsElemOps ts_elem_ext;
void ts_loop_pump(double ms);
TsPromise *ts_loop_frame_gap(double ms);
double ts_perf_now(void);

// ------------------------------------------------------------ Event Loop

struct ferrits_loop_s {
  TsQueue *q;
};

ferrits_loop *ferrits_loop_current(void) {
  // Arm thread-local arenas before handing the loop handle to any C thread.
  tsi_threads_will_start();
  TsQueue *q = tsi_loop_queue();
  return (ferrits_loop *)(void *)q;
}

void ferrits_loop_ref(ferrits_loop *loop) {
  if (!loop) return;
  tsi_pool_hold((TsQueue *)(void *)loop, 1);
}

void ferrits_loop_unref(ferrits_loop *loop) {
  if (!loop) return;
  tsi_pool_hold((TsQueue *)(void *)loop, -1);
}

typedef struct {
  TsWork work;
  void (*on_loop)(void *ctx);
  void *ctx;
} SdkPostWork;

static void sdk_post_run(TsWork *w) { (void)w; }

static void sdk_post_done(TsWork *w) {
  SdkPostWork *pw = tsi_work_record(SdkPostWork, w);
  void (*fn)(void *) = pw->on_loop;
  void *ctx = pw->ctx;
  free(pw);
  if (fn) fn(ctx);
}

int ferrits_loop_post(ferrits_loop *loop, void (*on_loop)(void *ctx), void *ctx) {
  if (!loop || !on_loop) return 0;
  SdkPostWork *pw = malloc(sizeof(*pw));
  if (!pw) return 0;
  pw->work.run = sdk_post_run;
  pw->work.done = sdk_post_done;
  pw->work.home = (TsQueue *)(void *)loop;
  pw->work.next = NULL;
  pw->on_loop = on_loop;
  pw->ctx = ctx;
  tsi_pool_post((TsQueue *)(void *)loop, &pw->work);
  return 1;
}

// -------------------------------------------------- Coalescing Async Handle

struct ferrits_async_s {
  TsWork work;
  TsQueue *q;
  void (*on_loop)(void *ctx);
  void (*on_closed)(void *ctx);
  void *ctx;
  int32_t pending;
  int32_t closing;
  int32_t refed;
};

static void sdk_async_run(TsWork *w) { (void)w; }

static void sdk_async_done(TsWork *w) {
  ferrits_async *a = tsi_work_record(ferrits_async, w);
  __atomic_store_n(&a->pending, 0, __ATOMIC_RELEASE);
  if (__atomic_load_n(&a->closing, __ATOMIC_ACQUIRE)) {
    if (a->refed) {
      a->refed = 0;
      tsi_pool_hold(a->q, -1);
    }
    void (*closed)(void *) = a->on_closed;
    void *ctx = a->ctx;
    free(a);
    if (closed) closed(ctx);
    return;
  }
  if (a->on_loop) a->on_loop(a->ctx);
}

ferrits_async *ferrits_async_new(ferrits_loop *loop, void (*on_loop)(void *ctx), void *ctx) {
  if (!loop) return NULL;
  tsi_threads_will_start();
  ferrits_async *a = calloc(1, sizeof(*a));
  if (!a) tsi_throw_named("Error", "out of memory");
  a->q = (TsQueue *)(void *)loop;
  a->work.run = sdk_async_run;
  a->work.done = sdk_async_done;
  a->work.home = a->q;
  a->on_loop = on_loop;
  a->ctx = ctx;
  a->refed = 1;
  tsi_pool_hold(a->q, 1);
  return a;
}

void ferrits_async_send(ferrits_async *a) {
  if (!a) return;
  if (__atomic_load_n(&a->closing, __ATOMIC_ACQUIRE)) return;
  if (__atomic_exchange_n(&a->pending, 1, __ATOMIC_ACQ_REL) == 0) {
    tsi_pool_post(a->q, &a->work);
  }
}

void ferrits_async_ref(ferrits_async *a) {
  if (!a || a->refed || a->closing) return;
  a->refed = 1;
  tsi_pool_hold(a->q, 1);
}

void ferrits_async_unref(ferrits_async *a) {
  if (!a || !a->refed) return;
  a->refed = 0;
  tsi_pool_hold(a->q, -1);
}

void ferrits_async_close(ferrits_async *a, void (*on_closed)(void *ctx)) {
  if (!a) return;
  a->on_closed = on_closed;
  __atomic_store_n(&a->closing, 1, __ATOMIC_RELEASE);
  if (__atomic_exchange_n(&a->pending, 1, __ATOMIC_ACQ_REL) == 0) {
    // No delivery in flight: safe to tear down immediately on the loop thread.
    if (a->refed) {
      a->refed = 0;
      tsi_pool_hold(a->q, -1);
    }
    void *ctx = a->ctx;
    free(a);
    if (on_closed) on_closed(ctx);
  }
}

// -------------------------------------------------------- Threadpool Offload

typedef struct {
  TsWork work;
  void (*run_fn)(void *ctx);
  void (*done_fn)(void *ctx);
  void *ctx;
} SdkPoolWork;

static void sdk_pool_run(TsWork *w) {
  SdkPoolWork *pw = tsi_work_record(SdkPoolWork, w);
  if (pw->run_fn) pw->run_fn(pw->ctx);
}

static void sdk_pool_done(TsWork *w) {
  SdkPoolWork *pw = tsi_work_record(SdkPoolWork, w);
  void (*done)(void *) = pw->done_fn;
  void *ctx = pw->ctx;
  free(pw);
  if (done) done(ctx);
}

int ferrits_work_submit(void (*work)(void *ctx), void (*done)(void *ctx), void *ctx) {
  SdkPoolWork *pw = malloc(sizeof(*pw));
  if (!pw) return 0;
  pw->work.run = sdk_pool_run;
  pw->work.done = sdk_pool_done;
  pw->work.home = NULL;
  pw->work.next = NULL;
  pw->run_fn = work;
  pw->done_fn = done;
  pw->ctx = ctx;
  if (!tsi_loop_submit(&pw->work)) {
    free(pw);
    return 0;
  }
  return 1;
}

// ------------------------------------------------------------------ Promises

struct ferrits_deferred_s {
  TsPromise *p;
  ferrits_promise_kind kind;
};

ferrits_deferred *ferrits_promise_new(ferrits_promise *out_promise, ferrits_promise_kind kind) {
  TsPromise *p = NULL;
  switch (kind) {
    case FERRITS_PROMISE_VOID:   p = tsi_promise_for_void(); break;
    case FERRITS_PROMISE_F64:
    case FERRITS_PROMISE_I64:    p = tsi_promise_for_num(); break;
    case FERRITS_PROMISE_STR:    p = tsi_promise_for_str(); break;
    case FERRITS_PROMISE_ARRAY:  p = tsi_promise_for_array(); break;
    case FERRITS_PROMISE_BUFFER: p = tsi_promise_for(&ts_elem_buffer); break;
    case FERRITS_PROMISE_EXT:    p = tsi_promise_for(&ts_elem_ext); break;
    default:                    tsi_throw_named("RangeError", "unknown ferrits_promise_kind");
  }
  ferrits_deferred *d = malloc(sizeof(*d));
  if (!d) {
    ts_promise_drop(p);
    tsi_throw_named("Error", "out of memory");
  }
  // Caller gets one reference in `*out_promise`; deferred holds a second until settled.
  ts_promise_dup(p);
  d->p = p;
  d->kind = kind;
  if (out_promise) *out_promise = (ferrits_promise)(void *)p;
  return d;
}

static TsPromise *sdk_deferred_take(ferrits_deferred *d) {
  TsPromise *p = d->p;
  free(d);
  return p;
}

void ferrits_deferred_resolve_void(ferrits_deferred *d) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  tsi_promise_settle_void(p);
  ts_promise_drop(p);
}

void ferrits_deferred_resolve_f64(ferrits_deferred *d, double v) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  tsi_promise_settle_num(p, v);
  ts_promise_drop(p);
}

void ferrits_deferred_resolve_i64(ferrits_deferred *d, int64_t v) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  tsi_promise_settle_num(p, (double)v);
  ts_promise_drop(p);
}

void ferrits_deferred_resolve_str(ferrits_deferred *d, ferrits_str owned_s) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  tsi_promise_settle_str(p, (TsString *)(void *)owned_s);
  ts_promise_drop(p);
}

void ferrits_deferred_resolve_array(ferrits_deferred *d, struct ferrits_array_s *owned_a) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  tsi_promise_settle_array(p, (TsArray *)(void *)owned_a);
  ts_promise_drop(p);
}

void ferrits_deferred_resolve_buffer(ferrits_deferred *d, ferrits_arraybuffer owned_b) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  tsi_promise_settle_ptr(p, (void *)owned_b);
  ts_promise_drop(p);
}

void ferrits_deferred_resolve_ext(ferrits_deferred *d, ferrits_ext owned_e) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  tsi_promise_settle_ptr(p, (void *)owned_e);
  ts_promise_drop(p);
}

void ferrits_deferred_reject(ferrits_deferred *d, const char *name, const char *msg) {
  if (!d) return;
  TsPromise *p = sdk_deferred_take(d);
  void *err = tsi_error_named(name ? name : "Error", msg ? msg : "");
  if (err) {
    tsi_promise_reject_owned(p, err);
  } else {
    tsi_promise_settle_error(p, msg ? msg : "");
  }
  ts_promise_drop(p);
}

// ------------------------------------------- Frame Pacing & Loop Sources

void ferrits_loop_pump(double max_ms) { ts_loop_pump(max_ms); }

ferrits_promise ferrits_loop_frame_gap(double ms) {
  return (ferrits_promise)(void *)ts_loop_frame_gap(ms);
}

ferrits_loop_source *ferrits_loop_source_new(double (*poll)(void *ctx),
                                           void (*drop)(void *ctx), void *ctx) {
  return (ferrits_loop_source *)(void *)tsi_loop_source_new(poll, drop, ctx);
}

void ferrits_loop_source_remove(ferrits_loop_source *s) {
  if (s) tsi_loop_source_remove((TsiLoopSource *)(void *)s);
}

void ferrits_loop_source_ref(ferrits_loop_source *s, bool on) {
  if (s) tsi_loop_source_ref((TsiLoopSource *)(void *)s, on ? 1 : 0);
}

void ferrits_loop_source_schedule(ferrits_loop_source *s, double delay_ms) {
  if (s) tsi_loop_source_schedule((TsiLoopSource *)(void *)s, delay_ms);
}

double ferrits_now_ms(void) { return ts_perf_now(); }
