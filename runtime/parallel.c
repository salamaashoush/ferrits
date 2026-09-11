// `tsllvm:parallel`: a pool of compute threads, parked between calls.
//
// This is not `pool.c`. That one is four threads absorbing blocking syscalls,
// which is libuv's shape and is deliberately not per core: its threads are
// asleep in a `read` rather than running. What a `parMap` wants is the
// opposite, one thread per core all of them running, and sharing the two would
// mean a parallel map waiting behind a file read.
//
// It is not `worker.c` either, and the difference is what makes this worth
// having. A worker is a thread with an event loop, a port and a module body of
// its own, which is 0.14 ms to start; a `parMap` over a one-millisecond
// workload cannot afford eight of those. These threads are started once, on the
// first call, and park on a condition variable in between.
//
// **No `Flag::LOOP` on anything here, and that is load-bearing.** A call
// returns with every slice finished, so there is no completion to drain and no
// reason for a program that writes `parMap` to gain an event loop it would
// otherwise not have. It is also why a pool thread must never reach
// `cur_loop()`: `tsi_loop_claim` is what traps under `--rc-check` if one does.
//
// The split is static. rayon splits recursively and pays a `join` per level
// because it cannot know the work is uniform; a `parMap` over a typed array is
// uniform by construction, so slice `k` of `W` is arithmetic and there is no
// deque, no stealing and no atomic per element.
#include "collections.h"
#include "except.h"
#include "text.h"
#include "parallel.h"
#include "rt.h"

#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sched.h>
#if defined(__linux__)
#if defined(__linux__)
#include <sys/prctl.h>
#endif
#endif
#include <unistd.h>

// ------------------------------------------------------------- the deque
//
// One per thread that has entered the pool, registered in a table thieves
// walk. A worker's own two operations are at `bottom` and a thief's is at
// `top`, so the two ends are contended only when the deque is nearly empty.
//
// The lock is a plain mutex and that is a measurement rather than a
// concession. What a `join` costs is the two calls it makes; the deque
// operations around them are three uncontended mutex round trips, and an
// uncontended `pthread_mutex_lock` on this machine is 13 nanoseconds against a
// `join`'s 96. A Chase-Lev deque would take those 39 nanoseconds to about 6
// and is the thing to reach for if `join` ever gets cheap enough for it to
// show.
#define TS_MAX_WORKERS 1024

static TsDeque *deques[TS_MAX_WORKERS];
static int32_t deque_count;
static _Thread_local TsDeque *my_deque;
static _Thread_local int32_t my_index = -1;

static void deque_init(TsDeque *d) {
  pthread_mutex_init(&d->lock, NULL);
  d->top = 0;
  d->bottom = 0;
  d->live = 1;
}

// This thread's own deque, made on the first push. A thread that never pushes
// never gets one, which is every thread outside a parallel region.
static TsDeque *own_deque(void) {
  if (my_deque) return my_deque;
  TsDeque *d = calloc(1, sizeof *d);
  if (!d) return NULL;
  deque_init(d);
  int32_t i = __atomic_fetch_add(&deque_count, 1, __ATOMIC_RELAXED);
  if (i >= TS_MAX_WORKERS) {
    // More threads than the table holds. Nothing is lost that a schedule does
    // not also lose: a thread with no deque runs its own work and steals
    // nothing, which is a correct schedule with less parallelism in it.
    free(d);
    __atomic_fetch_sub(&deque_count, 1, __ATOMIC_RELAXED);
    return NULL;
  }
  my_index = i;
  my_deque = d;
  __atomic_store_n(&deques[i], d, __ATOMIC_RELEASE);
  return d;
}

// False where the deque is full, which is the pusher's cue to run the task
// itself. A sequential fallback is always a correct schedule and `join`
// already has the shape for one.
static int deque_push(TsDeque *d, TsParTask *t) {
  pthread_mutex_lock(&d->lock);
  int ok = d->bottom - d->top < TS_DEQUE_CAP;
  if (ok) {
    d->slot[d->bottom % TS_DEQUE_CAP] = t;
    d->bottom++;
  }
  pthread_mutex_unlock(&d->lock);
  return ok;
}

// The owner's pop, from the end it pushed at. `NULL` where the deque is empty
// or a thief got there first.
static TsParTask *deque_pop(TsDeque *d) {
  pthread_mutex_lock(&d->lock);
  TsParTask *t = NULL;
  if (d->bottom > d->top) {
    d->bottom--;
    t = d->slot[d->bottom % TS_DEQUE_CAP];
  }
  pthread_mutex_unlock(&d->lock);
  return t;
}

// A thief's take, from the other end, so the oldest task goes first: it is the
// one furthest up the tree and so the one with the most work under it.
static TsParTask *deque_steal(TsDeque *d) {
  if (!__atomic_load_n(&d->live, __ATOMIC_RELAXED)) return NULL;
  pthread_mutex_lock(&d->lock);
  TsParTask *t = NULL;
  if (d->bottom > d->top) {
    t = d->slot[d->top % TS_DEQUE_CAP];
    d->top++;
  }
  pthread_mutex_unlock(&d->lock);
  return t;
}

// ------------------------------------------------------------- the error
//
// A body that throws used to be refused, because an exception raised on a pool
// thread has no handler above it and would leave the thread rather than the
// call. The compiler writes a landing pad into every kernel and every thunk
// now, and the pad calls `ts_par_caught`: the error stops here, whoever ran
// the body takes it away, and the thread that started the call raises it again
// once every slice is in.
//
// **It crosses as a move and needs no atomic count.** One thread made it,
// nobody else touches it, and the wait at the end of the call is a
// happens-before. That is the first value to cross a thread boundary here that
// is not a number.
static _Thread_local void *par_err;
static _Thread_local const TsElemOps *par_err_ops;

void ts_par_caught(void) {
  void *e = tsi_exc;
  const TsElemOps *ops = tsi_exc_ops;
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  // A body raises once and returns, and whoever ran it takes the error away
  // before running another, so there is never a second one to keep.
  if (par_err) {
    if (e && ops && ops->drop) ops->drop(e);
    return;
  }
  par_err = e;
  par_err_ops = ops;
}

static void drop_err(void *e, const TsElemOps *ops) {
  if (e && ops && ops->drop) ops->drop(e);
}

// This thread's error, moved into a slot that outlives the body that raised it.
static void take_err(void **e, const TsElemOps **ops) {
  *e = par_err;
  *ops = par_err_ops;
  par_err = NULL;
  par_err_ops = NULL;
}

// The same, keeping whichever came first. `join` runs its left half before its
// right, so a pair where both throw raises what running them in order would
// have raised.
static void keep_err(void **e, const TsElemOps **ops) {
  void *n = NULL;
  const TsElemOps *n_ops = NULL;
  take_err(&n, &n_ops);
  if (!n) return;
  if (*e) {
    drop_err(n, n_ops);
    return;
  }
  *e = n;
  *ops = n_ops;
}

static void run_task(TsParTask *t) {
  t->run(t->closure, t->out);
  take_err(&t->err, &t->err_ops);
  __atomic_store_n(&t->state, TS_TASK_DONE, __ATOMIC_RELEASE);
}

// One piece of somebody else's work, or nothing. Every deque in turn starting
// after this thread's own, which spreads the thieves rather than sending them
// all at the same victim.
static int steal_one(void) {
  int32_t n = __atomic_load_n(&deque_count, __ATOMIC_RELAXED);
  if (n <= 0) return 0;
  int32_t start = my_index < 0 ? 0 : my_index;
  for (int32_t k = 1; k <= n; k++) {
    int32_t i = (start + k) % n;
    TsDeque *d = __atomic_load_n(&deques[i], __ATOMIC_ACQUIRE);
    if (!d || d == my_deque) continue;
    TsParTask *t = deque_steal(d);
    if (t) {
      run_task(t);
      return 1;
    }
  }
  return 0;
}

// The kernel the compiler wrote for one call site. Six arguments rather than a
// context struct, because a struct would be a layout the runtime has to be told
// and this way the emitter passes what it already has.
//
// `slot` is which slice this is, which `parReduce` writes its partial at, and
// `base` is where the range began, which `parFor` adds back: the slicing here
// is always over `0..n`, so one arithmetic serves an array's indices and a
// range's alike.
typedef void (*TsParKernel)(void *closure, void *src, void *dst, int64_t from,
                            int64_t to, int64_t slot, int64_t base);

// The second shape a kernel can have: `parFilter`'s scatter pass, which needs
// a second array saying where each slice starts writing. A field on the job
// rather than a global beside it, because two threads may each be running a
// data-parallel call and a global would be one of them overwriting the other.
typedef void (*TsParScatter)(void *closure, void *src, void *dst, void *offsets,
                             int64_t from, int64_t to, int64_t slot);

typedef struct TsParJob {
  // A `void *` rather than either function type, because the two are not
  // convertible: clang refuses a cast between function types that differ, and
  // rightly, since calling through the wrong one is undefined. `scatter` is
  // what says which one to put it back into.
  void *fn;
  void *closure;
  void *src;
  void *dst;
  // `parFilter`'s offsets, and null for every other call.
  void *offsets;
  int64_t n;
  int64_t base;
  // The smallest slice worth making, which the call may set and which
  // `TS_PAR_MIN` is the default for. It decides two things and they are the
  // same thing twice: whether to wake the pool at all, and how many ways to
  // divide once woken.
  int64_t min;
  int32_t width;
  // Which of the two `fn` is. A flag rather than two job types, the rest of
  // the job being the same either way.
  int32_t scatter;
  // What the lowest slice to throw raised, and which slice that was. Under
  // `par_lock`, which is free here: a throw ends the call, so the lock is
  // taken once rather than per element, and a pair of atomics would need two
  // words kept in step anyway.
  void *err;
  const TsElemOps *err_ops;
  int32_t err_slot;
} TsParJob;

// One data-parallel job in flight at a time. `par_job` is a pointer to the
// caller's stack and the generation counter is one number, so a second thread
// publishing while the first is waiting would leave both waiting on the wrong
// job. Two `node:worker_threads` workers each writing `parMap` is the shape
// that reaches it; a nested call does not, `par_inside` running that one where
// it stands.
static pthread_mutex_t par_job_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t par_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t par_start = PTHREAD_COND_INITIALIZER;
static pthread_cond_t par_done = PTHREAD_COND_INITIALIZER;
static TsParJob *par_job;
// Bumped once per call. A thread that wakes compares it with what it last ran,
// so a spurious wake runs nothing and a thread that was slow to leave the
// previous job does not run this one twice.
static uint64_t par_gen;
// The same number published for readers outside the lock. A thread that has
// just woken reads this rather than taking the lock again.
static uint64_t par_gen_pub;
// Whether anything has been pushed onto a deque since the last sweep found
// nothing. A hint: false may be stale for one turn, which costs a task
// waiting until the next wake and never loses one, because whoever waits on a
// task steals on its behalf.
static int32_t par_pushed;
static int32_t par_finished;
static int32_t par_threads;
static int32_t par_width_cached;

// Whether this thread is already inside a parallel body. A `parMap` written
// inside one would otherwise wait for threads that are all in it, so the inner
// one runs where it stands. Serial is always a correct schedule.
static _Thread_local int32_t par_inside;

static int32_t cpu_count(void) {
  // `TSLLVM_PAR_THREADS` is rayon's `RAYON_NUM_THREADS` under this project's
  // own name, and it is here for the same two reasons: a benchmark comparing
  // against another runtime has to pin both to the same width, and a program
  // sharing a machine with something else needs to leave it room.
  const char *env = getenv("TSLLVM_PAR_THREADS");
  if (env && *env) {
    long w = strtol(env, NULL, 10);
    if (w >= 1 && w <= 1024) return (int32_t)w;
  }
  // Every core, hyperthreads included, and that was measured rather than
  // assumed. `benchmarks/threads/map.ts`'s kernel on this thirty-two thread
  // machine is 165 ms at one, 22 at eight, 21 at sixteen and 15 at
  // thirty-two: the second sixteen are the machine's other hardware threads
  // and they are worth 1.4x on a workload that is arithmetic and nothing else.
  // A cap at the physical count was written here first and cost exactly that.
  long n = sysconf(_SC_NPROCESSORS_ONLN);
  if (n < 1) return 1;
  if (n > 1024) n = 1024;
  return (int32_t)n;
}

// How many ways a call splits. Read once so that `parReduce`'s partials array,
// allocated by the caller before the call, is exactly as long as the number of
// slices that will write into it.
double ts_par_width(void) {
  if (!par_width_cached) par_width_cached = cpu_count();
  return (double)par_width_cached;
}

// How large a thread's stack is and what it is called, both settled before the
// pool starts. The stack matters because a `join` recurses as deep as the data
// is large and every level is a frame; the name is for whoever is reading a
// profile, `top` and `perf` both showing it.
static size_t par_stack;
static char par_name[16];

// `configure`, which has to come before the first parallel call: the threads
// read all three when they are created and nothing here restarts them. Answers
// false where the pool is already running, which the caller reports.
int32_t ts_par_configure(double threads, double stack, void *name) {
  if (par_threads) return 0;
  int32_t w = (int32_t)threads;
  if (w >= 1 && w <= 1024) par_width_cached = w;
  size_t st = (size_t)stack;
  // Under a megabyte a recursive `join` runs out of stack before it runs out
  // of data, which is a crash rather than an answer.
  if (st >= (1u << 20)) par_stack = st;
  if (name) {
    const char *c = tsi_cstr((TsString *)name);
    // `pthread_setname_np` takes fifteen characters and a terminator, and
    // silently fails on a longer one rather than truncating.
    snprintf(par_name, sizeof par_name, "%s", c ? c : "");
  }
  return 1;
}

// The error this slice raised, kept if this is the lowest slice to have raised
// one.
//
// Lowest rather than first to arrive. A slice walks its own range upwards and
// the slices divide the range in order, so the lowest slice holding an error
// is the element a serial loop would have stopped at: which error a `parMap`
// throws is the program's rather than the schedule's, and the same at one
// thread and at thirty-two.
static void publish_err(TsParJob *j, int32_t slot) {
  void *e = NULL;
  const TsElemOps *ops = NULL;
  take_err(&e, &ops);
  if (!e) return;
  pthread_mutex_lock(&par_lock);
  if (!j->err || slot < j->err_slot) {
    void *old = j->err;
    const TsElemOps *old_ops = j->err_ops;
    j->err = e;
    j->err_ops = ops;
    j->err_slot = slot;
    e = old;
    ops = old_ops;
  }
  pthread_mutex_unlock(&par_lock);
  drop_err(e, ops);
}

static void run_slice(TsParJob *j, int32_t slot) {
  int64_t from = j->n * slot / j->width;
  int64_t to = j->n * (slot + 1) / j->width;
  if (j->scatter) {
    TsParScatter run = (TsParScatter)j->fn;
    run(j->closure, j->src, j->dst, j->offsets, from, to, slot);
  } else {
    TsParKernel run = (TsParKernel)j->fn;
    run(j->closure, j->src, j->dst, from, to, slot, j->base);
  }
  publish_err(j, slot);
}

// How many threads are looking for work rather than parked. A `join` that
// pushes wakes the pool only while somebody is asleep, so a program whose
// tasks are all short pays no wake-up at all.
static int32_t par_awake;

// Sleep until there is something to look at. A pool thread has two reasons to
// wake: a data-parallel job was published, or somebody pushed a task.
static void park(uint64_t *seen) {
  pthread_mutex_lock(&par_lock);
  while (par_gen == *seen && !__atomic_load_n(&par_pushed, __ATOMIC_RELAXED)) {
    pthread_cond_wait(&par_start, &par_lock);
  }
  pthread_mutex_unlock(&par_lock);
}

// The name a profile shows, set by the thread on itself.
//
// From inside rather than from `pthread_create`, because the two platforms
// spell the outside version differently and glibc's is behind `_GNU_SOURCE`,
// which this runtime is deliberately compiled without: `os.c` and `fs.c` each
// have a note about the same wall. `prctl` is not behind it and macOS's
// one-argument form names the calling thread, so from inside there is one
// shape that works on both.
static void name_self(void) {
  if (!par_name[0]) return;
#if defined(__APPLE__)
  pthread_setname_np(par_name);
#elif defined(__linux__)
  prctl(PR_SET_NAME, par_name, 0, 0, 0);
#endif
}

static void *par_thread(void *arg) {
  int32_t id = (int32_t)(intptr_t)arg;
  // A finished worker's arena where one is going spare, and its own otherwise.
  // These threads allocate whatever the body they run allocates, and the bump
  // arena is per thread so there is no lock in it.
  tsi_arena_adopt();
  name_self();
  par_inside = 1;
  // Registered before the first sleep, so a thief has somewhere to look and
  // so this thread's own `join` has somewhere to push.
  own_deque();
  uint64_t seen = 0;
  for (;;) {
    park(&seen);
    __atomic_fetch_add(&par_awake, 1, __ATOMIC_RELAXED);

    // A data-parallel slice if one was published for this thread, and then
    // whatever anybody's deque has, until there is nothing anywhere. The two
    // are in one loop because a slice may itself push tasks.
    uint64_t gen = __atomic_load_n(&par_gen_pub, __ATOMIC_ACQUIRE);
    if (gen != seen) {
      seen = gen;
      TsParJob *j = par_job;
      if (j && id < j->width - 1) {
        run_slice(j, id);
        tsi_collect_cycles();
      }
      pthread_mutex_lock(&par_lock);
      par_finished++;
      pthread_cond_signal(&par_done);
      pthread_mutex_unlock(&par_lock);
    }
    // Drain the deques. `par_pushed` is a hint rather than a count: it is
    // cleared when a sweep finds nothing, and a push that races with that sets
    // it again.
    while (steal_one()) {
    }
    tsi_collect_cycles();
    __atomic_store_n(&par_pushed, 0, __ATOMIC_RELAXED);
    __atomic_fetch_sub(&par_awake, 1, __ATOMIC_RELAXED);
  }
  return NULL;
}

// Started on the first call rather than at startup, so a program that never
// writes `parMap` has no threads it did not ask for. One fewer than the width:
// the calling thread runs the last slice itself, which saves a wake-up and
// makes a width of one need no threads at all.
static int32_t par_start_threads(void) {
  if (par_threads) return par_threads;
  int32_t w = (int32_t)ts_par_width();
  pthread_attr_t attr;
  pthread_attr_t *ap = NULL;
  if (par_stack && pthread_attr_init(&attr) == 0) {
    if (pthread_attr_setstacksize(&attr, par_stack) == 0) ap = &attr;
  }
  for (int32_t i = 0; i < w - 1; i++) {
    pthread_t th;
    if (pthread_create(&th, ap, par_thread, (void *)(intptr_t)i) != 0) {
      // As many as were started, which is a correct schedule with fewer
      // slices rather than a failure: the width follows the threads.
      par_width_cached = i + 1;
      break;
    }
    pthread_detach(th);
    par_threads = i + 1;
  }
  if (ap) pthread_attr_destroy(ap);
  if (!par_threads) par_width_cached = 1;
  return par_threads;
}

// Below this the handshake costs more than the split saves. Measured on
// `benchmarks/threads/map.ts`'s kernel: eight slices of four thousand elements
// each is where the parallel time stops falling.
#define TS_PAR_MIN 4096

static void par_dispatch(TsParJob *j) {
  if (j->n <= 0) return;
  int64_t min = j->min > 0 ? j->min : TS_PAR_MIN;
  // One slice, on this thread, for a workload too small to divide and for a
  // body that is already inside one.
  if (par_inside || j->n < min) {
    run_slice(j, 0);
    return;
  }

  // One job in flight at a time. Taken before the pool is told about it and
  // held until every slice is done, so `par_job` and the generation counter
  // describe one job throughout.
  pthread_mutex_lock(&par_job_lock);
  pthread_mutex_lock(&par_lock);
  int32_t threads = par_start_threads();
  j->width = threads + 1;
  // Never so many ways that a slice is smaller than the call asked for. The
  // two passes of a `parFilter` divide the same range with the same minimum,
  // which is what keeps the offsets the first pass wrote true of the second.
  if ((int64_t)j->width > j->n / min) j->width = (int32_t)(j->n / min);
  if (j->width <= 1) {
    pthread_mutex_unlock(&par_lock);
    pthread_mutex_unlock(&par_job_lock);
    run_slice(j, 0);
    return;
  }
  par_job = j;
  par_finished = 0;
  par_gen++;
  __atomic_store_n(&par_gen_pub, par_gen, __ATOMIC_RELEASE);
  pthread_cond_broadcast(&par_start);
  pthread_mutex_unlock(&par_lock);

  // The last slice here, so the calling thread is one of the workers rather
  // than a thread asleep while the others run.
  par_inside = 1;
  run_slice(j, j->width - 1);
  par_inside = 0;

  pthread_mutex_lock(&par_lock);
  while (par_finished < threads) pthread_cond_wait(&par_done, &par_lock);
  par_job = NULL;
  pthread_mutex_unlock(&par_lock);
  pthread_mutex_unlock(&par_job_lock);
}

void ts_par_run(void *fn, void *closure, void *src, void *dst, double n,
                double base, double min) {
  TsParJob j;
  memset(&j, 0, sizeof j);
  j.fn = fn;
  j.closure = closure;
  j.src = src;
  j.dst = dst;
  j.n = (int64_t)n;
  j.base = (int64_t)base;
  j.min = (int64_t)min;
  j.width = 1;
  par_dispatch(&j);
  // Every slice is in by here, which is what makes raising it now safe: the
  // wait above is the happens-before, and nothing else holds the value.
  if (j.err) ts_throw(j.err, j.err_ops);
}

// `parFilter`'s second pass. Through the same splitter, so a scatter is
// divided exactly as the count that produced its offsets was: that is what
// makes slice `k`'s run start where slice `k-1`'s ended.
void ts_par_scatter(void *fn, void *closure, void *src, void *dst, void *offsets,
                    double n, double min) {
  TsParJob j;
  memset(&j, 0, sizeof j);
  j.fn = fn;
  j.closure = closure;
  j.src = src;
  j.dst = dst;
  j.offsets = offsets;
  j.n = (int64_t)n;
  j.min = (int64_t)min;
  j.width = 1;
  j.scatter = 1;
  par_dispatch(&j);
  if (j.err) ts_throw(j.err, j.err_ops);
}

// --------------------------------------------------------------- fork-join
//
// `join(a, b)` is rayon's and the shape is rayon's: push `b`, run `a`, and
// then either pop `b` back and run it too or, if a thief got there first, wait
// for it by *stealing on its behalf* rather than by sleeping. That last part
// is what stops a nest of joins from needing a thread per level.
//
// The task lives on the caller's stack, which is what makes a `join` cost no
// allocation at all. Its lifetime rule is one line: the caller may not return
// until `state` says the task is finished.

// Whoever is parked, told there is something to look at. A hint rather than a
// handshake: a missed wake costs parallelism and never a task, because the
// thread waiting on one steals on its behalf.
static void wake_pool(void) {
  __atomic_store_n(&par_pushed, 1, __ATOMIC_RELAXED);
  if (__atomic_load_n(&par_awake, __ATOMIC_RELAXED) >= par_threads) return;
  pthread_mutex_lock(&par_lock);
  pthread_cond_broadcast(&par_start);
  pthread_mutex_unlock(&par_lock);
}

// The pool, started from wherever the first parallel call comes.
static void ensure_pool(void) {
  if (par_threads) return;
  pthread_mutex_lock(&par_lock);
  par_start_threads();
  pthread_mutex_unlock(&par_lock);
}

// A half that threw does not stop the other one, and it cannot: by the time
// this thread knows, a thief may already be running it, and the task lives on
// this frame's stack so returning before it is done is not an option. Both
// halves run, and the left one's error is the one raised, which is what
// running them in order would have done.
// The runtime's own entry, with the thunks typed. `ts_par_join` below takes
// them as `void *` because that is what the emitter hands over, and C has no
// portable conversion between a function pointer and one.
static void join_thunks(TsParThunk ra, void *ca, void *outa, TsParThunk rb,
                        void *cb, void *outb) {
  ensure_pool();
  TsDeque *d = own_deque();
  TsParTask t = { rb, cb, outb, NULL, NULL, TS_TASK_OPEN };
  void *err = NULL;
  const TsElemOps *err_ops = NULL;
  // No deque and nowhere to push: run them in order, which is what a `join`
  // means when there is nobody to help.
  if (!d || !deque_push(d, &t)) {
    ra(ca, outa);
    take_err(&err, &err_ops);
    rb(cb, outb);
    keep_err(&err, &err_ops);
    if (err) ts_throw(err, err_ops);
    return;
  }
  wake_pool();
  ra(ca, outa);
  take_err(&err, &err_ops);

  // What is on our own end, newest first. Anything the first half left behind
  // is ours to finish before the task we are waiting for.
  for (;;) {
    TsParTask *p = deque_pop(d);
    if (!p) break;
    if (p == &t) {
      rb(cb, outb);
      keep_err(&err, &err_ops);
      __atomic_store_n(&t.state, TS_TASK_DONE, __ATOMIC_RELEASE);
      if (err) ts_throw(err, err_ops);
      return;
    }
    run_task(p);
  }

  // Stolen. Wait by working: anybody's task will do, and running one is what
  // makes the thread that took ours get to it sooner.
  while (__atomic_load_n(&t.state, __ATOMIC_ACQUIRE) != TS_TASK_DONE) {
    if (!steal_one()) sched_yield();
  }
  // The acquire above is what makes these two safe to read: whoever ran the
  // task wrote them before the release that ended the wait.
  if (err) {
    drop_err(t.err, t.err_ops);
  } else {
    err = t.err;
    err_ops = t.err_ops;
  }
  if (err) ts_throw(err, err_ops);
}

void ts_par_join(void *fa, void *ca, void *outa, void *fb, void *cb, void *outb) {
  join_thunks((TsParThunk)fa, ca, outa, (TsParThunk)fb, cb, outb);
}

// ---------------------------------------------------------- the sort
//
// A parallel merge sort over a typed array, in place and numeric.
//
// The elements are lifted to doubles for the same reason the sequential sort
// lifts them: every width a typed array can hold round-trips exactly through
// one, so a single comparison serves thirteen and the recursion below moves
// eight bytes whatever the array is.
//
// The shape is `join`'s and the merge is the only new code. Two halves are
// sorted at once and merged into the buffer the caller wants the answer in,
// and the two buffers swap at every level: an alternating merge sort copies
// nothing back, which is what makes the merge the only pass over the data.
// The invariant that makes the swap work is that both buffers hold the same
// elements when a level begins, which the copy before the first call
// establishes and every level preserves.

// Below this a slice is sorted where it stands. The handshake a `join` costs
// is 96 nanoseconds and sorting four thousand doubles is far more, so the
// cutoff is about the recursion's own depth rather than the split's: past it
// the deque holds more tasks than the pool can use and every one of them is a
// lock.
#define TS_SORT_MIN 4096

// How two elements are ordered.
//
// `fn` null is the numeric order every typed array's own `sort` uses with no
// comparator, and is the only order the runtime has of its own. Where the
// program wrote one, what is sorted is not the elements but their *indices*:
// this sort is over doubles and an index is one, so one sort serves a width
// and a pointer both, and the numeric sort beside it is untouched. `fn` is a
// thunk the emitter wrote, which reads the two elements out of the array and
// calls the lifted comparator with them.
typedef double (*TsSortCmp)(void *env, void *arr, int64_t i, int64_t j);

typedef struct TsCmp {
  TsSortCmp fn;
  void *env;
  void *arr;
} TsCmp;

static inline int cmp_at(TsCmp *c, double a, double b) {
  if (!c->fn) return tsi_num_order(a, b);
  double r = c->fn(c->env, c->arr, (int64_t)a, (int64_t)b);
  // A comparator's answer is a number and only its sign is read, which is
  // what the specification says: `NaN` is treated as zero, exactly as
  // `Array.prototype.sort` treats it.
  return r < 0 ? -1 : (r > 0 ? 1 : 0);
}

typedef struct TsSortHalf {
  double *from;
  double *into;
  int64_t lo, hi;
  TsCmp *cmp;
} TsSortHalf;

// Merging two sorted runs, in parallel.
//
// The merge at the top of the tree touches every element and a plain merge
// sort does it on one thread, which is what its speed-up is bounded by: the
// top merge, then two of half the size, then four, is half the data again
// however many threads are running. So a merge worth splitting is split the
// way rayon's is: halve the longer run, find where that element belongs in the
// other by binary search, and the two pieces either side merge into disjoint
// ranges of the output.
//
// The bound differs by which run was halved, and that is what keeps the order
// stable: an element from the left run comes before an equal one from the
// right, so halving the left looks for the first element *not less* than it
// and halving the right looks for the first *greater*. Nothing here can see
// the difference, `tsi_num_order` answering zero only for the same value, but
// the two searches cost the same and one of them is right.
#define TS_MERGE_MIN 32768

typedef struct TsMergePart {
  const double *v;
  int64_t alo, ahi, blo, bhi;
  double *out;
  int64_t olo;
  TsCmp *cmp;
} TsMergePart;

static void merge_runs(const double *v, int64_t alo, int64_t ahi, int64_t blo,
                       int64_t bhi, double *out, int64_t olo, TsCmp *c);

static void merge_part(void *closure, void *out) {
  (void)out;
  TsMergePart *m = closure;
  merge_runs(m->v, m->alo, m->ahi, m->blo, m->bhi, m->out, m->olo, m->cmp);
}

// The first index in `[lo, hi)` whose element is not less than `key`, and the
// first that is greater.
static int64_t lower_bound(const double *v, int64_t lo, int64_t hi, double key, TsCmp *c) {
  while (lo < hi) {
    int64_t mid = lo + (hi - lo) / 2;
    if (cmp_at(c, v[mid], key) < 0) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

static int64_t upper_bound(const double *v, int64_t lo, int64_t hi, double key, TsCmp *c) {
  while (lo < hi) {
    int64_t mid = lo + (hi - lo) / 2;
    if (cmp_at(c, v[mid], key) <= 0) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

static void merge_runs(const double *v, int64_t alo, int64_t ahi, int64_t blo,
                       int64_t bhi, double *out, int64_t olo, TsCmp *c) {
  int64_t na = ahi - alo, nb = bhi - blo;
  if (na + nb <= TS_MERGE_MIN || na == 0 || nb == 0) {
    int64_t i = alo, j = blo, k = olo;
    // The one loop in the sort that runs per element, so the order is chosen
    // once for the whole run rather than at each of them. Asking `cmp_at` per
    // element cost the numeric sort 6%, measured at eight threads on eight
    // million doubles: 88 ms against 83. Everything else here runs a
    // logarithm of times and asks once.
    if (!c->fn) {
      while (i < ahi && j < bhi) {
        out[k++] = tsi_num_order(v[i], v[j]) <= 0 ? v[i++] : v[j++];
      }
    } else {
      while (i < ahi && j < bhi) {
        out[k++] = cmp_at(c, v[i], v[j]) <= 0 ? v[i++] : v[j++];
      }
    }
    while (i < ahi) out[k++] = v[i++];
    while (j < bhi) out[k++] = v[j++];
    return;
  }
  int64_t am, bm;
  if (na >= nb) {
    am = alo + na / 2;
    bm = lower_bound(v, blo, bhi, v[am], c);
  } else {
    bm = blo + nb / 2;
    am = upper_bound(v, alo, ahi, v[bm], c);
  }
  int64_t split = olo + (am - alo) + (bm - blo);
  TsMergePart left = { v, alo, am, blo, bm, out, olo, c };
  TsMergePart right = { v, am, ahi, bm, bhi, out, split, c };
  join_thunks(merge_part, &left, NULL, merge_part, &right, NULL);
}

static void sort_range(double *from, int64_t lo, int64_t hi, double *into, TsCmp *c);

static void sort_half(void *closure, void *out) {
  (void)out;
  TsSortHalf *h = closure;
  sort_range(h->from, h->lo, h->hi, h->into, h->cmp);
}

// The order this sort's own comparison gives, as the shape `tsi_sort_f64_by`
// takes: one loop serves this leaf and a typed array's own comparator sort,
// which is the same merge asked a different question.
static int par_order(void *ctx, double a, double b) {
  return cmp_at(ctx, a, b);
}

// The leaf, which is `tsi_sort_f64` where the order is the numeric one.
//
// That one has the comparison inlined at every step, which is what it is for,
// and the comparator path pays an indirect call per comparison the way a
// comparator does anywhere. Keeping the two apart is what keeps the numeric
// sort exactly what it was.
static void sort_leaf(double *a, double *tmp, int64_t n, TsCmp *c) {
  if (!c->fn) tsi_sort_f64(a, tmp, n);
  else tsi_sort_f64_by(a, tmp, n, par_order, c);
}

// `from[lo..hi)` and `into[lo..hi)` hold the same elements; this leaves
// `into[lo..hi)` sorted and `from[lo..hi)` as scratch.
static void sort_range(double *from, int64_t lo, int64_t hi, double *into, TsCmp *c) {
  int64_t n = hi - lo;
  if (n < 2) return;
  if (n <= TS_SORT_MIN) {
    // `from[lo..hi)` holds the same elements and nothing reads it after this,
    // so the leaf's scratch is already in hand.
    sort_leaf(into + lo, from + lo, n, c);
    return;
  }
  int64_t mid = lo + n / 2;
  // The halves swap the two buffers, so they leave their answers in `from`
  // and the merge below reads them there.
  TsSortHalf a = { into, from, lo, mid, c };
  TsSortHalf b = { into, from, mid, hi, c };
  join_thunks(sort_half, &a, NULL, sort_half, &b, NULL);
  merge_runs(from, lo, mid, mid, hi, into, lo, c);
}

// `parSort(xs, cmp)`: the same sort with the order the program wrote.
//
// The *indices* are sorted rather than the elements, which is what lets one
// sort serve a width and a pointer both: this sort is over doubles and an
// index is one. What it costs is a permutation pass at the end; what it buys
// is that the numeric sort above is exactly what it was, and that an array of
// records sorts through the same machinery a `Float64Array` does.
//
// The array and everything under it is handed to the threads by the caller,
// before the pool wakes, exactly as a `parMap`'s is.
void *ts_par_sort_by(void *arr, TsSortCmp fn, void *env) {
  TsArray *a = arr;
  ts_array_dup(a);
  if (a->len < 2) return a;
  int64_t n = a->len;
  size_t bytes = (size_t)n * sizeof(double);
  double *answer = tsi_xalloc_uninit_k(bytes, TS_K_MISC);
  double *scratch = tsi_xalloc_uninit_k(bytes, TS_K_MISC);
  for (int64_t i = 0; i < n; i++) answer[i] = (double)i;
  TsCmp c = { fn, env, a };
  if (n <= TS_SORT_MIN) {
    sort_leaf(answer, scratch, n, &c);
  } else {
    memcpy(scratch, answer, bytes);
    ensure_pool();
    sort_range(scratch, 0, n, answer, &c);
  }
  tsi_stat_release(bytes);
  free(scratch);
  // The permutation, through a copy of the payload: an element moves as its
  // own bytes whatever they are, and a permutation moves every reference
  // exactly once, so nothing is counted here.
  size_t payload = (size_t)(n * a->elem_size);
  char *old_bytes = tsi_xalloc_uninit_k(payload, TS_K_MISC);
  memcpy(old_bytes, a->data, payload);
  for (int64_t k = 0; k < n; k++) {
    int64_t from = (int64_t)answer[k];
    memcpy(a->data + k * a->elem_size, old_bytes + from * a->elem_size,
           (size_t)a->elem_size);
  }
  tsi_stat_release(payload);
  free(old_bytes);
  tsi_stat_release(bytes);
  free(answer);
  // A comparator that threw stopped on the thread that ran it, and this is
  // the thread that started the call. Raised here rather than from inside the
  // sort so that the two buffers above go back first.
  void *e = NULL;
  const TsElemOps *ops = NULL;
  take_err(&e, &ops);
  if (e) ts_throw(e, ops);
  return a;
}

void *ts_par_sort(void *arr, double width) {
  TsArray *a = arr;
  ts_array_dup(a);
  if (a->len < 2) return a;
  TsPrim p = (TsPrim)(int64_t)width;
  size_t bytes = (size_t)a->len * sizeof(double);
  // A `Float64Array`'s payload already *is* the doubles, so it is sorted where
  // it stands. Every other width is lifted, and the lift is a loop per width
  // rather than `tsi_prim_load` per element: that one switches on the width
  // inside the loop, which on eight million elements is the sort's own cost
  // again.
  double *answer;
  // A view may start at any byte of the buffer under it, so the payload is
  // reached through `memcpy` here exactly as `tsi_prim_load` reaches it: the
  // copy of eight bytes is a single load and the alignment is not this side's
  // to assume.
  int in_place = p == TS_P_F64 && (uintptr_t)a->data % sizeof(double) == 0;
  int64_t sz = a->elem_size;
  if (in_place) {
    memcpy(&answer, &a->data, sizeof answer);
  } else {
    answer = tsi_xalloc_uninit_k(bytes, TS_K_MISC);
    const char *d = a->data;
    // A loop per width rather than `tsi_prim_load` per element, which
    // switches on the width inside the loop: on eight million elements that
    // dispatch is the sort's own cost again.
    switch (p) {
      case TS_P_F64:
        for (int64_t i = 0; i < a->len; i++) memcpy(&answer[i], d + i * 8, 8);
        break;
      case TS_P_I32:
        for (int64_t i = 0; i < a->len; i++) {
          int32_t v;
          memcpy(&v, d + i * 4, 4);
          answer[i] = v;
        }
        break;
      case TS_P_U32:
        for (int64_t i = 0; i < a->len; i++) {
          uint32_t v;
          memcpy(&v, d + i * 4, 4);
          answer[i] = v;
        }
        break;
      case TS_P_F32:
        for (int64_t i = 0; i < a->len; i++) {
          float v;
          memcpy(&v, d + i * 4, 4);
          answer[i] = (double)v;
        }
        break;
      default:
        for (int64_t i = 0; i < a->len; i++) {
          answer[i] = tsi_prim_load(d + i * sz, p);
        }
    }
  }
  // Both buffers hold the same elements before the first level, which is the
  // invariant every level after it preserves, and the small case wants the
  // scratch anyway.
  double *scratch = tsi_xalloc_uninit_k(bytes, TS_K_MISC);
  if (a->len <= TS_SORT_MIN) {
    tsi_sort_f64(answer, scratch, a->len);
  } else {
    memcpy(scratch, answer, bytes);
    ensure_pool();
    TsCmp numeric = { NULL, NULL, NULL };
    sort_range(scratch, 0, a->len, answer, &numeric);
  }
  tsi_stat_release(bytes);
  free(scratch);
  if (!in_place) {
    char *d = a->data;
    switch (p) {
      case TS_P_F64:
        for (int64_t i = 0; i < a->len; i++) memcpy(d + i * 8, &answer[i], 8);
        break;
      case TS_P_F32:
        for (int64_t i = 0; i < a->len; i++) {
          float v = (float)answer[i];
          memcpy(d + i * 4, &v, 4);
        }
        break;
      default:
        // Every other width goes back through the store that knows its
        // wrapping: a `Uint8Array` takes the low byte and a `Uint8ClampedArray`
        // saturates, and neither falls out of a cast.
        for (int64_t i = 0; i < a->len; i++) {
          tsi_prim_store(d + i * sz, p, answer[i]);
        }
    }
    tsi_stat_release(bytes);
    free(answer);
  }
  return a;
}

// One task with nobody waiting on it, which is what a scope's `spawn` is.
//
// The scope owns the tasks rather than the caller's stack, because `spawn`
// returns before the task runs and the frame that called it may be gone by
// then. Leaving the scope waits for every one of them, which is the same
// helping wait `join` does.
typedef struct TsParScope {
  // Counted like everything else the allocator hands out, and thread-local:
  // nothing but the body can name a scope, and the body runs where `scope`
  // was written. Closing is what waits; the count is what frees.
  int32_t rc;
  int32_t kind;
  TsParTask **tasks;
  int32_t n, cap;
  // What the earliest-spawned task to throw raised, and which task that was.
  // The tasks are waited for newest first, so the index is what keeps the
  // answer the program's rather than the order they happened to finish in.
  void *err;
  const TsElemOps *err_ops;
  int32_t err_at;
} TsParScope;

static void scope_err(TsParScope *sc, int32_t at, void *e, const TsElemOps *ops) {
  if (!e) return;
  if (sc->err && at > sc->err_at) {
    drop_err(e, ops);
    return;
  }
  drop_err(sc->err, sc->err_ops);
  sc->err = e;
  sc->err_ops = ops;
  sc->err_at = at;
}

// Every task waited for and freed, with the earliest error left on the scope.
//
// Both ways out of a scope come here. `close` is the ordinary one and raises
// what this leaves; `drop` is the one an exception took, and a task still
// holds a pointer into the frame that spawned it either way, so the waiting is
// not optional.
static void scope_drain(TsParScope *sc) {
  // What an exception already in flight is carrying. A task run from here may
  // raise one of its own, and a raise writes these two before it looks for a
  // handler, so without this the handler already on its way would read the
  // wrong value. `drop` reaches here on exactly that path.
  void *held = tsi_exc;
  const TsElemOps *held_ops = tsi_exc_ops;
  // Newest first, which is the order they would have come off our own deque.
  for (int32_t i = sc->n - 1; i >= 0; i--) {
    TsParTask *t = sc->tasks[i];
    while (__atomic_load_n(&t->state, __ATOMIC_ACQUIRE) != TS_TASK_DONE) {
      // Ours if it is still on our deque, and otherwise somebody has it and
      // the best thing to do is take a piece of whatever else is going.
      TsDeque *d = my_deque;
      TsParTask *p = d ? deque_pop(d) : NULL;
      if (p) {
        run_task(p);
        continue;
      }
      if (!steal_one()) sched_yield();
    }
    scope_err(sc, i, t->err, t->err_ops);
    ts_closure_drop(t->closure);
    free(t);
  }
  free(sc->tasks);
  sc->tasks = NULL;
  sc->n = 0;
  sc->cap = 0;
  tsi_exc = held;
  tsi_exc_ops = held_ops;
}

void *ts_par_scope_open(void) {
  TsParScope *sc = ts_alloc((int64_t)sizeof(TsParScope));
  memset(sc, 0, sizeof *sc);
  sc->rc = 1;
  sc->kind = TS_OBJ_PAR_SCOPE;
  ensure_pool();
  return sc;
}

void ts_par_scope_dup(void *p) {
  TsParScope *sc = p;
  if (!sc || sc->rc == TS_RC_PERSISTENT) return;
  sc->rc++;
}

void ts_par_scope_drop(void *p) {
  TsParScope *sc = p;
  if (!sc || sc->rc == TS_RC_PERSISTENT) return;
  if (--sc->rc > 0) return;
  // Usually `close` has already waited and left nothing to do. A scope
  // reaching zero with tasks still on it is one whose body threw, so the close
  // never ran and this is the last chance to wait for them; their own errors
  // go with the one already in flight.
  scope_drain(sc);
  drop_err(sc->err, sc->err_ops);
  ts_free(sc, (int64_t)sizeof(TsParScope));
}

TS_ELEM_OPS(ts_elem_par_scope, void, ts_par_scope_dup, ts_par_scope_drop);

void ts_par_scope_spawn(void *scope, void *fn, void *closure, void *out) {
  TsParScope *sc = scope;
  if (sc->n == sc->cap) {
    int32_t cap = sc->cap ? sc->cap * 2 : 8;
    TsParTask **grown = realloc(sc->tasks, (size_t)cap * sizeof *grown);
    if (!grown) {
      // Run it here rather than lose it. Fewer threads is a schedule; a task
      // that never ran is a wrong answer.
      void *e = NULL;
      const TsElemOps *ops = NULL;
      ((TsParThunk)fn)(closure, out);
      take_err(&e, &ops);
      scope_err(sc, sc->n, e, ops);
      return;
    }
    sc->tasks = grown;
    sc->cap = cap;
  }
  TsParTask *t = calloc(1, sizeof *t);
  if (!t) {
    // Run it here rather than lose it, and take no reference: the call is over
    // before this returns, so the caller's own is enough.
    void *e = NULL;
    const TsElemOps *ops = NULL;
    ((TsParThunk)fn)(closure, out);
    take_err(&e, &ops);
    scope_err(sc, sc->n, e, ops);
    return;
  }
  t->run = (TsParThunk)fn;
  t->closure = closure;
  t->out = out;
  // A reference of the task's own, and this is what `spawn` needs that `join`
  // does not: `join` holds its two closures across the call, so they cannot go
  // while a thief has one, and `spawn` returns before its task has run. The
  // release pass then frees the closure at what looks like its last use, and
  // the task runs through a pointer to a block the allocator has handed out
  // again. Two of eight elements came back zero, which is what that looks
  // like from the outside.
  ts_obj_dup(closure);
  sc->tasks[sc->n++] = t;
  TsDeque *d = own_deque();
  if (!d || !deque_push(d, t)) {
    // Nowhere to push, so it runs here and now. It is still on the scope's
    // list, so `close` finds it done and gives back the reference above.
    run_task(t);
    return;
  }
  wake_pool();
}

void ts_par_scope_close(void *scope) {
  TsParScope *sc = scope;
  scope_drain(sc);
  void *e = sc->err;
  const TsElemOps *ops = sc->err_ops;
  sc->err = NULL;
  sc->err_ops = NULL;
  if (e) ts_throw(e, ops);
}
