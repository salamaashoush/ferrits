// Waiting on descriptors, so the loop has a second wakeup source.
//
// `pump_once` could only ever wait on time. Everything a socket needs is
// behind these seven calls, and `runtime/probes/readiness.sh` is what settles
// the four platform questions they rest on, on any machine before the answers
// are trusted there.
#ifndef TS_POLL_H
#define TS_POLL_H

#include "rt.h"

// What a registration asks to hear about.
enum {
  TS_POLL_READ = 1,
  TS_POLL_WRITE = 2,
};

// What one event reports. A read event and an end-of-file arrive together
// when the peer half-closed with bytes still unread, so a reader has to drain
// before it treats the EOF as done or it loses the tail of every response.
enum {
  TS_EV_READ = 1,
  TS_EV_WRITE = 2,
  TS_EV_EOF = 4,
  TS_EV_ERROR = 8,
  TS_EV_WAKE = 16,
};

typedef struct TsPollEvent {
  // Whatever the registration was given. Never a bare descriptor: an event
  // can name a watcher closed earlier in the same batch, so the tag has to be
  // something whose lifetime the caller controls.
  void *tag;
  int32_t what;
  int32_t err;
  // Bytes the backend says are readable, or -1 where it reports no count.
  // kqueue has one and epoll does not, so nothing may depend on it.
  int64_t avail;
} TsPollEvent;

// Small enough to be a field of `TsLoop` rather than an allocation, which is
// what keeps one poller per loop available.
//
// A zeroed one is a valid unopened poller, which matters because the loop it
// sits in is a file-scope object: a program that never registers a descriptor
// never opens a kqueue, and its waits are the plain sleep they always were.
typedef struct TsPoll {
  int32_t opened;
  int fd;
  // The descriptor a wake writes to. kqueue wakes through EVFILT_USER and
  // needs none, so it stays -1 there.
  int wake_fd;
  // The WASI backend's interest table and its wake word, which the other
  // two keep on the host's side. `poll.c` says why they are here and what
  // the word is slept on.
  void *wasi_watch;
  int32_t wasi_watches;
  int32_t wasi_woken;
  // Descriptors whose interest is not empty. A loop with nothing ready, no
  // timer and none of these is deadlocked rather than idle, which is the
  // difference `ts_await` exits 13 on. Counted per descriptor rather than per
  // call, because kqueue registers a read and a write separately and a socket
  // that is watched both ways is still one thing that can wake the loop.
  int64_t watched;
  // How many of those wake the loop without keeping it up: a signal's
  // listener, which node lets a program exit past.
  int64_t weak;
} TsPoll;

// Opens the poller if it is not open already.
//
// Registering a descriptor does this on its own. Work handed to the threadpool
// does not register anything, and its completion arrives through the wake, so
// without this a program that only reads files would post a completion to a
// poller nobody can wake and then sleep for ever.
int tsi_poll_ensure(TsPoll *p);
void tsi_poll_close(TsPoll *p);

// Sets what `fd` is watched for to exactly `mask`, given that it is watched
// for `was` today. Zero for either end is "not registered", so this is the
// registration, the change and the removal in one call.
//
// The caller passes `was` rather than the poller remembering it because the
// caller already knows: a watcher holds its own interest and is the only thing
// that changes it. That keeps the poller free of a table keyed on descriptors,
// which is a second lifetime to get wrong beside the one that already exists.
//
// A registration that cannot succeed answers zero with errno set: kqueue
// reports that inside the event list rather than from the call, so a caller
// that only checks the return value of `kevent` registers nothing and then
// waits for ever.
//
// Level-triggered, so a descriptor left registered with nothing waiting on it
// reports ready on every pass and spins the loop. Dropping to a mask of zero
// the moment an operation finishes is what a caller owes for that.
int tsi_poll_set(TsPoll *p, int fd, int was, int mask, void *tag);

// `mask` is TS_POLL_READ, TS_POLL_WRITE or both, on a descriptor the poller
// does not hold yet, and the removal of one it does.
int tsi_poll_add(TsPoll *p, int fd, int mask, void *tag);
int tsi_poll_del(TsPoll *p, int fd, int mask);

// Answers how many events landed in `out`, which is zero on a timeout.
// `timeout_ms` below zero blocks until something happens. An interrupted wait
// is resumed against the deadline it started with rather than restarted, so a
// signal cannot stretch it.
int tsi_poll_wait(TsPoll *p, double timeout_ms, TsPollEvent *out, int max);

// Safe to call from a thread other than the one waiting, which is what the
// file threadpool and cross-thread cancellation both need.
int tsi_poll_wake(TsPoll *p);

#endif
