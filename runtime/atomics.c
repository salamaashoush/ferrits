// `Atomics`: the operations on memory another thread can see.
//
// The whole surface is over a typed array, and which width and signedness an
// element has is decided while compiling: the receiver's type says it, so the
// lowering passes the kind and there is no dispatch here on anything a program
// could get wrong. A float view or a `Uint8ClampedArray` is a compile error
// naming the type rather than the `TypeError` an engine raises at the call.
//
// `pause` is the one member that needs no other thread: it is a hint to the
// processor that the caller is spinning, and doing nothing is a valid
// implementation of it. What it buys on a machine that has the instruction is
// a shorter spin and less power, and what it costs a program that has no other
// thread is one instruction.
//
// `wait` and `notify` are a parking lot rather than a futex. A futex is what
// an engine uses and it is one syscall per address; this is a fixed table of
// buckets, each a mutex and a condition variable, with the address kept per
// waiter so a notify wakes only the waiters on the address it names. Two
// addresses landing in one bucket cost a spurious wake and a re-check, never a
// wrong count, and one implementation covers every platform this runtime
// targets rather than a futex here and a `__ulock_wait` there. It is also the
// slow path by definition: a program only waits when it has nothing else to
// do.

#include <errno.h>
#include <math.h>
#include <pthread.h>
#include <time.h>

#include "async.h"
#include "collections.h"
#include "except.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

// The instruction where the architecture has one. `__has_builtin` rather than
// a compiler version test, and a plain return where neither branch applies:
// this must compile everywhere the runtime does, and a spin hint is advisory
// on every one of them.
static void cpu_pause(void) {
#if defined(__x86_64__) || defined(__i386__)
#if defined(__has_builtin)
#if __has_builtin(__builtin_ia32_pause)
  __builtin_ia32_pause();
#endif
#endif
#elif defined(__aarch64__) || defined(__arm__)
  __asm__ __volatile__("yield" ::: "memory");
#endif
}

// `given` is whether the caller wrote an argument at all, which is not the
// same question as what it was: `Atomics.pause(undefined)` is allowed and
// `Atomics.pause(NaN)` is not, and a default of zero cannot stand in for
// either. An integer of any size is accepted, including a negative one and one
// past what an `i64` holds, which is what node does.
void ts_atomics_pause(double n, int32_t given) {
  // `isfinite` rather than a comparison with `trunc` alone: NaN fails both,
  // but an infinity is its own truncation and node refuses it, so the integer
  // test has to be the specification's `IsIntegralNumber` rather than "has no
  // fractional part". A large finite double such as 1e21 is an integer to
  // both.
  if (given && (!isfinite(n) || n != trunc(n))) {
    tsi_throw_named("TypeError", "Atomics.pause argument must be undefined or an integer");
  }
  cpu_pause();
}

// Which element a view holds, decided while compiling and passed in.
// `Uint8ClampedArray` is not here and neither is any float width: an engine
// answers a `TypeError` at the call and this compiler refuses the program.
enum {
  TS_AT_I8 = 0,
  TS_AT_U8 = 1,
  TS_AT_I16 = 2,
  TS_AT_U16 = 3,
  TS_AT_I32 = 4,
  TS_AT_U32 = 5,
};

// The read-modify-write operations, which differ only in the builtin they
// reach. One helper rather than six, because the switch is on a constant the
// call site wrote and folds away.
enum {
  TS_AT_ADD = 0,
  TS_AT_AND = 1,
  TS_AT_OR = 2,
  TS_AT_SUB = 3,
  TS_AT_XOR = 4,
  TS_AT_EXCHANGE = 5,
};

// The element, or the `RangeError` node answers in these words. An index that
// is not a non-negative integer inside the view is refused before anything is
// read: the specification's `ValidateAtomicAccess` is one check and this is
// it.
static void *at_addr(TsArray *a, double index) {
  if (!(index >= 0) || index != trunc(index) || index >= (double)a->len) {
    tsi_throw_named("RangeError", "Invalid atomic access index");
  }
  return a->data + (int64_t)index * a->elem_size;
}

// A `number` narrowed to the element's width the way a plain store would
// narrow it, which is the specification's `ToIntegerOrInfinity` followed by
// the wrap that width does. NaN and either infinity become zero, which is what
// the conversion answers for them.
static int64_t at_narrow(double v, int32_t kind) {
  if (!isfinite(v)) return 0;
  // The modulus is the element's own rather than two to the sixty-four. A
  // `double` outside an integer type's range converts to it as undefined
  // behaviour, and 2^64 is not representable as a `uint64_t` at all: taking
  // the wider modulus first made `Atomics.store(u16, 0, -1)` write zero
  // instead of 65535, because the intermediate landed exactly on the value
  // that cannot be converted.
  double mod = kind <= TS_AT_U8 ? 256.0 : (kind <= TS_AT_U16 ? 65536.0 : 4294967296.0);
  double m = fmod(trunc(v), mod);
  if (m < 0) m += mod;
  uint64_t bits = (uint64_t)m;
  switch (kind) {
    case TS_AT_I8: return (int8_t)bits;
    case TS_AT_U8: return (uint8_t)bits;
    case TS_AT_I16: return (int16_t)bits;
    case TS_AT_U16: return (uint16_t)bits;
    case TS_AT_I32: return (int32_t)bits;
    default: return (uint32_t)bits;
  }
}

// Every operation is sequentially consistent, which is what the specification
// requires of an atomic access: the memory model it defines has no weaker
// ordering in it.
#define TS_AT_CASE(op, ctype)                                                 \
  case op: return (double)__atomic_fetch_##op((ctype *)p, (ctype)x, __ATOMIC_SEQ_CST)

#define TS_AT_RMW(ctype)                                                      \
  do {                                                                        \
    ctype x = (ctype)v;                                                       \
    switch (op) {                                                             \
      case TS_AT_ADD:                                                         \
        return (double)__atomic_fetch_add((ctype *)p, x, __ATOMIC_SEQ_CST);   \
      case TS_AT_AND:                                                         \
        return (double)__atomic_fetch_and((ctype *)p, x, __ATOMIC_SEQ_CST);   \
      case TS_AT_OR:                                                          \
        return (double)__atomic_fetch_or((ctype *)p, x, __ATOMIC_SEQ_CST);    \
      case TS_AT_SUB:                                                         \
        return (double)__atomic_fetch_sub((ctype *)p, x, __ATOMIC_SEQ_CST);   \
      case TS_AT_XOR:                                                         \
        return (double)__atomic_fetch_xor((ctype *)p, x, __ATOMIC_SEQ_CST);   \
      default:                                                                \
        return (double)__atomic_exchange_n((ctype *)p, x, __ATOMIC_SEQ_CST);  \
    }                                                                         \
  } while (0)

double ts_atomics_rmw(TsArray *a, double index, double value, int32_t op, int32_t kind) {
  void *p = at_addr(a, index);
  int64_t v = at_narrow(value, kind);
  switch (kind) {
    case TS_AT_I8: TS_AT_RMW(int8_t);
    case TS_AT_U8: TS_AT_RMW(uint8_t);
    case TS_AT_I16: TS_AT_RMW(int16_t);
    case TS_AT_U16: TS_AT_RMW(uint16_t);
    case TS_AT_I32: TS_AT_RMW(int32_t);
    default: TS_AT_RMW(uint32_t);
  }
}

double ts_atomics_load(TsArray *a, double index, int32_t kind) {
  void *p = at_addr(a, index);
  switch (kind) {
    case TS_AT_I8: return (double)__atomic_load_n((int8_t *)p, __ATOMIC_SEQ_CST);
    case TS_AT_U8: return (double)__atomic_load_n((uint8_t *)p, __ATOMIC_SEQ_CST);
    case TS_AT_I16: return (double)__atomic_load_n((int16_t *)p, __ATOMIC_SEQ_CST);
    case TS_AT_U16: return (double)__atomic_load_n((uint16_t *)p, __ATOMIC_SEQ_CST);
    case TS_AT_I32: return (double)__atomic_load_n((int32_t *)p, __ATOMIC_SEQ_CST);
    default: return (double)__atomic_load_n((uint32_t *)p, __ATOMIC_SEQ_CST);
  }
}

// The one operation here that does not report the old value, and the one whose
// answer is not what it wrote.
//
// `Atomics.store` answers `ToIntegerOrInfinity(value)`, which is the argument
// truncated and nothing more: the narrowing to the element's width happens on
// the way into memory and is not in the result. So
// `Atomics.store(u16, 0, -1)` writes 65535 and answers -1, and
// `Atomics.store(i32, 0, Infinity)` writes 0 and answers `Infinity`.
double ts_atomics_store(TsArray *a, double index, double value, int32_t kind) {
  void *p = at_addr(a, index);
  int64_t v = at_narrow(value, kind);
  switch (kind) {
    case TS_AT_I8: __atomic_store_n((int8_t *)p, (int8_t)v, __ATOMIC_SEQ_CST); break;
    case TS_AT_U8: __atomic_store_n((uint8_t *)p, (uint8_t)v, __ATOMIC_SEQ_CST); break;
    case TS_AT_I16: __atomic_store_n((int16_t *)p, (int16_t)v, __ATOMIC_SEQ_CST); break;
    case TS_AT_U16: __atomic_store_n((uint16_t *)p, (uint16_t)v, __ATOMIC_SEQ_CST); break;
    case TS_AT_I32: __atomic_store_n((int32_t *)p, (int32_t)v, __ATOMIC_SEQ_CST); break;
    default: __atomic_store_n((uint32_t *)p, (uint32_t)v, __ATOMIC_SEQ_CST); break;
  }
  return (value != value) ? 0.0 : trunc(value);
}

// The old value either way, which is what makes the miss tellable from the
// hit without a second read: a caller compares the answer with what it
// expected.
#define TS_AT_CAS(ctype)                                                      \
  do {                                                                        \
    ctype e = (ctype)want, r = (ctype)give;                                   \
    __atomic_compare_exchange_n((ctype *)p, &e, r, 0, __ATOMIC_SEQ_CST,       \
                                __ATOMIC_SEQ_CST);                            \
    return (double)e;                                                         \
  } while (0)

double ts_atomics_compare_exchange(TsArray *a, double index, double expected,
                                   double replacement, int32_t kind) {
  void *p = at_addr(a, index);
  int64_t want = at_narrow(expected, kind);
  int64_t give = at_narrow(replacement, kind);
  switch (kind) {
    case TS_AT_I8: TS_AT_CAS(int8_t);
    case TS_AT_U8: TS_AT_CAS(uint8_t);
    case TS_AT_I16: TS_AT_CAS(int16_t);
    case TS_AT_U16: TS_AT_CAS(uint16_t);
    case TS_AT_I32: TS_AT_CAS(int32_t);
    default: TS_AT_CAS(uint32_t);
  }
}

// One, two, four and eight bytes are lock-free on every machine this runtime
// targets, and node answers the same for the same four. Anything else is
// false, including a size no typed array has.
int32_t ts_atomics_is_lock_free(double size) {
  return size == 1 || size == 2 || size == 4 || size == 8;
}

// The parking lot. See the file comment: buckets rather than one lock, and the
// address per waiter so a notify counts only its own.
#define TS_WAIT_BUCKETS 64

typedef struct TsWaiter {
  const void *addr;
  int32_t woken;
  struct TsWaiter *next;
} TsWaiter;

static struct {
  pthread_mutex_t lock;
  pthread_cond_t cv;
  TsWaiter *head;
} wait_buckets[TS_WAIT_BUCKETS];

static pthread_once_t wait_once = PTHREAD_ONCE_INIT;

static void wait_init(void) {
  for (int i = 0; i < TS_WAIT_BUCKETS; i++) {
    pthread_mutex_init(&wait_buckets[i].lock, NULL);
    pthread_cond_init(&wait_buckets[i].cv, NULL);
    wait_buckets[i].head = NULL;
  }
}

// Shifted past the low bits, which are the alignment every element of this
// width already has: without it a four-byte array uses a quarter of the
// buckets.
static size_t bucket_of(const void *p) {
  return (((uintptr_t)p) >> 2) % TS_WAIT_BUCKETS;
}

// `Atomics.wait`, which parks this thread until somebody notifies the address
// or the timeout runs out.
//
// The value test happens under the bucket's lock and a notifier takes that
// same lock after writing, so the two cannot cross: a write that lands before
// the test is seen by it, and one that lands after cannot reach the broadcast
// until this waiter is on the list.
//
// Blocking is the whole point and it blocks whatever thread asks, the main one
// included, which is what node does: the restriction it used to have is gone
// and `Atomics.wait` on node 26's main thread waits.
//
// The parking lot itself is `tsi_atomic_wait_at`, over a host address and a
// width, because a wasm module's `memory.atomic.wait32` is the same wait on
// an address in its linear memory; this is the typed-array face of it.
int32_t tsi_atomic_wait_at(void *p, int64_t expected, int32_t bits, int64_t timeout_ns) {
  pthread_once(&wait_once, wait_init);
  size_t b = bucket_of(p);
  struct timespec deadline;
  if (timeout_ns >= 0) {
    clock_gettime(CLOCK_REALTIME, &deadline);
    deadline.tv_sec += (time_t)(timeout_ns / 1000000000);
    deadline.tv_nsec += (long)(timeout_ns % 1000000000);
    if (deadline.tv_nsec >= 1000000000L) {
      deadline.tv_sec += 1;
      deadline.tv_nsec -= 1000000000L;
    }
  }

  pthread_mutex_lock(&wait_buckets[b].lock);
  int64_t have = bits == 64 ? __atomic_load_n((int64_t *)p, __ATOMIC_SEQ_CST)
                            : (int64_t)__atomic_load_n((int32_t *)p, __ATOMIC_SEQ_CST);
  if (have != expected) {
    pthread_mutex_unlock(&wait_buckets[b].lock);
    return 1;
  }
#if defined(__wasi__) && !defined(__wasm_atomics__)
  // One thread, so nothing can notify: a wait with a deadline sleeps it out
  // and answers what a waiter nobody woke answers, and one without is the
  // hang it would be under node with no other thread to wake it. The
  // threaded triple has a second thread and takes the parking lot below.
  pthread_mutex_unlock(&wait_buckets[b].lock);
  if (timeout_ns < 0) {
    struct timespec forever = {3600, 0};
    for (;;) nanosleep(&forever, NULL);
  }
  struct timespec rest = {(time_t)(timeout_ns / 1000000000), (long)(timeout_ns % 1000000000)};
  nanosleep(&rest, NULL);
  return 2;
#endif
  TsWaiter self = {p, 0, wait_buckets[b].head};
  wait_buckets[b].head = &self;
  int timed_out = 0;
  while (!self.woken) {
    if (timeout_ns >= 0) {
      if (pthread_cond_timedwait(&wait_buckets[b].cv, &wait_buckets[b].lock, &deadline)
          == ETIMEDOUT) {
        timed_out = 1;
        break;
      }
    } else {
      pthread_cond_wait(&wait_buckets[b].cv, &wait_buckets[b].lock);
    }
  }
  for (TsWaiter **at = &wait_buckets[b].head; *at; at = &(*at)->next) {
    if (*at == &self) {
      *at = self.next;
      break;
    }
  }
  pthread_mutex_unlock(&wait_buckets[b].lock);
  // Woken wins over the timeout: a notify that landed in the same instant the
  // deadline passed did happen, and the specification says such a waiter is
  // `"ok"`.
  if (self.woken) return 0;
  return timed_out ? 2 : 0;
}

TsString *ts_atomics_wait(TsArray *a, double index, double value, double timeout,
                          int32_t given) {
  int32_t *p = at_addr(a, index);
  // A timeout that is NaN is an infinity, which is what
  // `ToNumber` followed by the specification's clamp answers; a negative one
  // is zero.
  double ms = given ? timeout : HUGE_VAL;
  if (!(ms == ms)) ms = HUGE_VAL;
  if (ms < 0) ms = 0;
  int64_t ns = isfinite(ms) ? (int64_t)(ms * 1e6) : -1;
  switch (tsi_atomic_wait_at(p, at_narrow(value, TS_AT_I32), 32, ns)) {
    case 1: return ts_str_new_lit("not-equal");
    case 2: return ts_str_new_lit("timed-out");
    default: return ts_str_new_lit("ok");
  }
}

// How many waiters on this address were woken, which is a count of the ones
// actually on it rather than of the ones the broadcast reached. A count
// below zero is none.
int64_t tsi_atomic_notify_at(void *p, int64_t count) {
  pthread_once(&wait_once, wait_init);
  size_t b = bucket_of(p);
  int64_t woke = 0;
  pthread_mutex_lock(&wait_buckets[b].lock);
  for (TsWaiter *w = wait_buckets[b].head; w && woke < count; w = w->next) {
    if (w->addr != p || w->woken) continue;
    w->woken = 1;
    woke++;
  }
  if (woke) pthread_cond_broadcast(&wait_buckets[b].cv);
  pthread_mutex_unlock(&wait_buckets[b].lock);
  return woke;
}

double ts_atomics_notify(TsArray *a, double index, double count, int32_t given) {
  int32_t *p = at_addr(a, index);
  // A count left off is every waiter, and a negative one is none.
  double want = given ? count : HUGE_VAL;
  if (!(want == want) || want < 0) want = 0;
  int64_t n = want >= 9.2e18 ? INT64_MAX : (int64_t)want;
  return (double)tsi_atomic_notify_at(p, n);
}

typedef struct {
  TsWork work;
  TsArray *arr;
  int32_t *addr;
  int32_t expected;
  int64_t timeout_ns;
  int outcome;
  TsPromise *promise;
} TsWaitAsyncWork;

static void wait_async_run(TsWork *w) {
  TsWaitAsyncWork *aw = tsi_work_record(TsWaitAsyncWork, w);
  aw->outcome = tsi_atomic_wait_at(aw->addr, aw->expected, 32, aw->timeout_ns);
}

static void wait_async_done(TsWork *w) {
  TsWaitAsyncWork *aw = tsi_work_record(TsWaitAsyncWork, w);
  const char *label = aw->outcome == 1 ? "not-equal" : (aw->outcome == 2 ? "timed-out" : "ok");
  tsi_promise_settle_ptr(aw->promise, ts_str_new_lit(label));
  ts_promise_drop(aw->promise);
  ts_array_drop(aw->arr);
  free(aw);
}

TsString *ts_atomics_wait_async_try(TsArray *a, double index, double value, double timeout,
                                    int32_t given) {
  int32_t *p = at_addr(a, index);
  int32_t expected = (int32_t)at_narrow(value, TS_AT_I32);
  int32_t cur = __atomic_load_n(p, __ATOMIC_SEQ_CST);
  if (cur != expected) return ts_str_new_lit("not-equal");
  double ms = given ? timeout : HUGE_VAL;
  if (!(ms == ms)) ms = HUGE_VAL;
  if (ms <= 0.0) return ts_str_new_lit("timed-out");
  return NULL;
}

TsPromise *ts_atomics_wait_async_pool(TsArray *a, double index, double value, double timeout,
                                      int32_t given) {
  int32_t *p = at_addr(a, index);
  double ms = given ? timeout : HUGE_VAL;
  if (!(ms == ms)) ms = HUGE_VAL;
  if (ms < 0) ms = 0;
  int64_t ns = isfinite(ms) ? (int64_t)(ms * 1e6) : -1;
  TsPromise *prom = ts_promise_new_of(&ts_elem_str);
  TsWaitAsyncWork *aw = calloc(1, sizeof *aw);
  if (!aw) trap("out of memory in Atomics.waitAsync");
  aw->work.run = wait_async_run;
  aw->work.done = wait_async_done;
  aw->arr = a;
  ts_array_dup(a);
  aw->addr = p;
  aw->expected = (int32_t)at_narrow(value, TS_AT_I32);
  aw->timeout_ns = ns;
  aw->promise = prom;
  ts_promise_dup(prom);
  if (!tsi_loop_submit(&aw->work)) {
    tsi_promise_settle_ptr(prom, ts_str_new_lit("timed-out"));
    ts_promise_drop(prom);
    ts_array_drop(a);
    free(aw);
  }
  return prom;
}
