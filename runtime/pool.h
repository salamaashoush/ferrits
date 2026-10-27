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
  // Work a pool thread has and has not yet handed back, which is the one
  // thing that still reaches this queue from another thread once its loop
  // has stopped taking anything new. A loop ending waits on `drained` for it.
  int64_t inflight;
  // Work a pool thread has started and not yet posted back. Taken under the
  // pool's lock and given back after the post, atomically either way, so a
  // loop asking under that lock sees every start that came before it.
  int32_t running;
  pthread_cond_t drained;
  int32_t retiring;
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
  // Eight-aligned whatever a pointer is, because every piece of work is the
  // first member of a struct holding an `int64_t` or a `double`, and the cast
  // from the work back to its struct has to be to something at least as
  // aligned; on wasm32 four pointers alone would not be.
  _Alignas(8) void (*run)(TsWork *w);
  void (*done)(TsWork *w);
  TsQueue *home;
  TsWork *next;
};

// The record a piece of work is the head of, which is where `run` and `done`
// start. Every record puts its `TsWork` first and is allocated as the record,
// so the head has the record's alignment whatever the work's own is. Said
// through `void *` because the direct cast is one `-Wcast-align` reads as
// narrowing to wider, which it does on wasm32 for a record holding a socket
// address: wasi-libc aligns every `sockaddr` to sixteen.
#define tsi_work_record(T, w) ((T *)(void *)(w))

// Answers zero when the work could not be started, in which case the caller
// still owns `w` and has to settle whatever was waiting on it. `home` is set
// from `q` here, so a caller cannot leave it unset.
int tsi_pool_submit(TsQueue *q, TsWork *w);

// The lock this queue is drained under, made ready. A submit does it on its
// way past and a threadsafe function has no submit: the addon's own thread
// posts straight to the completions, so the lock has to exist before that
// thread does. Called on the loop thread, which is where one is created.
int tsi_pool_arm(TsQueue *q);

// A completion from a thread the pool does not own, which is what a call
// through a threadsafe function is. `run` is never entered: the work happened
// on somebody else's thread already and what is left is the half that has to
// be on the loop's.
void tsi_pool_post(TsQueue *q, TsWork *w);

// A reason for this loop to stay awake that is not a piece of work in flight.
// A referenced threadsafe function is one: node keeps the loop alive while a
// thread may still call it, and what the deadlock check reads is this count.
void tsi_pool_hold(TsQueue *q, int64_t delta);

// The loop thread, at the top of a turn. Answers NULL when there is nothing,
// and the caller runs `done` and frees the work itself.
TsWork *tsi_pool_take(TsQueue *q);
// Every completion posted so far, as one list, and still counted as
// outstanding: `tsi_pool_delivered` is what takes each off the count, so work
// the loop holds and has not run is work in flight to whoever asks.
TsWork *tsi_pool_take_all(TsQueue *q);
void tsi_pool_delivered(TsQueue *q);

// The loop thread taking back work it submitted, for when it has nothing else
// it could be doing.
//
// Handing a file read to another thread and sleeping until it answers costs
// two thread wake-ups, which is around fifty microseconds and is most of what
// a small read costs at all. Where the loop has no timer pending and no
// descriptor registered, a completion is the only thing that could have woken
// it, so running the work here delays nothing that could otherwise have
// happened. `pump_once` is what decides that; this only hands the item over.
//
// The caller runs `run` and then `done`, both on its own thread, and the item
// never reaches the completion queue. Answers NULL when the queue is empty or
// its head belongs to another loop.
TsWork *tsi_pool_steal(TsQueue *q);

// Work taken back out of the pool's queue before any thread reached it.
// Answers zero when one already has, which is the one thing a caller
// cancelling work has to be told: `napi_cancel_async_work` promises the
// completion will report `napi_cancelled`, and that can only be promised for
// work that never ran. The caller owns `w` again where this answers non-zero,
// completion included.
int tsi_pool_withdraw(TsQueue *q, TsWork *w);

int64_t tsi_pool_outstanding(TsQueue *q);

// The loop thread, ending: waits until no pool thread holds work for this
// queue, after which nothing but this thread can reach it.
void tsi_pool_quiesce(TsQueue *q);

// A thread that runs the program's own code, with a stack of `stack` bytes or,
// for 0, the size glibc gives every thread: the main thread's soft
// `RLIMIT_STACK`, 8 MB where that is unlimited. Darwin's default is 512 KB, a
// sixteenth of what the same program has on Linux, and an emitted walk over
// a deep graph overflowed it. Answers what `pthread_create` does.
int tsi_program_thread(pthread_t *t, size_t stack, void *(*fn)(void *), void *arg);

#endif
