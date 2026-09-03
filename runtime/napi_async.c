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
#include "rt.h"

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
  TsNapiObj *o = v->p;
  return o->async_drop == promise_release ? o->async : NULL;
}

// A deferred is the promise itself, holding a reference of its own. Node-API
// requires exactly one settle, and that settle is where the reference goes.
napi_status napi_create_promise(napi_env e, napi_deferred *deferred,
                                napi_value *promise) {
  (void)e;
  if (!deferred || !promise) return napi_invalid_arg;
  TsPromise *p = ts_promise_new_of(&held_ops);
  TsNapiObj *o = tsi_napi_obj_new();
  o->async = p;
  o->async_drop = promise_release;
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
// one either way: `build.rs` unpacks them at the await.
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
