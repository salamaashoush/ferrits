#!/usr/bin/env bash
# What kqueue and epoll actually report, on this machine.
#
# The scheduler waits on time today and nothing else, so adding sockets means
# `pump_once` grows a second wakeup source. Four of that poller's decisions are
# platform behaviour rather than design, and each one is a bug that only shows
# up under load if it is guessed instead of measured:
#
#   1. A peer that half-closes with bytes still unread. If EOF is reported and
#      the unread bytes are not, the poller has to drain before it may treat
#      EOF as done, or every response loses its tail.
#   2. A registration that fails. kqueue reports it inside the event list
#      rather than from the call, so a poller that only checks the return value
#      registers nothing and waits forever.
#   3. Waking a blocked wait from another thread, which the fs threadpool and
#      cross-thread cancellation both need before either can exist.
#   4. A connect() that is refused. It completes as *writable*, so without the
#      SO_ERROR read a refused connection looks like a successful one.
#
# Run it on any platform before trusting the answer there.
set -eu
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

cat > "$work/probe.c" <<'C'
#include <errno.h>
#include <netinet/in.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#if defined(__APPLE__) || defined(__FreeBSD__)
#include <sys/event.h>
#define BACKEND "kqueue"
#else
#include <sys/epoll.h>
#include <sys/eventfd.h>
#define BACKEND "epoll"
#endif

static int failed = 0;

static void say(const char *what, int ok, const char *detail) {
  printf("%-28s %-4s %s\n", what, ok ? "ok" : "BAD", detail);
  if (!ok) failed = 1;
}

/* A poller, in the six calls the runtime would wrap it in. */
static int poll_fd;
#if defined(__APPLE__) || defined(__FreeBSD__)
static int poll_open(void) { return (poll_fd = kqueue()) >= 0; }
static int poll_add_read(int fd) {
  struct kevent ch;
  EV_SET(&ch, (uintptr_t)fd, EVFILT_READ, EV_ADD, 0, 0, NULL);
  struct kevent ev;
  int n = kevent(poll_fd, &ch, 1, &ev, 1, &(struct timespec){0, 0});
  /* A bad registration comes back as an event, not as a return code. */
  if (n == 1 && (ev.flags & EV_ERROR) && ev.data) { errno = (int)ev.data; return 0; }
  return n >= 0;
}
static int poll_add_write(int fd) {
  struct kevent ch;
  EV_SET(&ch, (uintptr_t)fd, EVFILT_WRITE, EV_ADD, 0, 0, NULL);
  return kevent(poll_fd, &ch, 1, NULL, 0, NULL) >= 0;
}
static int wake_arm(void) {
  struct kevent ch;
  EV_SET(&ch, 1, EVFILT_USER, EV_ADD | EV_CLEAR, 0, 0, NULL);
  return kevent(poll_fd, &ch, 1, NULL, 0, NULL) >= 0;
}
static int wake_fire(void) {
  struct kevent ch;
  EV_SET(&ch, 1, EVFILT_USER, EV_ENABLE, NOTE_TRIGGER, 0, NULL);
  return kevent(poll_fd, &ch, 1, NULL, 0, NULL) >= 0;
}
/* Answers: 1 readable, 2 eof, 4 writable, 8 woken, 0 timeout. `avail` takes
   the byte count the backend reports alongside the event, where it has one. */
static int poll_wait(int ms, long *avail) {
  struct kevent ev;
  struct timespec ts = {ms / 1000, (long)(ms % 1000) * 1000000L};
  int n = kevent(poll_fd, NULL, 0, &ev, 1, ms < 0 ? NULL : &ts);
  if (n <= 0) return 0;
  int r = 0;
  if (ev.filter == EVFILT_READ) { r |= 1; if (avail) *avail = (long)ev.data; }
  if (ev.filter == EVFILT_WRITE) r |= 4;
  if (ev.filter == EVFILT_USER) r |= 8;
  if (ev.flags & EV_EOF) r |= 2;
  return r;
}
#else
static int wake_efd = -1;
static int poll_open(void) { return (poll_fd = epoll_create1(EPOLL_CLOEXEC)) >= 0; }
static int poll_add(int fd, uint32_t events) {
  struct epoll_event e = {.events = events, .data = {.fd = fd}};
  return epoll_ctl(poll_fd, EPOLL_CTL_ADD, fd, &e) == 0;
}
/* EPOLLRDHUP is the half-close signal and is not implied by EPOLLIN. */
static int poll_add_read(int fd) { return poll_add(fd, EPOLLIN | EPOLLRDHUP); }
static int poll_add_write(int fd) { return poll_add(fd, EPOLLOUT); }
static int wake_arm(void) {
  wake_efd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
  return wake_efd >= 0 && poll_add(wake_efd, EPOLLIN);
}
static int wake_fire(void) {
  uint64_t one = 1;
  return write(wake_efd, &one, sizeof one) == (ssize_t)sizeof one;
}
static int poll_wait(int ms, long *avail) {
  struct epoll_event ev;
  int n = epoll_wait(poll_fd, &ev, 1, ms);
  if (n <= 0) return 0;
  int r = 0;
  if (ev.data.fd == wake_efd) return 8;
  if (ev.events & EPOLLIN) r |= 1;
  if (ev.events & (EPOLLRDHUP | EPOLLHUP)) r |= 2;
  if (ev.events & EPOLLOUT) r |= 4;
  if (avail) *avail = -1;  /* epoll reports readiness, never a count */
  return r;
}
#endif

/* 1. Bytes still unread when the peer half-closes. */
static void probe_half_close(void) {
  int sv[2];
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) { say("half close", 0, "socketpair failed"); return; }
  write(sv[1], "hello", 5);
  shutdown(sv[1], SHUT_WR);
  if (!poll_add_read(sv[0])) { say("half close", 0, strerror(errno)); return; }
  long avail = -1;
  int r = poll_wait(500, &avail);
  char buf[16];
  ssize_t got = read(sv[0], buf, sizeof buf);
  char detail[128];
  snprintf(detail, sizeof detail, "eof=%d readable=%d reported=%ld read=%zd",
           (r & 2) != 0, (r & 1) != 0, avail, got);
  /* The bytes must survive the EOF, whether or not the count is reported. */
  say("eof with unread bytes", (r & 2) && got == 5, detail);
  close(sv[0]); close(sv[1]);
}

/* 2. A registration that cannot succeed. */
static void probe_bad_registration(void) {
  int fd = dup(0);
  close(fd);
  int ok = !poll_add_read(fd);
  char detail[64];
  snprintf(detail, sizeof detail, "reported as a failure, errno=%d", ok ? errno : 0);
  say("closed fd registration", ok, ok ? detail : "accepted silently, so it would never fire");
}

/* 3. A wake from a thread that is not the one waiting. */
static void *waker(void *unused) {
  (void)unused;
  /* `usleep` left POSIX in 2008 and musl hides it accordingly. */
  struct timespec t = {0, 50 * 1000000L};
  nanosleep(&t, NULL);
  wake_fire();
  return NULL;
}
static void probe_wake(void) {
  if (!wake_arm()) { say("cross-thread wake", 0, "could not arm"); return; }
  pthread_t th;
  pthread_create(&th, NULL, waker, NULL);
  int r = poll_wait(2000, NULL);
  pthread_join(th, NULL);
  say("cross-thread wake", (r & 8) != 0, (r & 8) ? "a blocked wait woke" : "timed out");
}

/* 4. A connect() nobody is listening for. */
static void probe_refused_connect(void) {
  int fd = socket(AF_INET, SOCK_STREAM, 0);
  int nonblock = 1;
  ioctl(fd, FIONBIO, &nonblock);
  struct sockaddr_in a;
  memset(&a, 0, sizeof a);
  a.sin_family = AF_INET;
  a.sin_port = htons(1);           /* reserved, and nothing listens there */
  a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  int rc = connect(fd, (struct sockaddr *)&a, sizeof a);
  if (rc == 0) { say("refused connect", 0, "connected, so the port is in use"); close(fd); return; }
  if (!poll_add_write(fd)) { say("refused connect", 0, strerror(errno)); close(fd); return; }
  int r = poll_wait(1000, NULL);
  int err = 0;
  socklen_t len = sizeof err;
  getsockopt(fd, SOL_SOCKET, SO_ERROR, &err, &len);
  char detail[128];
  snprintf(detail, sizeof detail, "writable=%d eof=%d SO_ERROR=%d (%s)",
           (r & 4) != 0, (r & 2) != 0, err, err ? strerror(err) : "none");
  say("refused connect", err != 0, detail);
  close(fd);
}

int main(void) {
  if (!poll_open()) { perror("poller"); return 1; }
  printf("backend: %s\n\n", BACKEND);
  probe_half_close();
  probe_bad_registration();
  probe_wake();
  probe_refused_connect();
  puts("");
  puts(failed ? "NOT OK: a poller written against the assumed answers would be wrong here"
              : "OK: the four answers the poller is written against hold on this machine");
  return failed;
}
C

cc=${FERRITS_CLANG:-clang}
"$cc" -std=c23 -D_POSIX_C_SOURCE=200809L -D_DARWIN_C_SOURCE -O1 \
    -Wall -Wextra "$work/probe.c" -o "$work/probe"
"$work/probe"
