// The compute pool `ferrits:parallel` runs on, and the deque under it.
//
// Split out of `parallel.c` so the fork-join half and the data-parallel half
// can be read apart. What they share is the pool: one thread per hardware
// thread, started on the first call, parked on a condition variable in
// between, and never the threadpool in `pool.h`. That one is four threads
// absorbing blocking syscalls, which is libuv's shape and is deliberately not
// per core.
#ifndef TS_PARALLEL_H
#define TS_PARALLEL_H

#include "rt.h"

#include <pthread.h>

// One piece of work a thief may take.
//
// It lives on the stack of whoever pushed it, which is what makes `join` cost
// no allocation. The pusher may not return until `state` says the task is
// finished, and that is the whole of its lifetime rule.
typedef void (*TsParThunk)(void *closure, void *out);

enum { TS_TASK_OPEN = 0, TS_TASK_TAKEN = 1, TS_TASK_DONE = 2 };

typedef struct TsParTask {
  TsParThunk run;
  void *closure;
  void *out;
  // What the body raised, if it did. Written before `state` below and read
  // after it, so the release and acquire on that word are what hand the error
  // over: it crosses as a move and needs no count either thread can touch.
  void *err;
  const TsElemOps *err_ops;
  // Plain rather than `_Atomic`, and reached through the `__atomic_*`
  // builtins, which is the convention the rest of the runtime already has:
  // `TsWorker::rc` and `TsWorker::stop` are the same shape.
  int32_t state;
} TsParTask;

// One worker's own end of the work, and every thief's other end.
//
// The owner pushes and pops at `bottom` and a thief takes at `top`, which is
// the shape every work-stealing deque has: the owner's two operations touch
// the end nobody contends for, so the common case is a load, a store and no
// atomic read-modify-write at all.
//
// Guarded by a lock rather than written lock-free, and that was measured
// rather than assumed. See `parallel.c`: what a `join` costs is dominated by
// the call it makes, and a deque operation is one uncontended mutex, which on
// this machine is 13 nanoseconds against a `join`'s 96.
#define TS_DEQUE_CAP 4096

typedef struct TsDeque {
  pthread_mutex_t lock;
  TsParTask *slot[TS_DEQUE_CAP];
  int32_t top;
  int32_t bottom;
  // Whether the thread owning this deque is inside the pool at all. A deque
  // belonging to a thread that has left is skipped rather than searched.
  int32_t live;
} TsDeque;

// How many ways a data-parallel call splits, which is the pool's width.
double ts_par_width(void);

// The landing pad the compiler writes into every kernel and every thunk.
//
// An exception raised on a pool thread has no handler above it, so without
// this it would leave the thread rather than the call. This takes it out of
// the raise's two globals and leaves it where whoever ran the body looks;
// `ts_par_run`, `ts_par_join` and `ts_par_scope_close` raise it again on the
// thread that started the call, once every slice is in.
void ts_par_caught(void);

// One kernel over `n` elements, divided between the pool and the caller.
// Declared here as well as defined in `parallel.c` because `ts_par_scatter`
// is written on top of it.
void ts_par_run(void *fn, void *closure, void *src, void *dst, double n,
                double base, double min);

#endif
