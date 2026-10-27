// A fixed pool of threads, started on the first piece of work.
//
// One pool serves the whole process, the way libuv's does, because the threads
// are there to absorb blocking syscalls rather than to belong to anything. The
// completions are per loop, so a thread finishing work posts it back to the
// loop that asked and wakes that loop and no other.
#include "pool.h"

#include <errno.h>
#include <string.h>
#if !defined(__wasi__)
#include <sys/resource.h>
#endif
#include <unistd.h>

// Four is libuv's default and the number a file workload saturates well before
// it saturates a disk. It is not per core: these threads are blocked on a
// syscall rather than running, so more of them buys queueing rather than
// throughput.
#define TS_POOL_THREADS 4

static pthread_mutex_t pool_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t pool_ready = PTHREAD_COND_INITIALIZER;
static TsWork *pool_head;
static TsWork *pool_tail;
static int32_t pool_started;

static void *pool_thread(void *unused) {
  (void)unused;
  for (;;) {
    pthread_mutex_lock(&pool_lock);
    while (!pool_head) pthread_cond_wait(&pool_ready, &pool_lock);
    TsWork *w = pool_head;
    pool_head = w->next;
    if (!pool_head) pool_tail = NULL;
    __atomic_fetch_add(&w->home->running, 1, __ATOMIC_RELAXED);
    pthread_mutex_unlock(&pool_lock);

    w->run(w);

    // Posted back before the wake, so a loop that wakes finds the work rather
    // than an empty queue and another sleep. The wake is under the lock
    // because a loop that is ending closes the poller the wake writes to,
    // and it closes it only once it has seen nothing in flight.
    TsQueue *q = w->home;
    pthread_mutex_lock(&q->lock);
    w->next = NULL;
    if (q->tail) q->tail->next = w;
    else q->head = w;
    q->tail = w;
    tsi_poll_wake(q->wake);
    __atomic_fetch_sub(&q->running, 1, __ATOMIC_RELAXED);
    if (--q->inflight == 0 && q->retiring) pthread_cond_signal(&q->drained);
    pthread_mutex_unlock(&q->lock);
  }
  return NULL;
}

// Started on the first piece of work rather than at startup, so a program that
// never reads a file never has four threads it did not ask for.
static int pool_start(void) {
  if (pool_started) return 1;
  tsi_threads_will_start();
  for (int i = 0; i < TS_POOL_THREADS; i++) {
    pthread_t th;
    if (pthread_create(&th, NULL, pool_thread, NULL) != 0) return 0;
    pthread_detach(th);
  }
  pool_started = 1;
  return 1;
}

int tsi_pool_arm(TsQueue *q) {
  if (q->ready) return 1;
  if (pthread_mutex_init(&q->lock, NULL) != 0) return 0;
  if (pthread_cond_init(&q->drained, NULL) != 0) {
    pthread_mutex_destroy(&q->lock);
    return 0;
  }
  q->ready = 1;
  return 1;
}

void tsi_pool_quiesce(TsQueue *q) {
  if (!q->ready) return;
  pthread_mutex_lock(&q->lock);
  q->retiring = 1;
  while (q->inflight > 0) pthread_cond_wait(&q->drained, &q->lock);
  pthread_mutex_unlock(&q->lock);
}

int tsi_pool_submit(TsQueue *q, TsWork *w) {
  if (!tsi_pool_arm(q)) return 0;
#if defined(__wasi__) && !defined(__wasm_atomics__)
  // No threads to absorb a blocking call, so the work runs here and its
  // completion is posted the way a pool thread would have posted it: on the
  // queue, for the loop's next turn. What a program observes is the order
  // node gives it, the callback after the statement that asked, and what it
  // pays is the syscall's own time on the one thread there is. The threaded
  // triple has `pthread_create` and takes the pool below.
  w->home = q;
  w->run(w);
  tsi_pool_post(q, w);
  return 1;
#endif
  pthread_mutex_lock(&pool_lock);
  if (!pool_start()) {
    pthread_mutex_unlock(&pool_lock);
    return 0;
  }
  // Counted before the work is queued: a thread can finish and post the
  // completion before this returns, and a loop that saw zero in between would
  // call itself deadlocked.
  pthread_mutex_lock(&q->lock);
  q->outstanding++;
  q->inflight++;
  pthread_mutex_unlock(&q->lock);

  // Set here rather than by the caller: a pool thread reads it to find where
  // to post the answer, and forgetting it is a crash on another thread.
  w->home = q;
  w->next = NULL;
  if (pool_tail) pool_tail->next = w;
  else pool_head = w;
  pool_tail = w;
  pthread_cond_signal(&pool_ready);
  pthread_mutex_unlock(&pool_lock);
  return 1;
}

void tsi_pool_post(TsQueue *q, TsWork *w) {
  pthread_mutex_lock(&q->lock);
  // In flight from here, exactly as a submit counts it: what takes it back out
  // is the same `tsi_pool_take` the pool's own completions go through.
  q->outstanding++;
  w->next = NULL;
  if (q->tail) q->tail->next = w;
  else q->head = w;
  q->tail = w;
  tsi_poll_wake(q->wake);
  pthread_mutex_unlock(&q->lock);
}

void tsi_pool_hold(TsQueue *q, int64_t delta) {
  pthread_mutex_lock(&q->lock);
  q->outstanding += delta;
  pthread_mutex_unlock(&q->lock);
}

TsWork *tsi_pool_steal(TsQueue *q) {
  if (!q->ready) return NULL;
  pthread_mutex_lock(&pool_lock);
  TsWork *w = pool_head;
  // Only this loop's own work. Another loop's completion has to go back to the
  // thread that asked for it, and running it here would post it there from the
  // wrong side. Nor while a pool thread runs work of this loop's: that work
  // was asked for first and is already under way, and finishing a later
  // piece here would hand the loop the two completions in the other order,
  // a file's `close` ahead of the `write` before it, where libuv's queue
  // gives them in the order they finish.
  if (!w || w->home != q || __atomic_load_n(&q->running, __ATOMIC_RELAXED) > 0) {
    pthread_mutex_unlock(&pool_lock);
    return NULL;
  }
  pool_head = w->next;
  if (!pool_head) pool_tail = NULL;
  pthread_mutex_unlock(&pool_lock);
  w->next = NULL;
  // Taken out of flight here rather than in the completion, because the
  // completion this one gets is the caller running `done` directly.
  pthread_mutex_lock(&q->lock);
  q->outstanding--;
  q->inflight--;
  pthread_mutex_unlock(&q->lock);
  return w;
}

int tsi_pool_withdraw(TsQueue *q, TsWork *w) {
  if (!q->ready) return 0;
  pthread_mutex_lock(&pool_lock);
  TsWork **at = &pool_head;
  TsWork *prev = NULL;
  while (*at && *at != w) {
    prev = *at;
    at = &(*at)->next;
  }
  if (!*at) {
    pthread_mutex_unlock(&pool_lock);
    return 0;
  }
  *at = w->next;
  if (pool_tail == w) pool_tail = prev;
  pthread_mutex_unlock(&pool_lock);
  w->next = NULL;
  // Out of flight here, exactly as `tsi_pool_steal` takes it out: the
  // completion this work gets is the caller's own and never reaches the queue.
  pthread_mutex_lock(&q->lock);
  q->outstanding--;
  q->inflight--;
  pthread_mutex_unlock(&q->lock);
  return 1;
}

TsWork *tsi_pool_take(TsQueue *q) {
  if (!q->ready) return NULL;
  pthread_mutex_lock(&q->lock);
  TsWork *w = q->head;
  if (w) {
    q->head = w->next;
    if (!q->head) q->tail = NULL;
    q->outstanding--;
  }
  pthread_mutex_unlock(&q->lock);
  if (w) w->next = NULL;
  return w;
}

TsWork *tsi_pool_take_all(TsQueue *q) {
  if (!q->ready) return NULL;
  pthread_mutex_lock(&q->lock);
  TsWork *all = q->head;
  q->head = q->tail = NULL;
  pthread_mutex_unlock(&q->lock);
  return all;
}

void tsi_pool_delivered(TsQueue *q) {
  pthread_mutex_lock(&q->lock);
  q->outstanding--;
  pthread_mutex_unlock(&q->lock);
}

int64_t tsi_pool_outstanding(TsQueue *q) {
  if (!q->ready) return 0;
  pthread_mutex_lock(&q->lock);
  int64_t n = q->outstanding;
  pthread_mutex_unlock(&q->lock);
  return n;
}

int tsi_program_thread(pthread_t *t, size_t stack, void *(*fn)(void *), void *arg) {
  if (!stack) {
    stack = (size_t)8 << 20;
#if !defined(__wasi__)
    struct rlimit rl;
    if (getrlimit(RLIMIT_STACK, &rl) == 0 && rl.rlim_cur != RLIM_INFINITY && rl.rlim_cur >= (1u << 20))
      stack = (size_t)rl.rlim_cur;
#endif
  }
  tsi_threads_will_start();
  pthread_attr_t attr;
  if (pthread_attr_init(&attr) != 0) return pthread_create(t, NULL, fn, arg);
  int e = pthread_attr_setstacksize(&attr, stack);
  e = pthread_create(t, e == 0 ? &attr : NULL, fn, arg);
  pthread_attr_destroy(&attr);
  return e;
}
