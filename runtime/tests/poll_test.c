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

static int failed = 0;

static void check(const char *what, int ok, const char *detail) {
  printf("%-4s  %s%s%s\n", ok ? "ok" : "FAIL", what, detail[0] ? " " : "", detail);
  if (!ok) failed = 1;
}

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
  // The loop this sits in is a file-scope object, so this is the state it
  // starts every program in.
  TsPoll p = {0};
  unopened_until_registered(&p);
  a_short_timeout_still_waits(&p);
  eof_keeps_the_bytes(&p);
  bad_registration_is_reported(&p);
  wake_from_another_thread(&p);
  registrations_are_counted(&p);
  interest_changes(&p);
  a_change_keeps_a_pending_wake(&p);
  tsi_poll_close(&p);
  if (!failed) puts("poll tests pass");
  return failed;
}
