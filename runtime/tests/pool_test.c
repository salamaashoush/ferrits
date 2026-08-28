// The threadpool, checked at the C level.
//
// Nothing in a compiled program reaches this yet, so this is the only thing
// holding it. The three properties the loop depends on are that work runs
// somewhere else, that its answer comes back on the thread that asked, and
// that the count of what is in flight is never zero while something can still
// happen: a loop that saw zero there would call itself deadlocked and exit.
#include "../pool.h"

#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static int failed = 0;

static void check(const char *what, int ok, const char *detail) {
  printf("%-4s  %s%s%s\n", ok ? "ok" : "FAIL", what, detail[0] ? " " : "", detail);
  if (!ok) failed = 1;
}

typedef struct {
  TsWork w;
  int input;
  int output;
  pthread_t ran_on;
  pthread_t done_on;
} Doubling;

static void doubling_run(TsWork *w) {
  Doubling *d = (Doubling *)w;
  d->output = d->input * 2;
  d->ran_on = pthread_self();
}

static void doubling_done(TsWork *w) {
  Doubling *d = (Doubling *)w;
  d->done_on = pthread_self();
}

// `usleep` left POSIX in 2008, so it is hidden wherever the namespace is the
// standard one. This is the replacement it names.
static void nap_ms(long ms) {
  struct timespec t = {ms / 1000, (ms % 1000) * 1000000L};
  nanosleep(&t, NULL);
}

// A drain that gives the pool time to finish rather than spinning on an empty
// queue, which is what the loop does through the poller's wake.
static TsWork *wait_for_one(TsQueue *q) {
  for (int i = 0; i < 2000; i++) {
    TsWork *w = tsi_pool_take(q);
    if (w) return w;
    nap_ms(1);
  }
  return NULL;
}

static void work_runs_elsewhere_and_answers_here(TsQueue *q) {
  Doubling d;
  memset(&d, 0, sizeof d);
  d.w.run = doubling_run;
  d.w.done = doubling_done;
  d.input = 21;
  pthread_t here = pthread_self();

  if (!tsi_pool_submit(q, &d.w)) {
    check("work runs elsewhere", 0, "could not submit");
    return;
  }
  TsWork *back = wait_for_one(q);
  if (!back) {
    check("work runs elsewhere", 0, "no completion arrived");
    return;
  }
  back->done(back);
  char detail[96];
  snprintf(detail, sizeof detail, "(%d doubled to %d)", d.input, d.output);
  check("work runs elsewhere", d.output == 42 && !pthread_equal(d.ran_on, here), detail);
  check("its answer comes back here", pthread_equal(d.done_on, here), "");
}

// Counted from before the work is queued, because a pool thread can finish and
// post the completion before `submit` has even returned.
static void outstanding_never_dips(TsQueue *q) {
  Doubling d;
  memset(&d, 0, sizeof d);
  d.w.run = doubling_run;
  d.w.done = doubling_done;
  d.input = 1;

  int64_t before = tsi_pool_outstanding(q);
  tsi_pool_submit(q, &d.w);
  int64_t during = tsi_pool_outstanding(q);
  TsWork *back = wait_for_one(q);
  if (back) back->done(back);
  int64_t after = tsi_pool_outstanding(q);
  char detail[80];
  snprintf(detail, sizeof detail, "(%lld then %lld then %lld)", (long long)before,
           (long long)during, (long long)after);
  check("work in flight is counted", before == 0 && during == 1 && after == 0, detail);
}

// Every piece of work comes back, and each `done` sees its own item rather
// than the last one queued.
static void nothing_is_lost(TsQueue *q) {
  enum { N = 64 };
  static Doubling all[N];
  for (int i = 0; i < N; i++) {
    memset(&all[i], 0, sizeof all[i]);
    all[i].w.run = doubling_run;
    all[i].w.done = doubling_done;
    all[i].input = i;
    tsi_pool_submit(q, &all[i].w);
  }
  int seen = 0;
  for (int i = 0; i < N; i++) {
    TsWork *w = wait_for_one(q);
    if (!w) break;
    w->done(w);
    seen++;
  }
  int correct = 1;
  for (int i = 0; i < N; i++) {
    if (all[i].output != i * 2) correct = 0;
  }
  char detail[80];
  snprintf(detail, sizeof detail, "(%d of %d back, outstanding %lld)", seen, N,
           (long long)tsi_pool_outstanding(q));
  check("nothing is lost under load",
        seen == N && correct && tsi_pool_outstanding(q) == 0, detail);
}

// A completion has to be able to wake a loop that is asleep on its poller,
// which is the whole reason the two are wired together.
static void a_completion_wakes_the_loop(TsQueue *q, TsPoll *p) {
  Doubling d;
  memset(&d, 0, sizeof d);
  d.w.run = doubling_run;
  d.w.done = doubling_done;
  d.input = 2;
  tsi_pool_submit(q, &d.w);

  TsPollEvent ev[4];
  int n = tsi_poll_wait(p, 2000, ev, 4);
  TsWork *back = wait_for_one(q);
  if (back) back->done(back);
  check("a completion wakes a sleeping loop", n >= 1 && (ev[0].what & TS_EV_WAKE), "");
}

int main(void) {
  TsPoll p = {0};
  if (!tsi_poll_ensure(&p)) {
    fputs("could not open a poller\n", stderr);
    return 1;
  }
  TsQueue q;
  memset(&q, 0, sizeof q);
  q.wake = &p;

  work_runs_elsewhere_and_answers_here(&q);
  outstanding_never_dips(&q);
  nothing_is_lost(&q);
  a_completion_wakes_the_loop(&q, &p);

  tsi_poll_close(&p);
  if (!failed) puts("pool tests pass");
  return failed;
}
