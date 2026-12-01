// `process.on` for the events node's `process` has that this runtime emits:
// a signal by name, and `exit`.
//
// A signal is caught the way the child reaper catches `SIGCHLD`: the handler
// writes the signal's number to a self-pipe and nothing else, and the loop
// reads the pipe and runs the listeners on the program's thread. The pipe is
// watched weakly, because node lets a program that is only listening for a
// signal exit. While a signal has a listener its default action is off, which
// is what makes `process.on("SIGINT", f)` stop Ctrl-C from ending the program,
// and it comes back with the last listener's removal.
//
// `exit` runs once, as the process exits by `process.exit` or by running out
// of work, with the status it exits with.

#include "rt.h"
#include "async.h"
#include "emitter.h"
#include "poll.h"
#include "text.h"

#include <stdbool.h>
#include <stdint.h>
#include <string.h>

// The listeners for an event this runtime never emits, kept by name so that
// `off` finds them and `listenerCount` counts them, which node does.
typedef struct {
  char *name;
  TsListener *head;
} Unemitted;
static Unemitted *unemitted;
static int unemitted_len, unemitted_cap;

static TsListener **unemitted_list(const char *n, bool make) {
  for (int i = 0; i < unemitted_len; i++)
    if (!strcmp(unemitted[i].name, n)) return &unemitted[i].head;
  if (!make) return NULL;
  if (unemitted_len == unemitted_cap) {
    unemitted_cap = unemitted_cap ? unemitted_cap * 2 : 4;
    unemitted = realloc(unemitted, (size_t)unemitted_cap * sizeof *unemitted);
    if (!unemitted) trap("out of memory");
  }
  unemitted[unemitted_len] = (Unemitted){strdup(n), NULL};
  return &unemitted[unemitted_len++].head;
}

// `exit` listeners, which every target runs: at `process.exit(code)` with
// its code, and as the process ends otherwise with `process.exitCode`.
int32_t ts_exit_status(void);
static TsListener *exit_listeners;
static bool exit_hooked;
static bool exit_ran;

static void run_exit_listeners(void) {
  if (exit_ran) return;
  exit_ran = true;
  tsi_emit_num(&exit_listeners, (double)ts_exit_status());
}

void tsi_procsig_exit(int code) {
  if (exit_ran || !exit_listeners) return;
  exit_ran = true;
  tsi_emit_num(&exit_listeners, (double)code);
}

static bool listen_exit(const char *n, void *cb, double mode) {
  if (strcmp(n, "exit")) return false;
  tsi_listen(&exit_listeners, cb, (int32_t)mode);
  if (!exit_hooked) {
    exit_hooked = true;
    atexit(run_exit_listeners);
  }
  return true;
}

#if TS_HAS_CHILD

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <unistd.h>

int tsi_signal_number(const char *name);
int32_t ts_exit_status(void);

#define PROCSIG_MAX 65

typedef struct {
  int32_t rc;
  int32_t kind;
} ProcSignalWait;

static ProcSignalWait signal_wait = {TS_RC_PERSISTENT, TS_OBJ_PROC_SIGNAL};
static int signal_pipe[2] = {-1, -1};
static TsListener *signal_listeners[PROCSIG_MAX];
static const char *signal_names[PROCSIG_MAX];
static bool signal_caught[PROCSIG_MAX];
static struct sigaction signal_before[PROCSIG_MAX];
static int signal_watching;

static void on_signal(int sig) {
  int saved = errno;
  unsigned char one = (unsigned char)sig;
  ssize_t ignored = write(signal_pipe[1], &one, 1);
  (void)ignored;
  errno = saved;
}

static void nonblock(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
  fl = fcntl(fd, F_GETFD, 0);
  if (fl >= 0) fcntl(fd, F_SETFD, fl | FD_CLOEXEC);
}

static void procsig_poll_event(void *tag, int32_t what, int32_t err) {
  (void)err;
  tsi_procsig_ready(tag, what);
}

static void watch_sync(void) {
  int any = 0;
  for (int s = 1; s < PROCSIG_MAX; s++) any |= signal_caught[s];
  int want = any ? TS_POLL_READ : 0;
  int was = signal_watching ? TS_POLL_READ : 0;
  if (want == was || signal_pipe[0] < 0) return;
  static const TsPollTagOps procsig_poll_ops = { NULL, NULL, procsig_poll_event };
  if (want) tsi_loop_register_tag(TS_OBJ_PROC_SIGNAL, &procsig_poll_ops);
  if (tsi_loop_watch_weak(signal_pipe[0], was, want, &signal_wait)) signal_watching = want ? 1 : 0;
}

// Whether the signal's own handler should be this runtime's, which is while
// anything listens for it.
static void catch_sync(int sig) {
  bool want = signal_listeners[sig] != NULL;
  if (want == signal_caught[sig]) return;
  if (want) {
    if (signal_pipe[0] < 0) {
      if (pipe(signal_pipe) != 0) return;
      nonblock(signal_pipe[0]);
      nonblock(signal_pipe[1]);
    }
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = on_signal;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = SA_RESTART;
    if (sigaction(sig, &sa, &signal_before[sig]) != 0) return;
  } else {
    sigaction(sig, &signal_before[sig], NULL);
  }
  signal_caught[sig] = want;
  watch_sync();
}

// `process.on(name, listener)`, `once` and `off`, by the event's name. A name
// that is neither `exit` nor a signal this platform has is an event nothing
// here emits, so the listener is never run, as it would not be in node.
void ts_process_on(TsString *name, void *cb, double mode) {
  const char *n = tsi_cstr(name);
  if (listen_exit(n, cb, mode)) return;
  int sig = tsi_signal_number(n);
  if (sig <= 0 || sig >= PROCSIG_MAX || sig == SIGKILL || sig == SIGSTOP) {
    tsi_listen(unemitted_list(n, true), cb, (int32_t)mode);
    return;
  }
  if (!signal_names[sig]) signal_names[sig] = strdup(n);
  tsi_listen(&signal_listeners[sig], cb, (int32_t)mode);
  catch_sync(sig);
}

// `process.listenerCount(name)`.
double ts_process_listener_count(TsString *name) {
  const char *n = tsi_cstr(name);
  if (!strcmp(n, "exit")) return (double)tsi_listener_count(exit_listeners);
  int sig = tsi_signal_number(n);
  if (sig > 0 && sig < PROCSIG_MAX && sig != SIGKILL && sig != SIGSTOP)
    return (double)tsi_listener_count(signal_listeners[sig]);
  // node prints a warning through a listener of its own, which counts.
  double own = !strcmp(n, "warning") ? 1 : 0;
  TsListener **list = unemitted_list(n, false);
  return own + (list ? (double)tsi_listener_count(*list) : 0);
}

void tsi_procsig_ready(void *tag, int32_t what) {
  (void)tag;
  (void)what;
  unsigned char got[64];
  ssize_t n;
  while ((n = read(signal_pipe[0], got, sizeof got)) > 0) {
    for (ssize_t i = 0; i < n; i++) {
      int sig = got[i];
      if (sig <= 0 || sig >= PROCSIG_MAX || !signal_listeners[sig]) continue;
      TsString *name = ts_str_new_lit(signal_names[sig]);
      tsi_emit1(&signal_listeners[sig], name);
      ts_str_drop(name);
      catch_sync(sig);
    }
  }
}

#else

// Nothing here is emitted, and every registration is still kept by name so
// that `off` and `listenerCount` answer node's.
void ts_process_on(TsString *name, void *cb, double mode) {
  const char *n = tsi_cstr(name);
  if (listen_exit(n, cb, mode)) return;
  tsi_listen(unemitted_list(n, true), cb, (int32_t)mode);
}

double ts_process_listener_count(TsString *name) {
  const char *n = tsi_cstr(name);
  if (!strcmp(n, "exit")) return (double)tsi_listener_count(exit_listeners);
  double own = !strcmp(n, "warning") ? 1 : 0;
  TsListener **list = unemitted_list(n, false);
  return own + (list ? (double)tsi_listener_count(*list) : 0);
}

void tsi_procsig_ready(void *tag, int32_t what) {
  (void)tag;
  (void)what;
}


#endif
