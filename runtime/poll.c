// kqueue on the BSDs and epoll on Linux, behind one interface.
//
// The two disagree about more than their spelling, and every disagreement
// below is one `runtime/probes/readiness.sh` measures rather than one this
// file assumes.
#include "poll.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

// A wait interrupted by a signal is resumed against the deadline it started
// with. Recomputing from the original timeout instead would let a stream of
// signals stretch a 5 ms wait without bound.
static double poll_now_ms(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double)t.tv_sec * 1000.0 + (double)t.tv_nsec / 1e6;
}

// A loop that has never registered a descriptor has no poller to wait on, and
// its waits are then only about time. Sleeping here rather than opening a
// kqueue for it is what keeps a program that touches no descriptor paying
// nothing for one. A negative timeout means block until something happens, and
// nothing can, so it answers at once and the caller's own deadlock check is
// what notices. The threaded WebAssembly build is the one where something
// can, and it sleeps on the wake word instead.
#ifndef __wasm_atomics__
static int poll_sleep(double now, double deadline) {
  while (deadline >= 0) {
    double left = deadline - now;
    if (left <= 0) break;
    struct timespec ts;
    ts.tv_sec = (time_t)(left / 1000.0);
    ts.tv_nsec = (long)((left - (double)ts.tv_sec * 1000.0) * 1e6);
    if (nanosleep(&ts, NULL) == 0) break;
    if (errno != EINTR) break;
    now = poll_now_ms();
  }
  return 0;
}
#endif

#if defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) \
    || defined(__NetBSD__)
#define TS_POLL_KQUEUE 1
#define TS_POLL_WASI 0
#include <sys/event.h>
#elif defined(__wasi__)
#define TS_POLL_KQUEUE 0
#define TS_POLL_WASI 1
#include <poll.h>
#else
#define TS_POLL_KQUEUE 0
#define TS_POLL_WASI 0
#include <sys/epoll.h>
#include <sys/eventfd.h>
#ifdef __linux__
#include <linux/poll.h>
#include <linux/time_types.h>
#include <sys/syscall.h>
#endif
#endif


#if TS_POLL_WASI

// WASI preview 1 has one wait, `poll_oneoff`, over descriptors and clocks,
// and wasi-libc spells it `poll`; preview 2 has `wasi:io/poll` over
// pollables, and wasi-libc spells that `poll` too. There is no registration
// to keep on the host's side, so the interest table lives in the poller,
// one per loop: a build with threads has a loop per worker, and a table at
// file scope was two loops writing one array.
//
// A wake is the poller's own word. Without threads the only thing that
// could set it is this thread, between two waits, so the next wait
// answering at once is the whole of it. With threads another thread sets
// it, and what makes that visible is that the word is what a wait with no
// descriptor sleeps on: `memory.atomic.wait32` parks the loop until a
// `notify` on the same word or the deadline, which is what a pool
// completion and a worker's message do and costs no call while idle. A
// wait with descriptors in it cannot be woken that way, `poll_oneoff`
// knowing nothing of the word, so it waits in slices of TS_WASI_SLICE_MS
// and reads the word between them. Measured under wasmtime 36 with nothing
// to do: a slice a millisecond wide is 1,900 host calls a second and nine
// milliseconds of CPU over two seconds, and a wake is seen within the
// slice; the futex path is one call and thirty-five microseconds.

#define TS_WASI_WATCHES 256
#define TS_WASI_SLICE_MS 1

typedef struct WasiWatch {
  int fd;
  int mask;
  void *tag;
} WasiWatch;

static WasiWatch *wasi_table(TsPoll *p) {
  return p->wasi_watch;
}

int tsi_poll_ensure(TsPoll *p) {
  if (p->opened) return 1;
  if (!p->wasi_watch) {
    p->wasi_watch = calloc(TS_WASI_WATCHES, sizeof(WasiWatch));
    if (!p->wasi_watch) return 0;
  }
  p->opened = 1;
  p->fd = -1;
  p->wake_fd = -1;
  return 1;
}

void tsi_poll_close(TsPoll *p) {
  p->opened = 0;
  p->wasi_watches = 0;
  free(p->wasi_watch);
  p->wasi_watch = NULL;
}

static int wasi_find(TsPoll *p, int fd) {
  WasiWatch *w = wasi_table(p);
  for (int i = 0; i < p->wasi_watches; i++) {
    if (w[i].fd == fd) return i;
  }
  return -1;
}

int tsi_poll_set(TsPoll *p, int fd, int was, int mask, void *tag) {
  if (was == mask) return 1;
  if (!mask && !p->opened) return 1;
  if (!tsi_poll_ensure(p)) return 0;
  WasiWatch *w = wasi_table(p);
  int at = wasi_find(p, fd);
  if (!mask) {
    if (at >= 0) {
      w[at] = w[--p->wasi_watches];
      if (p->watched > 0) p->watched--;
    }
    return 1;
  }
  if (at < 0) {
    if (p->wasi_watches == TS_WASI_WATCHES) {
      errno = ENOMEM;
      return 0;
    }
    at = p->wasi_watches++;
    w[at].fd = fd;
    p->watched++;
  }
  w[at].mask = mask;
  w[at].tag = tag;
  return 1;
}

int tsi_poll_add(TsPoll *p, int fd, int mask, void *tag) {
  return tsi_poll_set(p, fd, 0, mask, tag);
}

int tsi_poll_del(TsPoll *p, int fd, int mask) {
  return tsi_poll_set(p, fd, mask, 0, NULL);
}

int tsi_poll_wake(TsPoll *p) {
  if (!p->opened) return 0;
  __atomic_store_n(&p->wasi_woken, 1, __ATOMIC_SEQ_CST);
#ifdef __wasm_atomics__
  __builtin_wasm_memory_atomic_notify(&p->wasi_woken, 1);
#endif
  return 1;
}

// Takes the wake if one is pending, answering the event that reports it.
static int wasi_take_wake(TsPoll *p, TsPollEvent *out) {
  if (!__atomic_exchange_n(&p->wasi_woken, 0, __ATOMIC_SEQ_CST)) return 0;
  out[0].tag = NULL;
  out[0].what = TS_EV_WAKE;
  out[0].err = 0;
  out[0].avail = -1;
  return 1;
}

// A wait with nothing but time and a wake to end it.
static int wasi_wait_word(TsPoll *p, double now, double deadline, TsPollEvent *out) {
#ifdef __wasm_atomics__
  for (;;) {
    double left = deadline < 0 ? -1 : deadline - now;
    if (deadline >= 0 && left <= 0) return 0;
    long long ns = deadline < 0 ? -1 : (long long)(left * 1e6);
    // 0 is a notify, 1 a word that was not zero, 2 the deadline.
    int r = __builtin_wasm_memory_atomic_wait32(&p->wasi_woken, 0, ns);
    if (wasi_take_wake(p, out)) return 1;
    if (r == 2) return 0;
    now = poll_now_ms();
  }
#else
  (void)p;
  (void)out;
  return poll_sleep(now, deadline);
#endif
}

int tsi_poll_wait(TsPoll *p, double timeout_ms, TsPollEvent *out, int max) {
  if (max <= 0) return 0;
  if (wasi_take_wake(p, out)) return 1;
  double now = poll_now_ms();
  double deadline = timeout_ms < 0 ? -1 : now + timeout_ms;
  if (!p->opened || p->wasi_watches == 0) {
    return wasi_wait_word(p, now, deadline, out);
  }
  WasiWatch *w = wasi_table(p);
  struct pollfd fds[TS_WASI_WATCHES];
  for (int i = 0; i < p->wasi_watches; i++) {
    fds[i].fd = w[i].fd;
    fds[i].events = (short)((w[i].mask & TS_POLL_READ ? POLLIN : 0)
                            | (w[i].mask & TS_POLL_WRITE ? POLLOUT : 0));
    fds[i].revents = 0;
  }
  for (;;) {
    int ms = -1;
    if (deadline >= 0) {
      double left = deadline - poll_now_ms();
      if (left < 0) left = 0;
      double up = left + 0.999999;
      ms = up >= 2147483647.0 ? 2147483647 : (int)up;
    }
#ifdef __wasm_atomics__
    if (ms < 0 || ms > TS_WASI_SLICE_MS) ms = TS_WASI_SLICE_MS;
#endif
    int n = poll(fds, (nfds_t)p->wasi_watches, ms);
    if (n < 0) {
      if (errno == EINTR) continue;
      return 0;
    }
    if (n == 0) {
      if (wasi_take_wake(p, out)) return 1;
#ifdef __wasm_atomics__
      if (deadline < 0 || poll_now_ms() < deadline) continue;
#endif
      return 0;
    }
    int got = 0;
    for (int i = 0; i < p->wasi_watches && got < max; i++) {
      if (!fds[i].revents) continue;
      int what = 0;
      if (fds[i].revents & POLLIN) what |= TS_EV_READ;
      if (fds[i].revents & POLLOUT) what |= TS_EV_WRITE;
      if (fds[i].revents & POLLHUP) what |= TS_EV_EOF;
      if (fds[i].revents & (POLLERR | POLLNVAL)) what |= TS_EV_ERROR;
      out[got].tag = w[i].tag;
      out[got].what = what;
      out[got].err = 0;
      out[got].avail = -1;
      got++;
    }
    return got;
  }
}

#elif TS_POLL_KQUEUE

// The identifier EVFILT_USER is registered under. Nothing else uses that
// filter, so it cannot collide with a descriptor.
#define TS_WAKE_IDENT 1

int tsi_poll_ensure(TsPoll *p) {
  if (p->opened) return 1;
  p->fd = kqueue();
  p->wake_fd = -1;
  if (p->fd < 0) return 0;
  struct kevent ch;
  EV_SET(&ch, TS_WAKE_IDENT, EVFILT_USER, EV_ADD | EV_CLEAR, 0, 0, NULL);
  if (kevent(p->fd, &ch, 1, NULL, 0, NULL) < 0) {
    close(p->fd);
    p->fd = -1;
    return 0;
  }
  p->opened = 1;
  return 1;
}

void tsi_poll_close(TsPoll *p) {
  if (!p->opened) return;
  close(p->fd);
  p->fd = -1;
  p->opened = 0;
}

// One change per filter, because kqueue registers a descriptor once for
// reading and again for writing rather than holding a mask.
static int kq_change(TsPoll *p, int fd, int mask, void *tag, uint16_t flags) {
  struct kevent ch[2];
  int n = 0;
  if (mask & TS_POLL_READ) {
    EV_SET(&ch[n++], (uintptr_t)fd, EVFILT_READ, flags, 0, 0, tag);
  }
  if (mask & TS_POLL_WRITE) {
    EV_SET(&ch[n++], (uintptr_t)fd, EVFILT_WRITE, flags, 0, 0, tag);
  }
  if (!n) return 1;
  // No event list, which is the whole point of the shape.
  //
  // A failed change is reported through the event list when there is room for
  // it and through `errno` when there is not, and passing one meant this call
  // also collected whatever was *ready* and threw it away. Nothing noticed
  // while only the timer path existed and nothing registered. It became a hang
  // the moment a completion registered a descriptor: the pool thread's wake
  // was pending, the `kevent` that armed the listening socket consumed it, and
  // the loop then slept on a promise that had already been settled.
  //
  // With room for none, a failed change is `-1` with `errno` set, which is
  // what `runtime/tests/poll_test.c` checks against a closed descriptor.
  if (kevent(p->fd, ch, n, NULL, 0, NULL) < 0) return 0;
  return 1;
}

int tsi_poll_set(TsPoll *p, int fd, int was, int mask, void *tag) {
  if (was == mask) return 1;
  // Only a removal can reach a poller that was never opened, and there is then
  // nothing registered to remove.
  if (!mask && !p->opened) return 1;
  if (!tsi_poll_ensure(p)) return 0;
  // A filter is added and deleted separately here, so the change is the
  // difference in each direction rather than one call carrying a mask. The add
  // goes first: a failure then leaves the registration exactly as it was,
  // where deleting first would leave half a change behind.
  int add = mask & ~was;
  int del = was & ~mask;
  if (add && !kq_change(p, fd, add, tag, EV_ADD)) return 0;
  // Deleting a filter that was never added answers ENOENT, which is not a
  // failure: the caller is giving a descriptor up and wants it gone.
  if (del) kq_change(p, fd, del, NULL, EV_DELETE);
  if (!was) p->watched++;
  else if (!mask && p->watched > 0) p->watched--;
  return 1;
}

int tsi_poll_add(TsPoll *p, int fd, int mask, void *tag) {
  return tsi_poll_set(p, fd, 0, mask, tag);
}

int tsi_poll_del(TsPoll *p, int fd, int mask) {
  return tsi_poll_set(p, fd, mask, 0, NULL);
}

int tsi_poll_wake(TsPoll *p) {
  if (!p->opened) return 0;
  struct kevent ch;
  EV_SET(&ch, TS_WAKE_IDENT, EVFILT_USER, EV_ENABLE, NOTE_TRIGGER, 0, NULL);
  return kevent(p->fd, &ch, 1, NULL, 0, NULL) >= 0;
}

int tsi_poll_wait(TsPoll *p, double timeout_ms, TsPollEvent *out, int max) {
  if (max <= 0) return 0;
  if (!p->opened) {
    double now = poll_now_ms();
    return poll_sleep(now, timeout_ms < 0 ? -1 : now + timeout_ms);
  }
  struct kevent evs[64];
  if (max > 64) max = 64;
  double deadline = timeout_ms < 0 ? -1 : poll_now_ms() + timeout_ms;
  for (;;) {
    struct timespec ts;
    struct timespec *tp = NULL;
    if (deadline >= 0) {
      double left = deadline - poll_now_ms();
      if (left < 0) left = 0;
      ts.tv_sec = (time_t)(left / 1000.0);
      ts.tv_nsec = (long)((left - (double)ts.tv_sec * 1000.0) * 1e6);
      tp = &ts;
    }
    int n = kevent(p->fd, NULL, 0, evs, max, tp);
    if (n < 0) {
      if (errno == EINTR) continue;
      return 0;
    }
    for (int i = 0; i < n; i++) {
      int what = 0;
      out[i].err = 0;
      out[i].avail = -1;
      if (evs[i].filter == EVFILT_USER) {
        what = TS_EV_WAKE;
      } else if (evs[i].filter == EVFILT_READ) {
        what = TS_EV_READ;
        out[i].avail = (int64_t)evs[i].data;
      } else if (evs[i].filter == EVFILT_WRITE) {
        what = TS_EV_WRITE;
      }
      // EV_EOF rides alongside a readable event with the unread byte count
      // still in `data`, so both flags are reported and the reader decides.
      if (evs[i].flags & EV_EOF) what |= TS_EV_EOF;
      if (evs[i].flags & EV_ERROR) {
        what |= TS_EV_ERROR;
        out[i].err = (int)evs[i].data;
      }
      out[i].tag = evs[i].udata;
      out[i].what = what;
    }
    return n;
  }
}

#else

#ifdef __linux__
#ifdef SYS_epoll_pwait2
static _Thread_local bool epoll_pwait2_missing;
#endif

static int ep_wait(int fd, struct epoll_event *events, int max, double deadline) {
  struct __kernel_timespec ts;
  struct __kernel_timespec *timeout = NULL;
  if (deadline >= 0) {
    double left = deadline - poll_now_ms();
    if (left < 0) left = 0;
    if (left > 2147483647.0) left = 2147483647.0;
    ts.tv_sec = (__kernel_time64_t)(left / 1000.0);
    ts.tv_nsec = (long long)((left - (double)ts.tv_sec * 1000.0) * 1e6);
    timeout = &ts;
  }
#ifdef SYS_epoll_pwait2
  if (!epoll_pwait2_missing) {
    int n = (int)syscall(SYS_epoll_pwait2, fd, events, max, timeout, NULL, sizeof(uint64_t));
    if (n >= 0 || errno != ENOSYS) return n;
    epoll_pwait2_missing = true;
  }
#endif
  // The epoll descriptor is itself pollable. Older kernels therefore keep
  // nanosecond deadlines without linking against glibc's newer pwait2 symbol.
  struct pollfd ready = {.fd = fd, .events = POLLIN};
  struct __kernel_old_timespec old;
  struct __kernel_old_timespec *wait = NULL;
  if (timeout) {
    old.tv_sec = (__kernel_old_time_t)timeout->tv_sec;
    old.tv_nsec = (long)timeout->tv_nsec;
    wait = &old;
  }
  int n = (int)syscall(SYS_ppoll, &ready, 1U, wait, NULL, sizeof(uint64_t));
  if (n <= 0) return n;
  return epoll_wait(fd, events, max, 0);
}
#endif

int tsi_poll_ensure(TsPoll *p) {
  if (p->opened) return 1;
  p->fd = epoll_create1(EPOLL_CLOEXEC);
  if (p->fd < 0) return 0;
  p->wake_fd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
  if (p->wake_fd < 0) {
    close(p->fd);
    p->fd = -1;
    return 0;
  }
  struct epoll_event e = {.events = EPOLLIN, .data = {.ptr = NULL}};
  if (epoll_ctl(p->fd, EPOLL_CTL_ADD, p->wake_fd, &e) != 0) {
    close(p->wake_fd);
    close(p->fd);
    p->fd = -1;
    p->wake_fd = -1;
    return 0;
  }
  p->opened = 1;
  return 1;
}

void tsi_poll_close(TsPoll *p) {
  if (!p->opened) return;
  close(p->wake_fd);
  close(p->fd);
  p->fd = -1;
  p->wake_fd = -1;
  p->opened = 0;
}

static uint32_t ep_mask(int mask) {
  uint32_t e = 0;
  // EPOLLRDHUP is the half-close signal and is not implied by EPOLLIN, so it
  // has to be asked for or a peer that shuts down its write side is silent.
  if (mask & TS_POLL_READ) e |= EPOLLIN | EPOLLRDHUP;
  if (mask & TS_POLL_WRITE) e |= EPOLLOUT;
  return e;
}

int tsi_poll_set(TsPoll *p, int fd, int was, int mask, void *tag) {
  if (was == mask) return 1;
  // Only a removal can reach a poller that was never opened, and there is then
  // nothing registered to remove.
  if (!mask && !p->opened) return 1;
  if (!tsi_poll_ensure(p)) return 0;
  // Closing a descriptor removes it only when the last one referring to the
  // same open file description closes, so a duplicated descriptor stays
  // registered. Deleting before the close is what makes that not matter.
  if (!mask) {
    epoll_ctl(p->fd, EPOLL_CTL_DEL, fd, NULL);
    if (p->watched > 0) p->watched--;
    return 1;
  }
  struct epoll_event e = {.events = ep_mask(mask), .data = {.ptr = tag}};
  // One descriptor is one registration here, unlike kqueue, so widening or
  // narrowing the interest is a modification rather than a second add.
  if (epoll_ctl(p->fd, was ? EPOLL_CTL_MOD : EPOLL_CTL_ADD, fd, &e) != 0) return 0;
  if (!was) p->watched++;
  return 1;
}

int tsi_poll_add(TsPoll *p, int fd, int mask, void *tag) {
  return tsi_poll_set(p, fd, 0, mask, tag);
}

int tsi_poll_del(TsPoll *p, int fd, int mask) {
  return tsi_poll_set(p, fd, mask, 0, NULL);
}

int tsi_poll_wake(TsPoll *p) {
  if (!p->opened) return 0;
  uint64_t one = 1;
  return write(p->wake_fd, &one, sizeof one) == (ssize_t)sizeof one;
}

int tsi_poll_wait(TsPoll *p, double timeout_ms, TsPollEvent *out, int max) {
  if (max <= 0) return 0;
  if (!p->opened) {
    double now = poll_now_ms();
    return poll_sleep(now, timeout_ms < 0 ? -1 : now + timeout_ms);
  }
  struct epoll_event evs[64];
  if (max > 64) max = 64;
  double deadline = timeout_ms < 0 ? -1 : poll_now_ms() + timeout_ms;
  for (;;) {
#ifdef __linux__
    int n = ep_wait(p->fd, evs, max, deadline);
#else
    int ms = -1;
    if (deadline >= 0) {
      double left = deadline - poll_now_ms();
      if (left < 0) left = 0;
      // Rounded up, because epoll takes whole milliseconds and truncating a
      // 0.4 ms wait to 0 spins until the deadline passes.
      double up = left + 0.999999;
      ms = up >= 2147483647.0 ? 2147483647 : (int)up;
    }
    int n = epoll_wait(p->fd, evs, max, ms);
#endif
    if (n < 0) {
      if (errno == EINTR) continue;
      return 0;
    }
    for (int i = 0; i < n; i++) {
      out[i].err = 0;
      // epoll reports readiness and never a count, so nothing may read this.
      out[i].avail = -1;
      out[i].tag = evs[i].data.ptr;
      if (!evs[i].data.ptr) {
        uint64_t drain;
        ssize_t got = read(p->wake_fd, &drain, sizeof drain);
        (void)got;
        out[i].what = TS_EV_WAKE;
        continue;
      }
      int what = 0;
      if (evs[i].events & EPOLLIN) what |= TS_EV_READ;
      if (evs[i].events & EPOLLOUT) what |= TS_EV_WRITE;
      if (evs[i].events & (EPOLLRDHUP | EPOLLHUP)) what |= TS_EV_EOF;
      // EPOLLERR arrives whether or not it was asked for, and a caller that
      // ignores it spins at full tilt on a closed socket for ever.
      if (evs[i].events & EPOLLERR) what |= TS_EV_ERROR;
      out[i].what = what;
    }
    return n;
  }
}

#endif
