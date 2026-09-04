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
#include "rt.h"

#include <pthread.h>
#include <string.h>
#include <unistd.h>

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

typedef struct TsParJob {
  TsParKernel fn;
  void *closure;
  void *src;
  void *dst;
  int64_t n;
  int64_t base;
  int32_t width;
} TsParJob;

static pthread_mutex_t par_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t par_start = PTHREAD_COND_INITIALIZER;
static pthread_cond_t par_done = PTHREAD_COND_INITIALIZER;
static TsParJob *par_job;
// Bumped once per call. A thread that wakes compares it with what it last ran,
// so a spurious wake runs nothing and a thread that was slow to leave the
// previous job does not run this one twice.
static uint64_t par_gen;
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

static void run_slice(TsParJob *j, int32_t slot) {
  int64_t from = j->n * slot / j->width;
  int64_t to = j->n * (slot + 1) / j->width;
  j->fn(j->closure, j->src, j->dst, from, to, slot, j->base);
}

static void *par_thread(void *arg) {
  int32_t id = (int32_t)(intptr_t)arg;
  // A finished worker's arena where one is going spare, and its own otherwise.
  // These threads allocate whatever the body they run allocates, and the bump
  // arena is per thread so there is no lock in it.
  tsi_arena_adopt();
  par_inside = 1;
  uint64_t seen = 0;
  for (;;) {
    pthread_mutex_lock(&par_lock);
    while (par_gen == seen) pthread_cond_wait(&par_start, &par_lock);
    seen = par_gen;
    TsParJob *j = par_job;
    pthread_mutex_unlock(&par_lock);

    if (j && id < j->width - 1) run_slice(j, id);

    pthread_mutex_lock(&par_lock);
    par_finished++;
    pthread_cond_signal(&par_done);
    pthread_mutex_unlock(&par_lock);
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
  for (int32_t i = 0; i < w - 1; i++) {
    pthread_t th;
    if (pthread_create(&th, NULL, par_thread, (void *)(intptr_t)i) != 0) {
      // As many as were started, which is a correct schedule with fewer
      // slices rather than a failure: the width follows the threads.
      par_width_cached = i + 1;
      break;
    }
    pthread_detach(th);
    par_threads = i + 1;
  }
  if (!par_threads) par_width_cached = 1;
  return par_threads;
}

// Below this the handshake costs more than the split saves. Measured on
// `benchmarks/threads/map.ts`'s kernel: eight slices of four thousand elements
// each is where the parallel time stops falling.
#define TS_PAR_MIN 4096

void ts_par_run(void *fn, void *closure, void *src, void *dst, double n,
                double base) {
  TsParJob j;
  j.fn = (TsParKernel)fn;
  j.closure = closure;
  j.src = src;
  j.dst = dst;
  j.n = (int64_t)n;
  j.base = (int64_t)base;
  j.width = 1;
  if (j.n <= 0) return;

  // One slice, on this thread, for a workload too small to divide and for a
  // body that is already inside one.
  if (par_inside || j.n < TS_PAR_MIN) {
    j.fn(closure, src, dst, 0, j.n, 0, j.base);
    return;
  }

  pthread_mutex_lock(&par_lock);
  int32_t threads = par_start_threads();
  j.width = threads + 1;
  if (j.width <= 1) {
    pthread_mutex_unlock(&par_lock);
    j.fn(closure, src, dst, 0, j.n, 0, j.base);
    return;
  }
  par_job = &j;
  par_finished = 0;
  par_gen++;
  pthread_cond_broadcast(&par_start);
  pthread_mutex_unlock(&par_lock);

  // The last slice here, so the calling thread is one of the workers rather
  // than a thread asleep while the others run.
  par_inside = 1;
  run_slice(&j, j.width - 1);
  par_inside = 0;

  pthread_mutex_lock(&par_lock);
  while (par_finished < threads) pthread_cond_wait(&par_done, &par_lock);
  par_job = NULL;
  pthread_mutex_unlock(&par_lock);
}
