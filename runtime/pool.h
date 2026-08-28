// Work that has to happen off the loop thread.
//
// POSIX has no portable asynchronous file I/O, so a `readFile` that returns a
// promise means a thread doing the blocking read and a way to get the answer
// back. That way is the poller's wake, which is why this sits on top of it.
#ifndef TS_POOL_H
#define TS_POOL_H

#include "poll.h"
#include "rt.h"

#include <pthread.h>

typedef struct TsWork TsWork;
typedef struct TsQueue TsQueue;

// The completions belonging to one loop.
//
// A pool thread pushes and the loop thread drains, so this is the one place in
// the runtime holding a lock. `outstanding` is what tells an idle loop from a
// stuck one: work in flight means something can still happen.
struct TsQueue {
  pthread_mutex_t lock;
  TsWork *head, *tail;
  int64_t outstanding;
  TsPoll *wake;
  int32_t ready;
};

// A unit of work and what to do with its answer.
//
// `run` executes on a pool thread and `done` on the loop thread that submitted
// it. Nothing `run` touches may be a counted value: the bump allocator is a
// single global with no lock, so a string built off the loop thread is a data
// race that `--rc-check` cannot see. Carry plain bytes across and build the
// counted value in `done`.
struct TsWork {
  void (*run)(TsWork *w);
  void (*done)(TsWork *w);
  TsQueue *home;
  TsWork *next;
};

// Answers zero when the work could not be started, in which case the caller
// still owns `w` and has to settle whatever was waiting on it. `home` is set
// from `q` here, so a caller cannot leave it unset.
int tsi_pool_submit(TsQueue *q, TsWork *w);

// The loop thread, at the top of a turn. Answers NULL when there is nothing,
// and the caller runs `done` and frees the work itself.
TsWork *tsi_pool_take(TsQueue *q);

int64_t tsi_pool_outstanding(TsQueue *q);

#endif
