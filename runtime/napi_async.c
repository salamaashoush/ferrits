// Node-API's asynchronous half.
//
// A unit of its own, and that is the whole reason this file exists rather than
// two hundred more lines of `napi.c`. `Flag::LOOP` is a property of the unit a
// helper is defined in: mark one helper and every `ts_napi_*` beside it is
// marked, and then any program that calls an addon at all drains the loop at
// the end of `main`, which is the call that roots the poller and the pool.
// Measured on `benchmarks/napi/addon.ts`, that is 105 KB against 409.
//
// What crosses back is `napi.h`'s `tsi_napi_*`: the handle arena, the counted
// value and the refusal are all `napi.c`'s and none of them is duplicated here.
#include "napi.h"

#include "async.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <pthread.h>
#include <stdlib.h>
#include <string.h>

// ------------------------------------------------------------ promises

// What a promise carries between the addon settling it and the conversion
// reading it: a handle is a cell in a scope, and the scope the addon was
// called in has closed by then.
static void held_dup(void *p) { tsi_napi_held_dup(p); }
static void held_drop(void *p) { tsi_napi_held_drop(p); }
static const TsElemOps held_ops = { held_dup, held_drop, TSI_ANY_NONE,
                                    TS_CHILD_HEAD, 0, -1 };

// The promise under an object, and the one thing that says the object is one:
// `napi_create_promise` is the only writer of this pointer.
static void promise_release(void *p) { ts_promise_drop(p); }

static TsPromise *promise_of(const TsNapiVal *v) {
  if (v->tag != TS_NV_OBJECT || !v->p) return NULL;
  TsNapiExtra *x = ((TsNapiObj *)v->p)->extra;
  return x && x->async_drop == promise_release ? x->async : NULL;
}

// A deferred is the promise itself, holding a reference of its own. Node-API
// requires exactly one settle, and that settle is where the reference goes.
napi_status napi_create_promise(napi_env e, napi_deferred *deferred,
                                napi_value *promise) {
  (void)e;
  if (!deferred || !promise) return napi_invalid_arg;
  TsPromise *p = ts_promise_new_of(&held_ops);
  TsNapiObj *o = tsi_napi_obj_new();
  TsNapiExtra *x = tsi_napi_extra(o);
  x->async = p;
  x->async_drop = promise_release;
  TsNapiVal *v = tsi_napi_fresh();
  v->tag = TS_NV_OBJECT;
  v->owns = 1;
  v->p = o;
  ts_promise_dup(p);
  *deferred = (napi_deferred)p;
  *promise = H(v);
  return napi_ok;
}

napi_status napi_resolve_deferred(napi_env e, napi_deferred deferred,
                                  napi_value resolution) {
  (void)e;
  if (!deferred) return napi_invalid_arg;
  TsPromise *p = (TsPromise *)deferred;
  // Off the handle and onto the heap, because the settle and the conversion
  // are not in the same scope and need not be in the same turn.
  TsNapiHeld *h = tsi_napi_hold(V(resolution));
  tsi_promise_settle_ptr(p, h);
  ts_promise_drop(p);
  return napi_ok;
}

napi_status napi_reject_deferred(napi_env e, napi_deferred deferred,
                                 napi_value rejection) {
  (void)e;
  if (!deferred) return napi_invalid_arg;
  TsPromise *p = (TsPromise *)deferred;
  // The same message a throw across this boundary carries. What the addon
  // rejected with is its own object, and nothing here can hand a program one:
  // an `Error` the program declared is what a `catch` binds, and that is what
  // the message is put into.
  char msg[512];
  tsi_napi_message(V(rejection), msg, sizeof msg);
  tsi_promise_settle_error(p, msg);
  ts_promise_drop(p);
  return napi_ok;
}

napi_status napi_is_promise(napi_env e, napi_value value, bool *is_promise) {
  (void)e;
  if (!is_promise) return napi_invalid_arg;
  *is_promise = promise_of(V(value)) != NULL;
  return napi_ok;
}

// ------------------------------------------- the promise a program holds

// The conversion the compiler emitted for what the declaration said the
// promise carries. It answers the value's bits, which is how a promise holds
// one either way: `crates/ferrits/build.rs` unpacks them at the await.
typedef uint64_t (*Conv)(napi_value, int64_t);

// A settle that has not happened yet, and what to do when it does.
typedef struct Chain {
  TsPromise *in, *out;
  Conv conv;
} Chain;

static void chain_resume(void *ctx) {
  Chain *c = ctx;
  if (tsi_promise_state(c->in) == 2) {
    tsi_promise_reject_owned(c->out, ts_promise_take_error(c->in));
    return;
  }
  uint64_t bits = ts_promise_take_value(c->in);
  TsNapiHeld *h = NULL;
  memcpy(&h, &bits, sizeof h);
  int64_t mark = ts_napi_scope_open();
  TsNapiVal *cell = tsi_napi_fresh();
  uint64_t out = 0;
  if (h) {
    *cell = h->v;
    // The scope borrows: what owns the payload is the held value, and the
    // promise still holds one of those.
    cell->owns = 0;
    tsi_napi_held_drop(h);
  } else {
    cell->tag = TS_NV_UNDEFINED;
  }
  if (c->conv) out = c->conv(H(cell), mark);
  ts_napi_scope_close(mark);
  // Handed over rather than lent: the conversion built this and holds the
  // only reference to it.
  void *v;
  memcpy(&v, &out, sizeof v);
  tsi_promise_settle_ptr(c->out, v);
}

static void chain_drop(void *ctx) {
  Chain *c = ctx;
  ts_promise_drop(c->in);
  ts_promise_drop(c->out);
  ts_free(c, (int64_t)sizeof *c);
}

void *ts_napi_promise(void *h, void *conv, const void *ops, int64_t mark) {
  TsPromise *in = promise_of(V(h));
  if (!in)
    tsi_napi_fail(mark, "the addon answered something that is not a promise");
  // Whatever it settles as is taken from here, and what the program was
  // handed is the promise this answers: without saying so, a rejection the
  // program does catch is also reported as one nobody did.
  tsi_promise_handled(in);
  Conv fn;
  memcpy(&fn, &conv, sizeof fn);
  const TsElemOps *value_ops = ops;

  // Already settled, which is what an addon wrapping a synchronous answer in a
  // promise does. Converting here rather than in a turn of the loop is what
  // keeps the settle where node has it, and it puts a conversion that refuses
  // back inside the `try` the program wrote around the call.
  int32_t state = tsi_promise_state(in);
  if (state == 2) {
    TsPromise *out = ts_promise_new_of(value_ops);
    tsi_promise_reject_owned(out, ts_promise_take_error(in));
    return out;
  }
  if (state == 1) {
    uint64_t bits = ts_promise_take_value(in);
    TsNapiHeld *held = NULL;
    memcpy(&held, &bits, sizeof held);
    TsNapiVal *cell = tsi_napi_fresh();
    if (held) {
      *cell = held->v;
      cell->owns = 0;
      // The reference just taken, given straight back: what keeps the payload
      // alive is the promise's own, and the promise is under the handle this
      // was read from, which is a cell in the scope still open.
      tsi_napi_held_drop(held);
    } else {
      cell->tag = TS_NV_UNDEFINED;
    }
    uint64_t out = fn ? fn(H(cell), mark) : 0;
    return ts_promise_resolved_owned(out, value_ops);
  }

  Chain *c = ts_alloc((int64_t)sizeof *c);
  c->in = in;
  ts_promise_dup(in);
  c->out = ts_promise_new_of(value_ops);
  ts_promise_dup(c->out);
  c->conv = fn;
  tsi_promise_continue(in, chain_resume, c, chain_drop);
  return c->out;
}

// ---------------------------------------------------------- async work

// `napi_create_async_work` and its four siblings, which is the shape every
// napi-rs `async fn` actually runs on: an execute callback on a pool thread
// and a complete callback on the loop's.
//
// This project has both halves already and the join is a `TsWork`. Nothing
// `run` touches may be a counted value, which is the pool's own rule and also
// Node-API's: the execute callback is given no `napi_env` it may use, exactly
// because node runs it where no JavaScript value is reachable.
typedef struct AsyncWork {
  TsWork w;
  napi_async_execute_callback execute;
  napi_async_complete_callback complete;
  void *data;
  // Set only by a cancel that took the work back out of the pool's queue
  // before any thread reached it, so this is read on the loop thread and never
  // written on another.
  int32_t cancelled;
} AsyncWork;

static void work_run(TsWork *w) {
  AsyncWork *a = (AsyncWork *)w;
  if (a->execute) a->execute(NULL, a->data);
}

// The completion, on the loop thread, in a scope of its own: everything the
// addon builds here is a handle, and the wrapper whose scope it might have
// used returned turns ago.
static void work_done(TsWork *w) {
  AsyncWork *a = (AsyncWork *)w;
  if (!a->complete) return;
  int64_t mark = ts_napi_scope_open();
  a->complete(NULL, a->cancelled ? napi_cancelled : napi_ok, a->data);
  ts_napi_scope_close(mark);
}

// Freed by `napi_delete_async_work` and nowhere else, which is Node-API's own
// rule: the loop runs `done` and lets go, and the addon is the only thing that
// knows whether it wants to queue the same work again.
napi_status napi_create_async_work(napi_env e, napi_value async_resource,
                                   napi_value async_resource_name,
                                   napi_async_execute_callback execute,
                                   napi_async_complete_callback complete,
                                   void *data, napi_async_work *result) {
  (void)e;
  (void)async_resource;
  (void)async_resource_name;
  if (!result) return napi_invalid_arg;
  AsyncWork *a = ts_alloc((int64_t)sizeof *a);
  memset(a, 0, sizeof *a);
  a->w.run = work_run;
  a->w.done = work_done;
  a->execute = execute;
  a->complete = complete;
  a->data = data;
  *result = (napi_async_work)a;
  return napi_ok;
}

napi_status napi_queue_async_work(node_api_basic_env e, napi_async_work work) {
  (void)e;
  if (!work) return napi_invalid_arg;
  AsyncWork *a = (AsyncWork *)work;
  a->cancelled = 0;
  return tsi_loop_submit(&a->w) ? napi_ok : napi_generic_failure;
}

// The completion a cancelled piece of work is still owed, on the turn after
// the cancel: node runs it with `napi_cancelled` and an addon waiting for it
// would otherwise wait for ever.
static void cancel_complete(void *ctx) { work_done(&((AsyncWork *)ctx)->w); }

napi_status napi_cancel_async_work(node_api_basic_env e, napi_async_work work) {
  (void)e;
  if (!work) return napi_invalid_arg;
  AsyncWork *a = (AsyncWork *)work;
  // Only work no thread has reached. Node answers `napi_generic_failure` for
  // the rest and so does this, because the promise a successful cancel makes
  // is that the completion reports `napi_cancelled`, and that cannot be
  // promised for something already running.
  if (!tsi_pool_withdraw(tsi_loop_queue(), &a->w)) return napi_generic_failure;
  a->cancelled = 1;
  tsi_defer(cancel_complete, a, NULL);
  return napi_ok;
}

napi_status napi_delete_async_work(napi_env e, napi_async_work work) {
  (void)e;
  if (!work) return napi_invalid_arg;
  ts_free(work, (int64_t)sizeof(AsyncWork));
  return napi_ok;
}

// The async context, which is what `napi_make_callback` would run a callback
// under. Nothing reads one yet: that function is the only consumer Node-API
// has for it and it refuses by name, so what this carries is the fact that the
// addon asked for one and the identity it can pass back.
typedef struct AsyncContext {
  int32_t live;
} AsyncContext;

napi_status napi_async_init(napi_env e, napi_value async_resource,
                            napi_value async_resource_name,
                            napi_async_context *result) {
  (void)e;
  (void)async_resource;
  (void)async_resource_name;
  if (!result) return napi_invalid_arg;
  AsyncContext *c = ts_alloc((int64_t)sizeof *c);
  c->live = 1;
  *result = (napi_async_context)c;
  return napi_ok;
}

napi_status napi_async_destroy(napi_env e, napi_async_context async_context) {
  (void)e;
  if (!async_context) return napi_invalid_arg;
  ts_free(async_context, (int64_t)sizeof(AsyncContext));
  return napi_ok;
}

// ------------------------------------------------ threadsafe functions

// A queue onto this loop from a thread this program does not own, which is how
// every napi-rs `async fn` actually answers: the future runs on the addon's own
// runtime and the settle arrives here.
//
// Three things it has to be, and each is a lock rather than a hope. The queue
// is the loop's completion queue, posted to under its own lock. The function
// the addon registered is held by a count rather than by a handle, because a
// handle is a cell in a scope that closed at the end of the call that made it.
// And a referenced one holds the loop open, because otherwise the program
// reaches the end of `main`, finds nothing in flight, and calls itself
// deadlocked while the addon's thread is still working.
typedef struct Tsfn {
  TsQueue *queue;
  // The registered function, counted. Not a `napi_value`: that is a cell in a
  // scope, and the scope this was created in is long closed by the first call.
  TsNapiVal held;
  void *context;
  napi_finalize finalize;
  void *finalize_data;
  napi_threadsafe_function_call_js call_js;
  // Everything below is written from any thread.
  pthread_mutex_t lock;
  pthread_cond_t room;
  int64_t queued, max;
  int32_t threads;
  int32_t refd, holding, aborted;
} Tsfn;

typedef struct TsfnItem {
  TsWork w;
  Tsfn *owner;
  void *data;
  // Set on the item the last release posts, which is the one that finalizes:
  // posting it rather than acting where the release happened is what keeps a
  // finalizer behind the calls that were already queued.
  int32_t last;
} TsfnItem;

// Whether the loop is held open for this function, brought into line with what
// `refd` and the thread count now say. The caller holds `t->lock`.
static void tsfn_hold(Tsfn *t) {
  int32_t want = t->refd && t->threads > 0;
  if (want == t->holding) return;
  tsi_pool_hold(t->queue, want ? 1 : -1);
  t->holding = want;
}

static void tsfn_finalize(Tsfn *t) {
  if (t->finalize) t->finalize(NULL, t->finalize_data, t->context);
  tsi_napi_release(&t->held);
  pthread_cond_destroy(&t->room);
  pthread_mutex_destroy(&t->lock);
  ts_free(t, (int64_t)sizeof *t);
}

// One call, on the loop's thread and in a scope of its own.
static void tsfn_done(TsWork *w) {
  TsfnItem *it = (TsfnItem *)w;
  Tsfn *t = it->owner;
  if (!it->last) {
    int64_t mark = ts_napi_scope_open();
    // A handle onto what the function is held by, borrowed: the count belongs
    // to the `Tsfn` and outlives this scope.
    TsNapiVal *cell = tsi_napi_fresh();
    *cell = t->held;
    cell->owns = 0;
    if (t->call_js) {
      t->call_js(NULL, H(cell), t->context, it->data);
    } else if (t->held.tag == TS_NV_FUNCTION) {
      // node's default when an addon registers no callback of its own: the
      // function with no arguments, the data unread.
      ts_napi_call(H(cell), 0, NULL, mark);
    }
    ts_napi_scope_close(mark);
    pthread_mutex_lock(&t->lock);
    t->queued--;
    pthread_cond_signal(&t->room);
    pthread_mutex_unlock(&t->lock);
  }
  int32_t done = it->last;
  free(it);
  if (done) tsfn_finalize(t);
}

static void tsfn_post(Tsfn *t, void *data, int32_t last) {
  // `malloc` rather than `ts_alloc`: this runs on a thread the bump allocator
  // knows nothing about, and that allocator is one global with no lock.
  TsfnItem *it = malloc(sizeof *it);
  if (!it) return;
  memset(it, 0, sizeof *it);
  it->w.done = tsfn_done;
  it->owner = t;
  it->data = data;
  it->last = last;
  tsi_pool_post(t->queue, &it->w);
}

napi_status napi_create_threadsafe_function(
    napi_env e, napi_value fn, napi_value resource, napi_value name,
    size_t queue, size_t threads, void *finalize_data, napi_finalize finalize,
    void *context, napi_threadsafe_function_call_js call_js,
    napi_threadsafe_function *r) {
  (void)e;
  (void)resource;
  (void)name;
  if (!r) return napi_invalid_arg;
  TsQueue *q = tsi_loop_queue();
  if (!q) return napi_generic_failure;
  Tsfn *t = ts_alloc((int64_t)sizeof *t);
  memset(t, 0, sizeof *t);
  t->queue = q;
  if (fn) tsi_napi_retain_into(&t->held, V(fn));
  t->context = context;
  t->finalize = finalize;
  t->finalize_data = finalize_data;
  t->call_js = call_js;
  t->max = (int64_t)queue;
  // node counts the creating thread among these, and zero would mean a
  // function no thread may call.
  t->threads = threads > 0 ? (int32_t)threads : 1;
  t->refd = 1;
  pthread_mutex_init(&t->lock, NULL);
  pthread_cond_init(&t->room, NULL);
  pthread_mutex_lock(&t->lock);
  tsfn_hold(t);
  pthread_mutex_unlock(&t->lock);
  *r = (napi_threadsafe_function)t;
  return napi_ok;
}

napi_status napi_get_threadsafe_function_context(napi_threadsafe_function f,
                                                 void **r) {
  if (!f || !r) return napi_invalid_arg;
  *r = ((Tsfn *)f)->context;
  return napi_ok;
}

napi_status napi_ref_threadsafe_function(node_api_basic_env e,
                                         napi_threadsafe_function f) {
  (void)e;
  if (!f) return napi_invalid_arg;
  Tsfn *t = (Tsfn *)f;
  pthread_mutex_lock(&t->lock);
  t->refd = 1;
  tsfn_hold(t);
  pthread_mutex_unlock(&t->lock);
  return napi_ok;
}

napi_status napi_unref_threadsafe_function(node_api_basic_env e,
                                           napi_threadsafe_function f) {
  (void)e;
  if (!f) return napi_invalid_arg;
  Tsfn *t = (Tsfn *)f;
  pthread_mutex_lock(&t->lock);
  t->refd = 0;
  tsfn_hold(t);
  pthread_mutex_unlock(&t->lock);
  return napi_ok;
}

napi_status napi_acquire_threadsafe_function(napi_threadsafe_function f) {
  if (!f) return napi_invalid_arg;
  Tsfn *t = (Tsfn *)f;
  pthread_mutex_lock(&t->lock);
  if (t->aborted || t->threads == 0) {
    pthread_mutex_unlock(&t->lock);
    return napi_closing;
  }
  t->threads++;
  tsfn_hold(t);
  pthread_mutex_unlock(&t->lock);
  return napi_ok;
}

// The last thread to let go is what destroys the function, and the item that
// says so goes through the queue rather than acting here: calls already posted
// have to reach the loop before the finalizer does.
napi_status napi_release_threadsafe_function(
    napi_threadsafe_function f, napi_threadsafe_function_release_mode mode) {
  if (!f) return napi_invalid_arg;
  Tsfn *t = (Tsfn *)f;
  pthread_mutex_lock(&t->lock);
  if (t->threads == 0) {
    pthread_mutex_unlock(&t->lock);
    return napi_closing;
  }
  if (mode == napi_tsfn_abort) {
    t->aborted = 1;
    // Anything waiting for room is waiting for a queue that will not drain.
    pthread_cond_broadcast(&t->room);
  }
  t->threads--;
  int32_t last = t->threads == 0;
  if (last) t->refd = 0;
  tsfn_hold(t);
  pthread_mutex_unlock(&t->lock);
  if (last) tsfn_post(t, NULL, 1);
  return napi_ok;
}

napi_status napi_call_threadsafe_function(
    napi_threadsafe_function f, void *data,
    napi_threadsafe_function_call_mode mode) {
  if (!f) return napi_invalid_arg;
  Tsfn *t = (Tsfn *)f;
  pthread_mutex_lock(&t->lock);
  if (t->aborted || t->threads == 0) {
    pthread_mutex_unlock(&t->lock);
    return napi_closing;
  }
  // `max` of zero is node's own "no limit". Above it, a blocking caller waits
  // for the loop to drain one and a non-blocking one is told the queue is
  // full, which is the whole of the backpressure Node-API offers.
  while (t->max > 0 && t->queued >= t->max) {
    if (mode != napi_tsfn_blocking) {
      pthread_mutex_unlock(&t->lock);
      return napi_queue_full;
    }
    pthread_cond_wait(&t->room, &t->lock);
    if (t->aborted || t->threads == 0) {
      pthread_mutex_unlock(&t->lock);
      return napi_closing;
    }
  }
  t->queued++;
  pthread_mutex_unlock(&t->lock);
  tsfn_post(t, data, 0);
  return napi_ok;
}

// ------------------------------------------------ an AbortSignal to watch

// What napi-rs does with one, read out of `napi-3.12.1`'s `task.rs` rather
// than guessed: `napi_remove_wrap` to find a stack it may already have put
// there, `napi_wrap` to put its own on, and `signal.onabort = fn`. It never
// calls `addEventListener`, so what this builds is an object with `aborted` on
// it and room for the addon to hang the rest.
//
// The object belongs to the signal rather than to the call. An addon wraps its
// own state on it and waits for an abort that comes turns later, so one made
// in a wrapper's scope would take that state with it when the scope closed;
// `tsi_signal_set_view` is where it lives instead, and one signal has one.
//
// Built rather than converted, because there is nothing to convert from: a
// program holds a `TsSignal`. It is in this unit because watching one is the
// loop's business, and `tsi_signal_watch` is the same call an HTTP request in
// flight makes.
typedef struct SignalShim {
  // Borrowed, both ways round: the signal owns this shim through its view and
  // the shim dies first, so neither takes a count on the other.
  TsSignal *signal;
  TsNapiObj *object;
  int32_t watching;
} SignalShim;

static void shim_drop(void *p) {
  SignalShim *w = p;
  if (!w) return;
  if (w->watching) tsi_signal_unwatch(w->signal, w);
  // The count the view held. Everything else on the object is the addon's and
  // goes with it, its own finalizer included.
  ts_napi_obj_drop(w->object);
  ts_free(w, (int64_t)sizeof *w);
}

// The abort, on the loop's thread and in a scope of its own: whatever the
// addon put on `onabort`, called with the signal's own object as `this`, which
// is what napi-rs reads its state back out of.
static void shim_fired(void *ctx) {
  SignalShim *w = ctx;
  w->watching = 0;
  int64_t mark = ts_napi_scope_open();
  void *self = ts_napi_handle(w->object);
  void *fn = ts_napi_get(self, "onabort", mark);
  if (ts_napi_typeof(fn) == TS_NV_FUNCTION) {
    ts_napi_call_on(fn, self, 0, NULL, mark);
  }
  ts_napi_scope_close(mark);
}

static napi_value shim_aborted(napi_env e, napi_callback_info info) {
  (void)e;
  SignalShim *w = ts_napi_cb_data(info);
  TsNapiVal *out = tsi_napi_fresh();
  out->tag = TS_NV_BOOL;
  out->num = ts_signal_aborted(w->signal) ? 1 : 0;
  return H(out);
}

void *ts_napi_from_signal(void *sig) {
  TsSignal *s = sig;
  TsNapiObj *held = tsi_signal_view(s);
  if (held) return ts_napi_handle(held);

  napi_value obj = ts_napi_object();
  SignalShim *w = ts_alloc((int64_t)sizeof *w);
  memset(w, 0, sizeof *w);
  w->signal = s;
  w->object = V(obj)->p;
  ts_napi_obj_dup(w->object);
  tsi_napi_member(obj, "aborted", shim_aborted, NULL, w);
  // Registered once, here, so an abort reaches whatever `onabort` holds at the
  // time rather than what it held when the addon was called. Answers whether
  // it had already been aborted, in which case nothing was registered.
  if (!tsi_signal_watch(s, shim_fired, w)) w->watching = 1;
  tsi_signal_set_view(s, w, shim_drop);
  return obj;
}
