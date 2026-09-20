// The poller, checked at the C level.
//
// `runtime/probes/readiness.sh` asks what the platform does; this asks whether
// the wrapper over it answers the same. Every case here is one the loop will
// depend on and none of them is visible from a compiled program yet, so this
// is the only thing holding them.
#include "../poll.h"

#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#ifdef __linux__
#include <float.h>
#include <linux/poll.h>
#include <linux/time_types.h>
#include <stdarg.h>
#include <sys/epoll.h>
#include <sys/syscall.h>

static int probe_clock_gettime(clockid_t clock, struct timespec *time);
static long probe_syscall(long number, ...);
static int probe_epoll_wait(int fd, struct epoll_event *events, int max, int timeout);

// A separate copy intercepts the kernel boundary, not the production API.
// The ordinary tests below still exercise the real kernel through poll.o.
#define tsi_poll_ensure probe_poll_ensure
#define tsi_poll_close probe_poll_close
#define tsi_poll_set probe_poll_set
#define tsi_poll_add probe_poll_add
#define tsi_poll_del probe_poll_del
#define tsi_poll_wake probe_poll_wake
#define tsi_poll_wait probe_poll_wait
#define clock_gettime probe_clock_gettime
#define syscall probe_syscall
#define epoll_wait probe_epoll_wait
#include "../poll.c"
#undef tsi_poll_ensure
#undef tsi_poll_close
#undef tsi_poll_set
#undef tsi_poll_add
#undef tsi_poll_del
#undef tsi_poll_wake
#undef tsi_poll_wait
#undef clock_gettime
#undef syscall
#undef epoll_wait

typedef struct {
  long number;
  int max;
  bool infinite;
  int64_t sec;
  int64_t nsec;
} ProbeWait;

static ProbeWait waits[16];
static int wait_count;
static int wait_errors[16];
static int64_t probe_now;
static bool probe_ready;
static int probe_drains;
static int probe_tag;

static int probe_clock_gettime(clockid_t clock, struct timespec *time) {
  (void)clock;
  time->tv_sec = (time_t)(probe_now / 1000000000);
  time->tv_nsec = (long)(probe_now % 1000000000);
  return 0;
}

static long probe_syscall(long number, ...) {
  if (wait_count >= 16) abort();
  ProbeWait *wait = &waits[wait_count];
  wait->number = number;
  va_list args;
  va_start(args, number);
#ifdef SYS_epoll_pwait2
  if (number == SYS_epoll_pwait2) {
    (void)va_arg(args, int);
    (void)va_arg(args, struct epoll_event *);
    wait->max = va_arg(args, int);
    struct __kernel_timespec *time = va_arg(args, struct __kernel_timespec *);
    wait->infinite = time == NULL;
    if (time) { wait->sec = time->tv_sec; wait->nsec = time->tv_nsec; }
  } else
#endif
  if (number == SYS_ppoll) {
    struct pollfd *fd = va_arg(args, struct pollfd *);
    if (fd->events != POLLIN || va_arg(args, unsigned int) != 1) abort();
    struct __kernel_old_timespec *time = va_arg(args, struct __kernel_old_timespec *);
    wait->infinite = time == NULL;
    if (time) { wait->sec = time->tv_sec; wait->nsec = time->tv_nsec; }
  } else abort();
  va_end(args);
  int error = wait_errors[wait_count++];
  if (error) {
    errno = error;
    if (error == EINTR) probe_now += 100000;
    return -1;
  }
  return number == SYS_ppoll && probe_ready ? 1 : 0;
}

static int probe_epoll_wait(int fd, struct epoll_event *events, int max, int timeout) {
  (void)fd;
  if (timeout != 0 || max <= 0 || max > 64) abort();
  probe_drains++;
  events[0] = (struct epoll_event){ .events = EPOLLIN | EPOLLHUP, .data.ptr = &probe_tag };
  return 1;
}

static void reset_probe(void) {
  memset(waits, 0, sizeof(waits));
  memset(wait_errors, 0, sizeof(wait_errors));
  wait_count = 0;
  probe_now = 0;
  probe_ready = false;
  probe_drains = 0;
#ifdef SYS_epoll_pwait2
  epoll_pwait2_missing = false;
#endif
}
#endif

static int failed = 0;

static void check(const char *what, int ok, const char *detail) {
  printf("%-4s  %s%s%s\n", ok ? "ok" : "FAIL", what, detail[0] ? " " : "", detail);
  if (!ok) failed = 1;
}

#ifdef __linux__
static void precise_kernel_deadlines(void) {
  TsPoll p = {.opened = 1};
  TsPollEvent events[64];
  reset_probe();
  int n = probe_poll_wait(&p, 0.4, events, 64);
  check("fractional timeout reaches the kernel without millisecond rounding",
        n == 0 && wait_count == 1 && waits[0].sec == 0
        && waits[0].nsec >= 399999 && waits[0].nsec <= 400000, "");
  reset_probe();
  wait_errors[0] = EINTR;
  n = probe_poll_wait(&p, 0.4, events, 64);
  check("EINTR retains the original fractional deadline",
        n == 0 && wait_count == 2 && waits[1].sec == 0
        && waits[1].nsec >= 299999 && waits[1].nsec <= 300000, "");
  reset_probe();
  probe_poll_wait(&p, DBL_MAX, events, 64);
  check("huge deadlines clamp before integer conversion",
        wait_count == 1 && waits[0].sec == 2147483 && waits[0].nsec == 647000000, "");
  reset_probe();
  probe_poll_wait(&p, -1, events, 64);
  check("an infinite wait has no kernel deadline", wait_count == 1 && waits[0].infinite, "");
  reset_probe();
  probe_poll_wait(&p, 0.4, events, 0);
  check("an empty event buffer never reaches the kernel", wait_count == 0, "");
#ifdef SYS_epoll_pwait2
  reset_probe();
  wait_errors[0] = ENOSYS;
  probe_ready = true;
  n = probe_poll_wait(&p, 0.4, events, 100);
  check("ENOSYS falls back to precise ppoll and a nonblocking epoll drain",
        n == 1 && wait_count == 2 && waits[0].max == 64 && waits[1].number == SYS_ppoll
        && waits[1].nsec >= 399999 && waits[1].nsec <= 400000 && probe_drains == 1
        && events[0].tag == &probe_tag && events[0].what == (TS_EV_READ | TS_EV_EOF), "");
  wait_errors[2] = EINTR;
  n = probe_poll_wait(&p, 0.4, events, 1);
  check("the cached fallback preserves EINTR deadlines and readiness",
        n == 1 && wait_count == 4 && waits[2].number == SYS_ppoll && waits[3].number == SYS_ppoll
        && waits[3].nsec >= 299999 && waits[3].nsec <= 300000 && probe_drains == 2, "");
  reset_probe();
  wait_errors[0] = EINVAL;
  n = probe_poll_wait(&p, 0.4, events, 64);
  check("errors other than ENOSYS do not change the backend", n == 0 && wait_count == 1 && !epoll_pwait2_missing, "");
#endif
}
#endif

// A peer that half-closes with bytes still unread reports both, and the bytes
// survive. A reader that treats the EOF as done without draining first loses
// the tail of every response.
static void eof_keeps_the_bytes(TsPoll *p) {
  int sv[2];
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) {
    check("eof keeps the unread bytes", 0, "socketpair failed");
    return;
  }
  ssize_t wrote = write(sv[1], "hello", 5);
  (void)wrote;
  shutdown(sv[1], SHUT_WR);
  if (!tsi_poll_add(p, sv[0], TS_POLL_READ, (void *)sv)) {
    check("eof keeps the unread bytes", 0, strerror(errno));
    close(sv[0]);
    close(sv[1]);
    return;
  }
  TsPollEvent ev[4];
  int n = tsi_poll_wait(p, 500, ev, 4);
  char buf[16];
  ssize_t got = read(sv[0], buf, sizeof buf);
  char detail[96];
  snprintf(detail, sizeof detail, "(events=%d eof=%d read=%zd)", n,
           n > 0 && (ev[0].what & TS_EV_EOF) ? 1 : 0, got);
  check("eof keeps the unread bytes",
        n == 1 && (ev[0].what & TS_EV_EOF) && ev[0].tag == (void *)sv && got == 5, detail);
  tsi_poll_del(p, sv[0], TS_POLL_READ);
  close(sv[0]);
  close(sv[1]);
}

// kqueue reports a bad registration inside the event list rather than from the
// call, so a wrapper that only checks the return code registers nothing and
// then waits for ever.
static void bad_registration_is_reported(TsPoll *p) {
  int fd = dup(0);
  close(fd);
  int added = tsi_poll_add(p, fd, TS_POLL_READ, &fd);
  char detail[64];
  snprintf(detail, sizeof detail, "(errno=%d)", added ? 0 : errno);
  check("a closed descriptor is refused", !added, detail);
  if (added) tsi_poll_del(p, fd, TS_POLL_READ);
}

// `usleep` left POSIX in 2008, so it is hidden wherever the namespace is the
// standard one. This is the replacement it names.
static void nap_ms(long ms) {
  struct timespec t = {ms / 1000, (ms % 1000) * 1000000L};
  nanosleep(&t, NULL);
}

static void *waker(void *arg) {
  nap_ms(50);
  tsi_poll_wake((TsPoll *)arg);
  return NULL;
}

// The primitive the file threadpool and cross-thread cancellation both need
// before either can exist.
static void wake_from_another_thread(TsPoll *p) {
  pthread_t th;
  if (pthread_create(&th, NULL, waker, p) != 0) {
    check("a wake reaches a blocked wait", 0, "could not start a thread");
    return;
  }
  TsPollEvent ev[4];
  int n = tsi_poll_wait(p, 2000, ev, 4);
  pthread_join(th, NULL);
  check("a wake reaches a blocked wait", n == 1 && (ev[0].what & TS_EV_WAKE), "");
}

// The timeout has to be honoured rather than rounded to zero: a sub-millisecond
// wait that returns at once spins a core until the deadline passes, which is
// the shape of the bug the timer path would show as noise.
static void a_short_timeout_still_waits(TsPoll *p) {
  struct timespec a;
  struct timespec b;
  clock_gettime(CLOCK_MONOTONIC, &a);
  TsPollEvent ev[4];
  int n = tsi_poll_wait(p, 0.4, ev, 4);
  clock_gettime(CLOCK_MONOTONIC, &b);
  double ms = ((double)b.tv_sec - (double)a.tv_sec) * 1000.0
              + ((double)b.tv_nsec - (double)a.tv_nsec) / 1e6;
  char detail[64];
  snprintf(detail, sizeof detail, "(%d events after %.2f ms)", n, ms);
  check("a sub-millisecond timeout waits", n == 0 && ms >= 0.3, detail);
}

// Nothing registered and nothing waiting is how the loop tells a deadlock from
// an idle turn, so the count has to come back to where it started.
static void registrations_are_counted(TsPoll *p) {
  int sv[2];
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) {
    check("registrations are counted", 0, "socketpair failed");
    return;
  }
  int64_t before = p->watched;
  tsi_poll_add(p, sv[0], TS_POLL_READ, sv);
  tsi_poll_add(p, sv[1], TS_POLL_WRITE, sv);
  int64_t during = p->watched;
  tsi_poll_del(p, sv[0], TS_POLL_READ);
  tsi_poll_del(p, sv[1], TS_POLL_WRITE);
  char detail[64];
  snprintf(detail, sizeof detail, "(%lld then %lld then %lld)", (long long)before,
           (long long)during, (long long)p->watched);
  check("registrations are counted", during == before + 2 && p->watched == before, detail);
  close(sv[0]);
  close(sv[1]);
}

// Widening and narrowing what one descriptor is watched for.
//
// A socket asks for one direction at a time and changes its mind between
// operations, so this is the ordinary path rather than an edge. The two
// backends do it differently, which is the reason it is behind one call:
// kqueue adds and deletes a filter each, epoll modifies a single registration,
// and only one of the two answers EEXIST if it is asked to add twice.
//
// The count is per descriptor either way. A socket watched both ways is still
// one thing that can wake the loop, so a count that went up twice would leave
// a closed socket looking like a reason to keep waiting.
static void interest_changes(TsPoll *p) {
  int sv[2];
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) {
    check("interest changes", 0, "socketpair failed");
    return;
  }
  int64_t before = p->watched;
  int ok = tsi_poll_set(p, sv[0], 0, TS_POLL_READ, sv);
  int64_t one = p->watched;
  // Widened while it is already registered, which is the add-twice case.
  ok = ok && tsi_poll_set(p, sv[0], TS_POLL_READ, TS_POLL_READ | TS_POLL_WRITE, sv);
  int64_t both = p->watched;
  // The other half is writable and nothing has been sent, so exactly one event
  // should be here: a change that registered nothing would report none.
  TsPollEvent ev[4];
  int n = tsi_poll_wait(p, 50.0, ev, 4);
  int writable = n == 1 && ev[0].tag == sv && (ev[0].what & TS_EV_WRITE);
  ok = ok && tsi_poll_set(p, sv[0], TS_POLL_READ | TS_POLL_WRITE, TS_POLL_READ, sv);
  // Narrowed back, so the writable side is gone and nothing is ready.
  int quiet = tsi_poll_wait(p, 10.0, ev, 4) == 0;
  ok = ok && tsi_poll_set(p, sv[0], TS_POLL_READ, 0, NULL);
  char detail[128];
  snprintf(detail, sizeof detail,
           "(%lld, %lld, %lld, %lld; writable %d, quiet after narrowing %d)",
           (long long)before, (long long)one, (long long)both,
           (long long)p->watched, writable, quiet);
  check("one descriptor, an interest that changes",
        ok && one == before + 1 && both == one && p->watched == before && writable
            && quiet,
        detail);
  close(sv[0]);
  close(sv[1]);
}

// A change must not eat an event that is already pending.
//
// The change call used to pass an event list, because that is how kqueue
// reports a registration that failed. It also collects whatever is *ready*, and
// what was ready went in the bin: a pool thread's wake, triggered while the
// loop was busy, was consumed by the very `kevent` that armed a socket, and the
// loop then slept on a promise that had already been settled. Nothing could
// reach it while the only thing a completion did was settle a promise, so it
// arrived with the first one that registered a descriptor.
static void a_change_keeps_a_pending_wake(TsPoll *p) {
  int sv[2];
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) {
    check("a change keeps a pending wake", 0, "socketpair failed");
    return;
  }
  // Triggered with nothing waiting, so it is pending rather than delivered.
  tsi_poll_wake(p);
  // Neither half has been written to, so this descriptor is not ready and the
  // wake is the only thing that can come back.
  int added = tsi_poll_add(p, sv[0], TS_POLL_READ, sv);
  TsPollEvent ev[4];
  int n = tsi_poll_wait(p, 500, ev, 4);
  int woke = 0;
  for (int i = 0; i < n; i++) {
    if (ev[i].what & TS_EV_WAKE) woke = 1;
  }
  char detail[96];
  snprintf(detail, sizeof detail, "(added %d, %d events, woke %d)", added, n, woke);
  check("a change keeps a pending wake", added && woke, detail);
  tsi_poll_del(p, sv[0], TS_POLL_READ);
  close(sv[0]);
  close(sv[1]);
}

// A zeroed poller is a valid unopened one, and nothing opens it until a
// descriptor is registered. A program that never touches one waits through the
// sleep it always did, and this is what says so.
static void unopened_until_registered(TsPoll *p) {
  int before = p->opened;
  TsPollEvent ev[4];
  int n = tsi_poll_wait(p, 1.0, ev, 4);
  char detail[64];
  snprintf(detail, sizeof detail, "(opened %d then %d)", before, p->opened);
  check("nothing opens a poller on its own", !before && !p->opened && n == 0, detail);
}

int main(void) {
#ifdef __linux__
  precise_kernel_deadlines();
#endif
  // The loop this sits in is a file-scope object, so this is the state it
  // starts every program in.
  TsPoll p = {0};
  unopened_until_registered(&p);
  a_short_timeout_still_waits(&p);
  eof_keeps_the_bytes(&p);
  a_short_timeout_still_waits(&p);
  bad_registration_is_reported(&p);
  wake_from_another_thread(&p);
  registrations_are_counted(&p);
  interest_changes(&p);
  a_change_keeps_a_pending_wake(&p);
  tsi_poll_close(&p);
  if (!failed) puts("poll tests pass");
  return failed;
}
