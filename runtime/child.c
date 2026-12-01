// `node:child_process`'s synchronous half: a command run to completion, its
// output answered, and its standard error both forwarded and kept.
//
// **`posix_spawnp` rather than `fork` and `exec`.** This runtime has a thread
// pool, and the child of a `fork` in a threaded program may call only
// async-signal-safe functions; marshalling an argument vector is not one.
// `posix_spawnp` does the whole of it in one call the library is free to
// implement with `clone` or `vfork`.
//
// **A socketpair for the child's input, and pipes for its two outputs.** A
// `write` into a pipe whose reader has gone raises `SIGPIPE`, which would kill
// this process where node's ignores it; a socket takes `MSG_NOSIGNAL` and
// answers `EPIPE` instead, so the hazard goes without this file reaching for a
// signal disposition the whole program shares. The child cannot tell the
// difference: neither is a terminal and neither seeks.
//
// **Both outputs are drained together.** Node keeps the child's standard error
// as well as its output, a failed `execSync` carrying that error in its
// message, and reading one to the end before the other deadlocks the moment
// the child fills the one nobody is reading.
#include "async.h"
#include "collections.h"
#include "emitter.h"
#include "except.h"
#include "fs.h"
#include "child.h"
#include "stream_wrap.h"
#include "poll.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <errno.h>
#include <sys/stat.h>
#include <limits.h>
#include <paths.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

#define CHILD_CHUNK 65536

typedef struct {
  char *data;
  int64_t len;
  int64_t cap;
} ChildBuf;

// One read into the buffer, growing it first. Answers what `read` did, so zero
// is the end and a negative is a failure the caller stops on.
static ssize_t child_take(ChildBuf *b, int fd) {
  if (b->len + CHILD_CHUNK > b->cap) {
    int64_t next = b->cap ? b->cap * 2 : CHILD_CHUNK * 2;
    while (next < b->len + CHILD_CHUNK) next *= 2;
    char *bigger = realloc(b->data, (size_t)next);
    if (!bigger) return -1;
    b->data = bigger;
    b->cap = next;
  }
  ssize_t n;
  do {
    n = read(fd, b->data + b->len, CHILD_CHUNK);
  } while (n < 0 && errno == EINTR);
  if (n > 0) b->len += n;
  return n;
}

// Everything a caller has to give back, whichever way the run ended.
typedef struct {
  int in;
  int out;
  int err;
  pid_t pid;
} ChildPipes;

static void child_cloexec(int fd) {
  int fl = fcntl(fd, F_GETFD, 0);
  if (fl >= 0) fcntl(fd, F_SETFD, fl | FD_CLOEXEC);
}

static void child_close(int *fd) {
  if (*fd >= 0) close(*fd);
  *fd = -1;
}

enum { CHILD_PIPE = 0, CHILD_INHERIT = 1, CHILD_IGNORE = 2 };

// One of the child's descriptors, as its option says: the child's end of a
// pipe in its place, nothing where it is this process's own, and the null
// device where it goes nowhere.
// POSIX 2024 named it without the suffix, and the macOS 26 SDK deprecates the
// old name; glibc still has only the `_np` spelling.
static int spawn_chdir(posix_spawn_file_actions_t *fa, const char *dir) {
#if defined(__APPLE__) && defined(__MAC_26_0)
  return posix_spawn_file_actions_addchdir(fa, dir);
#else
  return posix_spawn_file_actions_addchdir_np(fa, dir);
#endif
}

static void child_route(posix_spawn_file_actions_t *fa, int fd, const int ends[2], int child_end, int how) {
  if (how == CHILD_PIPE) {
    posix_spawn_file_actions_adddup2(fa, ends[child_end], fd);
    posix_spawn_file_actions_addclose(fa, ends[1 - child_end]);
  } else if (how == CHILD_IGNORE) {
    posix_spawn_file_actions_addopen(fa, fd, "/dev/null", fd == 0 ? O_RDONLY : O_WRONLY, 0);
  }
}

// The whole run: start the child, feed it, drain it, and wait for it. Answers
// zero where the child ran and an `errno` where it could not be started, which
// is the difference between a command that failed and one that is not there.
//
// `routes` says where each of the three descriptors goes, as `spawnSync`'s
// `stdio` does; the others pipe all three. A descriptor that is not piped has
// nothing here to drain or feed, so its end is never opened.
static int child_run(char *const argv[], const char *cwd, const char *input,
                     int64_t input_len, ChildBuf *out, ChildBuf *err,
                     int *wait_status, int forward, const int routes[3],
                     pid_t *started) {
  static const int piped[3] = {CHILD_PIPE, CHILD_PIPE, CHILD_PIPE};
  if (!routes) routes = piped;
  int inpair[2] = {-1, -1};
  int outpipe[2] = {-1, -1};
  int errpipe[2] = {-1, -1};
  int why = 0;
  if (routes[0] == CHILD_PIPE && socketpair(AF_UNIX, SOCK_STREAM, 0, inpair) != 0) return errno;
  if (routes[1] == CHILD_PIPE && pipe(outpipe) != 0) {
    why = errno;
    goto closing;
  }
  if (routes[2] == CHILD_PIPE && pipe(errpipe) != 0) {
    why = errno;
    goto closing;
  }

  posix_spawn_file_actions_t fa;
  if ((why = posix_spawn_file_actions_init(&fa)) != 0) goto closing;
  child_route(&fa, 0, inpair, 1, routes[0]);
  child_route(&fa, 1, outpipe, 1, routes[1]);
  child_route(&fa, 2, errpipe, 1, routes[2]);
  if (cwd) spawn_chdir(&fa, cwd);

  pid_t pid = -1;
  why = posix_spawnp(&pid, argv[0], &fa, NULL, argv, environ);
  if (started) *started = why ? 0 : pid;
  posix_spawn_file_actions_destroy(&fa);
  // The ends the child owns now. Closing them here is what makes the reads
  // below see an end at all.
  child_close(&inpair[1]);
  child_close(&outpipe[1]);
  child_close(&errpipe[1]);
  if (why) goto closing;

  int64_t fed = 0;
  // Nothing to feed is an immediate end of input, which is node's answer for
  // `execSync("cat")`: the child reads nothing rather than the parent's own
  // standard input.
  if (!input || input_len == 0) child_close(&inpair[0]);
  while (outpipe[0] >= 0 || errpipe[0] >= 0 || inpair[0] >= 0) {
    struct pollfd fds[3];
    int n = 0;
    int at_out = -1;
    int at_err = -1;
    int at_in = -1;
    if (outpipe[0] >= 0) {
      at_out = n;
      fds[n].fd = outpipe[0];
      fds[n].events = POLLIN;
      fds[n++].revents = 0;
    }
    if (errpipe[0] >= 0) {
      at_err = n;
      fds[n].fd = errpipe[0];
      fds[n].events = POLLIN;
      fds[n++].revents = 0;
    }
    if (inpair[0] >= 0) {
      at_in = n;
      fds[n].fd = inpair[0];
      fds[n].events = POLLOUT;
      fds[n++].revents = 0;
    }
    if (poll(fds, (nfds_t)n, -1) < 0) {
      if (errno == EINTR) continue;
      why = errno;
      break;
    }
    if (at_out >= 0 && fds[at_out].revents) {
      if (child_take(out, outpipe[0]) <= 0) child_close(&outpipe[0]);
    }
    if (at_err >= 0 && fds[at_err].revents) {
      int64_t was = err->len;
      if (child_take(err, errpipe[0]) <= 0) {
        child_close(&errpipe[0]);
      } else if (forward) {
        // Forwarded as well as kept, which is what the synchronous half does:
        // a build script sees the child's diagnostics as it runs and the
        // message a failure throws carries them too. The asynchronous half
        // only keeps them, which is node's answer for that one.
        ssize_t ignored = write(2, err->data + was, (size_t)(err->len - was));
        (void)ignored;
      }
    }
    if (at_in >= 0 && fds[at_in].revents) {
      if (fds[at_in].revents & (POLLERR | POLLHUP)) {
        child_close(&inpair[0]);
      } else {
        ssize_t put = send(inpair[0], input + fed, (size_t)(input_len - fed),
                           MSG_NOSIGNAL);
        if (put > 0) fed += put;
        if (put < 0 && errno == EINTR) continue;
        if (put <= 0 || fed >= input_len) child_close(&inpair[0]);
      }
    }
  }

  int status = 0;
  for (;;) {
    if (waitpid(pid, &status, 0) >= 0) break;
    if (errno != EINTR) {
      why = errno;
      break;
    }
  }
  *wait_status = status;

closing:
  child_close(&inpair[0]);
  child_close(&inpair[1]);
  child_close(&outpipe[0]);
  child_close(&outpipe[1]);
  child_close(&errpipe[0]);
  child_close(&errpipe[1]);
  return why;
}

// Everything a run produced, with nothing raised. A failure has to be reported
// after the caller's own buffers have gone back, and `tsi_throw_message` does
// not come back, so the message is built while everything is still live and
// the raise is the last statement there is.
typedef struct {
  ChildBuf out;
  ChildBuf err;
  // The `errno` where the child could not be started, which is not the same
  // thing as a command that ran and failed.
  int why;
  int failed;
} ChildRun;

static ChildRun child_collect(char *const argv[], TsString *cwd,
                              TsString *input) {
  ChildRun r = {{NULL, 0, 0}, {NULL, 0, 0}, 0, 0};
  int status = 0;
  const char *fed = input ? tsi_utf8(input) : NULL;
  int64_t fed_len = input ? input->len : 0;
  r.why = child_run(argv, cwd && cwd->len ? tsi_cstr(cwd) : NULL, fed, fed_len,
                    &r.out, &r.err, &status, 1, NULL, NULL);
  r.failed = !r.why && (!WIFEXITED(status) || WEXITSTATUS(status) != 0);
  return r;
}

// Node's own two shapes: a command that could not be started names the call
// that could not start it and the code, and one that ran and failed names
// itself and carries the standard error it wrote. Answers whether there was a
// failure at all.
//
// `verb` is `spawnSync` for the synchronous half and `spawn` for the other,
// which is node's wording for each and not a detail: it is what a program
// matching on the message reads.
static int child_message(char *msg, size_t room, const ChildRun *r,
                         const char *shown, const char *verb) {
  if (r->why) {
    const char *code;
    const char *text;
    tsi_uv_error(r->why, &code, &text);
    (void)text;
    snprintf(msg, room, "%s %s %s", verb, shown, code);
    return 1;
  }
  if (!r->failed) return 0;
  if (r->err.len > 0) {
    // Bounded by what the buffer holds rather than by what the child wrote: a
    // command that failed after a megabyte of diagnostics still has to answer
    // a message, and the diagnostics have already been forwarded as they came.
    size_t used = strlen("Command failed: \n") + strlen(shown);
    int keep = used + 1 < room ? (int)(room - used - 1) : 0;
    if ((int64_t)keep > r->err.len) keep = (int)r->err.len;
    snprintf(msg, room, "Command failed: %s\n%.*s", shown, keep, r->err.data);
  } else {
    snprintf(msg, room, "Command failed: %s", shown);
  }
  return 1;
}

// The argument vector, in one buffer this call owns.
//
// `posix_spawnp` takes `char *const argv[]` and the bytes behind a `TsString`
// are `const char *`, so a vector pointing at them would have to cast the
// qualifier away. Copying is what makes it honest, and it costs one allocation
// on a call that is about to start a process. It also settles the question of
// how long `tsi_cstr`'s answer lives, which is a question this file would
// rather not depend on.
typedef struct {
  char **argv;
  char *store;
  // The parts joined by spaces, which is what a failure names for
  // `execFileSync`. Nothing is quoted, because nothing is parsed again.
  char *label;
} ChildArgs;

static void child_args_free(ChildArgs *a) {
  free(a->argv);
  free(a->store);
  free(a->label);
}

static int child_args_build(ChildArgs *a, const char *const *parts, int64_t n) {
  size_t room = 1;
  for (int64_t i = 0; i < n; i++) room += strlen(parts[i]) + 1;
  a->store = malloc(room);
  a->label = malloc(room);
  a->argv = calloc((size_t)n + 1, sizeof *a->argv);
  if (!a->store || !a->label || !a->argv) return 0;
  size_t at = 0;
  size_t lat = 0;
  for (int64_t i = 0; i < n; i++) {
    size_t len = strlen(parts[i]);
    a->argv[i] = a->store + at;
    memcpy(a->store + at, parts[i], len + 1);
    at += len + 1;
    if (i) a->label[lat++] = ' ';
    memcpy(a->label + lat, parts[i], len);
    lat += len;
  }
  a->label[lat] = 0;
  return 1;
}

// The output, or node's failure raised once everything this call allocated has
// gone back. The message is built first, because what it names is one of the
// things about to be freed.
static ChildBuf child_answer(ChildRun r, const char *label, ChildArgs *args) {
  char msg[8192];
  int bad = child_message(msg, sizeof msg, &r, label, "spawnSync");
  child_args_free(args);
  free(r.err.data);
  if (!bad) return r.out;
  free(r.out.data);
  tsi_throw_message(msg);
}

static TsArray *child_bytes(ChildBuf *b) {
  TsArray *a = ts_array_new(1, b->len, NULL);
  if (b->len > 0) memcpy(a->data, b->data, (size_t)b->len);
  free(b->data);
  return a;
}

// The same output as text, decoded the way every other read here decodes one:
// bytes that are not UTF-8 are repaired with one U+FFFD per maximal invalid
// subpart rather than refused, which is what node answers for an encoding it
// was told to use.
static TsString *child_text(ChildBuf *b) {
  size_t n = (size_t)b->len;
  if (tsi_utf8_measure(b->data ? b->data : "", n) >= 0) {
    char *s = tsi_bump_k(n + 1, TS_K_STR_DATA);
    if (n) memcpy(s, b->data, n);
    s[n] = 0;
    free(b->data);
    return tsi_str_alloc(s, (int64_t)n);
  }
  size_t fixed_n = 0;
  int64_t u16 = 0;
  char *fixed = tsi_utf8_repair(b->data, n, &fixed_n, &u16);
  free(b->data);
  if (!fixed) return ts_str_new_lit("");
  return tsi_str_own(fixed, (int64_t)fixed_n, u16);
}

// `execSync(command)`, which node runs through a shell: the string is one
// command line and whatever the shell makes of it, which is why this one takes
// no argument vector and `execFileSync` does.
//
// What a failure names is the command line alone rather than the three parts
// joined, which is node's answer and is why the label is chosen here.
static ChildBuf child_shell(TsString *command, TsString *cwd, TsString *input) {
  const char *parts[] = {"/bin/sh", "-c", tsi_cstr(command)};
  ChildArgs a = {NULL, NULL, NULL};
  if (!child_args_build(&a, parts, 3)) {
    child_args_free(&a);
    trap("out of memory running a command");
  }
  ChildRun r = child_collect(a.argv, cwd, input);
  return child_answer(r, a.argv[2], &a);
}

TsArray *ts_exec_sync(TsString *command, TsString *cwd, TsString *input) {
  ChildBuf b = child_shell(command, cwd, input);
  return child_bytes(&b);
}

TsString *ts_exec_sync_text(TsString *command, TsString *cwd, TsString *input) {
  ChildBuf b = child_shell(command, cwd, input);
  return child_text(&b);
}

// `execFileSync(file, args)`, which is the same run with no shell between: the
// arguments are the arguments, so a path with a space in it needs no quoting
// and a value from outside the program cannot become a second command.
#define CHILD_MAX_ARGS 4096

static ChildBuf child_file(TsString *file, TsArray *args, TsString *cwd,
                           TsString *input) {
  int64_t n = args ? args->len : 0;
  if (n > CHILD_MAX_ARGS - 2) {
    tsi_throw_message("execFileSync takes at most 4094 arguments");
  }
  const char **parts = calloc((size_t)n + 1, sizeof *parts);
  if (!parts) trap("out of memory running a command");
  parts[0] = tsi_cstr(file);
  for (int64_t i = 0; i < n; i++) {
    TsString *a = NULL;
    memcpy(&a, args->data + i * args->elem_size, sizeof a);
    parts[i + 1] = tsi_cstr(a);
  }
  ChildArgs a = {NULL, NULL, NULL};
  int ok = child_args_build(&a, parts, n + 1);
  free(parts);
  if (!ok) {
    child_args_free(&a);
    trap("out of memory running a command");
  }
  ChildRun r = child_collect(a.argv, cwd, input);
  return child_answer(r, a.label, &a);
}

TsArray *ts_exec_file_sync(TsString *file, TsArray *args, TsString *cwd,
                           TsString *input) {
  ChildBuf b = child_file(file, args, cwd, input);
  return child_bytes(&b);
}

TsString *ts_exec_file_sync_text(TsString *file, TsArray *args, TsString *cwd,
                                 TsString *input) {
  ChildBuf b = child_file(file, args, cwd, input);
  return child_text(&b);
}

// ------------------------------------------------------------------- spawn
//
// node's `process_wrap`: a child and the one function its exit is handed to,
// which `lib/node/child_process.ts` builds `ChildProcess` over exactly as
// node's `internal/child_process.js` does. The streams are not here: each
// piped descriptor is a `stream_wrap` handle the library puts a `Socket` over.
//
// **`SIGCHLD` to a self-pipe, not `pidfd_open`.** `pidfd` is Linux 5.3 and
// Darwin wants `EVFILT_PROC`, which `tsi_poll_add` cannot express: `poll.h`
// abstracts descriptors and not processes. A handler that writes one byte is
// async-signal-safe and is one code path on both.
//
// **Only a registered pid is reaped.** `execSync` above does its own blocking
// `waitpid` on its own child, and a reaper that took every child there is would
// make that one fail with `ECHILD`.
typedef struct TsProcess {
  int32_t rc;
  int32_t kind;
  int32_t pid;
  int32_t reaped;
  // Whether a running child keeps the loop up, which `unref` turns off.
  int32_t refed;
  // `onexit(exitCode, signalCode)`, the signal's name or the empty string.
  void *onexit;
  // The piped descriptors' handles, each handed over once by `stdio`.
  int32_t nstdio;
  TsStreamWrap **stdio;
  // The live list, which the reaper walks and which keeps a running child
  // alive: node's loop waits for one with no listener at all.
  struct TsProcess *next;
} TsProcess;

static TsProcess *child_live;

static void child_watch_sync(void);

void ts_process_dup(void *p) {
  TsProcess *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc <= 0 || (c->kind & TS_KIND_MASK) != TS_OBJ_CHILD)
    rc_fail("dup of a process handle already freed", c);
#endif
  c->rc++;
}

static void process_let_go(TsProcess *c) {
  void *f = c->onexit;
  c->onexit = NULL;
  if (f) ts_closure_drop(f);
  for (int32_t i = 0; i < c->nstdio; i++) {
    if (c->stdio[i]) ts_stream_wrap_drop(c->stdio[i]);
  }
  free(c->stdio);
  c->stdio = NULL;
  c->nstdio = 0;
}

void ts_process_drop(void *p) {
  TsProcess *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc <= 0 || (c->kind & TS_KIND_MASK) != TS_OBJ_CHILD)
    rc_fail("drop of a process handle already freed", c);
#endif
  if (--c->rc > 0) return;
  process_let_go(c);
  ts_free(c, (int64_t)sizeof(TsProcess));
}

TS_ELEM_OPS(ts_elem_process, void, ts_process_dup, ts_process_drop);

// The list's own reference, given back where the child can say nothing more.
static void child_forget(TsProcess *c) {
  for (TsProcess **at = &child_live; *at; at = &(*at)->next) {
    if (*at != c) continue;
    *at = c->next;
    c->next = NULL;
    child_watch_sync();
    ts_process_drop(c);
    return;
  }
}

// The name node reports for the signal that took a child, which is the `SIG*`
// spelling and not what `strsignal` answers: that one describes the signal
// ("Terminated") where node names it ("SIGTERM").
//
// A table over the macros rather than the numbers, because the numbers differ
// between Linux and Darwin and the names do not. `sigabbrev_np` would answer
// the same thing on glibc 2.32 and nowhere else.
static const char *tsi_signal_name(int sig) {
  switch (sig) {
#define TS_SIG(name) case name: return #name;
    TS_SIG(SIGHUP) TS_SIG(SIGINT) TS_SIG(SIGQUIT) TS_SIG(SIGILL)
    TS_SIG(SIGTRAP) TS_SIG(SIGABRT) TS_SIG(SIGFPE) TS_SIG(SIGKILL)
    TS_SIG(SIGBUS) TS_SIG(SIGSEGV) TS_SIG(SIGSYS) TS_SIG(SIGPIPE)
    TS_SIG(SIGALRM) TS_SIG(SIGTERM) TS_SIG(SIGURG) TS_SIG(SIGSTOP)
    TS_SIG(SIGTSTP) TS_SIG(SIGCONT) TS_SIG(SIGCHLD) TS_SIG(SIGTTIN)
    TS_SIG(SIGTTOU) TS_SIG(SIGXCPU) TS_SIG(SIGXFSZ) TS_SIG(SIGVTALRM)
    TS_SIG(SIGPROF) TS_SIG(SIGWINCH) TS_SIG(SIGUSR1) TS_SIG(SIGUSR2)
#ifdef SIGIO
    TS_SIG(SIGIO)
#endif
#ifdef SIGPWR
    TS_SIG(SIGPWR)
#endif
#ifdef SIGSTKFLT
    TS_SIG(SIGSTKFLT)
#endif
#undef TS_SIG
    default: return "SIGTERM";
  }
}

// The child has been reaped: `onexit` hears the code, or zero and the signal's
// name, which is what libuv hands node's.
static void child_exited(TsProcess *c, int status) {
  c->reaped = 1;
  int code = 0;
  int sig = 0;
  if (WIFSIGNALED(status)) sig = WTERMSIG(status);
  else if (WIFEXITED(status)) code = WEXITSTATUS(status);
  TsString *name = ts_str_new_lit(sig ? tsi_signal_name(sig) : "");
  // Held across the call: `onexit` closes the handle, which lets go of the
  // function while it is still running, and its captures with it.
  void *onexit = c->onexit;
  if (onexit) {
    ts_obj_dup(onexit);
    const TsClosureRef *f = onexit;
    ((void (*)(void *, double, void *, int64_t))f->code)(f->env, (double)code, name, 2);
    ts_closure_drop(onexit);
  }
  ts_str_drop(name);
  child_forget(c);
}

// The reaper: one self-pipe for the whole process, and one byte per `SIGCHLD`.
//
// Persistent, so `tag_dup` and `tag_drop` in `runtime/async.c` need no case
// for it: both answer nothing for a persistent object before they look at the
// kind. Only `deliver` routes to it.
typedef struct {
  int32_t rc;
  int32_t kind;
} ChildWait;

static ChildWait child_wait = {TS_RC_PERSISTENT, TS_OBJ_CHILD_WAIT};
static int child_signal_pipe[2] = {-1, -1};

// One byte and nothing else. This is a signal handler, so `write` is the whole
// of what may be called here, and `errno` is put back because the handler can
// land between a syscall and the read of its own.
static void child_on_sigchld(int sig) {
  (void)sig;
  int saved = errno;
  char one = 1;
  ssize_t ignored = write(child_signal_pipe[1], &one, 1);
  (void)ignored;
  errno = saved;
}

static void child_nonblock(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
  child_cloexec(fd);
}

// What the self-pipe is registered as: nothing, a registration that keeps the
// loop up, or one that only wakes it, which is every live child `unref`'d.
static int32_t child_watching;

static void child_poll_event(void *tag, int32_t what, int32_t err);

static void child_watch_sync(void) {
  int want = 0;
  for (TsProcess *c = child_live; c; c = c->next) {
    want = c->refed ? 2 : want ? want : 1;
    if (want == 2) break;
  }
  if (want == child_watching || child_signal_pipe[0] < 0) return;
  static const TsPollTagOps child_poll_ops = { NULL, NULL, child_poll_event };
  if (want) tsi_loop_register_tag(TS_OBJ_CHILD_WAIT, &child_poll_ops);
  int fd = child_signal_pipe[0];
  if (child_watching == 2) tsi_loop_watch(fd, TS_POLL_READ, 0, &child_wait);
  if (child_watching == 1) tsi_loop_watch_weak(fd, TS_POLL_READ, 0, &child_wait);
  if (want == 2) tsi_loop_watch(fd, 0, TS_POLL_READ, &child_wait);
  if (want == 1) tsi_loop_watch_weak(fd, 0, TS_POLL_READ, &child_wait);
  child_watching = want;
}

// Set up once, on the first `spawn`. A program that never spawns installs no
// handler and opens no descriptor.
static int child_watch_ready(void) {
  if (child_signal_pipe[0] >= 0) return 1;
  if (pipe(child_signal_pipe) != 0) return 0;
  child_nonblock(child_signal_pipe[0]);
  child_nonblock(child_signal_pipe[1]);
  struct sigaction sa;
  memset(&sa, 0, sizeof sa);
  sa.sa_handler = child_on_sigchld;
  sigemptyset(&sa.sa_mask);
  // Restarted rather than interrupted, so a `read` elsewhere in this runtime
  // does not have to grow an `EINTR` loop it did not need before.
  sa.sa_flags = SA_RESTART | SA_NOCLDSTOP;
  sigaction(SIGCHLD, &sa, NULL);
  return 1;
}

// A byte arrived, so at least one child has changed state. Which one it was is
// not in the byte, so every registered pid is asked; a pid nobody registered is
// left alone, which is what keeps `execSync`'s own blocking wait working.
//
// The walk starts again after every exit, because `onexit` runs a program's
// code and that may spawn, close or let go of any child on the list.
static void child_poll_event(void *tag, int32_t what, int32_t err) {
  (void)err;
  tsi_child_reap(tag, what);
}

void tsi_child_reap(void *tag, int32_t what) {
  (void)tag;
  (void)what;
  char drain[64];
  while (read(child_signal_pipe[0], drain, sizeof drain) > 0) {
  }
  for (;;) {
    TsProcess *hit = NULL;
    int status = 0;
    for (TsProcess *c = child_live; c; c = c->next) {
      if (!c->reaped && waitpid((pid_t)c->pid, &status, WNOHANG) == (pid_t)c->pid) {
        hit = c;
        break;
      }
    }
    if (!hit) return;
    ts_process_dup(hit);
    child_exited(hit, status);
    ts_process_drop(hit);
  }
}

// `new Process()` with its `onexit` set, which is the one function a child's
// end is ever handed to.
TsProcess *ts_process_new(void *onexit) {
  TsProcess *c = ts_alloc((int64_t)sizeof(TsProcess));
  memset(c, 0, sizeof *c);
  c->rc = 1;
  c->kind = TS_OBJ_CHILD;
  c->pid = 0;
  c->refed = 1;
  ts_obj_dup(onexit);
  c->onexit = onexit;
  return c;
}

// Where `stdio` sends descriptor `i`: a pipe this side keeps the other end of,
// nowhere, or a descriptor of this process's own.
#define STDIO_PIPE (-1)
#define STDIO_IGNORE (-2)

static char **child_strings(TsArray *list) {
  char **out = calloc((size_t)list->len + 1, sizeof *out);
  if (!out) return NULL;
  for (int64_t i = 0; i < list->len; i++) {
    TsString *s = NULL;
    memcpy(&s, list->data + i * list->elem_size, sizeof s);
    out[i] = strdup(tsi_cstr(s));
    if (!out[i]) {
      for (int64_t j = 0; j < i; j++) free(out[j]);
      free(out);
      return NULL;
    }
  }
  return out;
}

static void child_strings_free(char **v) {
  if (!v) return;
  for (char **p = v; *p; p++) free(*p);
  free(v);
}

// The file a name without a slash runs, searched for the way libuv does it for
// node: along the `PATH` of the environment the child gets, or the default
// one, taking the first entry that spawns, passing over one that does not
// exist and remembering one that is not executable.
//
// libuv tries `posix_spawn` on every entry in turn, and a failed spawn is a
// process image the kernel set up and threw away: with 66 entries ahead of
// `/usr/bin`, starting `true` cost 2.2 ms. So an entry with nothing at it is
// passed over on a `stat` here, and only one where there is a file costs a
// spawn, which keeps libuv's answer for every name.
static int child_spawn_resolved(pid_t *pid, const char *file, const posix_spawn_file_actions_t *fa,
                                const posix_spawnattr_t *attr, char *const argv[], char *const envp[]) {
  if (strchr(file, '/')) {
    int err;
    do err = posix_spawn(pid, file, fa, attr, argv, envp);
    while (err == EINTR);
    return err;
  }
  const char *path = NULL;
  for (char *const *e = envp; *e; e++) {
    if (strncmp(*e, "PATH=", 5) == 0) {
      path = *e + 5;
      break;
    }
  }
  if (!path) path = _PATH_DEFPATH;
  size_t k = strnlen(file, NAME_MAX + 1);
  if (k > NAME_MAX) return ENAMETOOLONG;
  int seen_eacces = 0;
  for (const char *p = path;;) {
    const char *z = strchr(p, ':');
    if (!z) z = p + strlen(p);
    char b[PATH_MAX + NAME_MAX + 2];
    size_t dir = (size_t)(z - p);
    if (dir < PATH_MAX) {
      memcpy(b, p, dir);
      b[dir] = '/';
      memcpy(b + dir + (dir > 0), file, k + 1);
      struct stat st;
      if (stat(b, &st) == 0) {
        int err;
        do err = posix_spawn(pid, b, fa, attr, argv, envp);
        while (err == EINTR);
        if (err == 0) return 0;
        if (err == EACCES) seen_eacces = 1;
        else if (err != ENOENT && err != ENOTDIR) return err;
      } else if (errno == EACCES) {
        seen_eacces = 1;
      }
    }
    if (!*z) break;
    p = z + 1;
  }
  return seen_eacces ? EACCES : ENOENT;
}

// `spawn(options)`: zero, or the negative errno node's `spawn` answers.
//
// `args` carries `argv0` first, as node's `options.args` does, so the file
// searched for and the name the child sees can differ. `cwd` is empty for this
// process's own, and `env` is used only where `has_env` is set, the parent's
// environment being what an absent one means.
//
// A child's input is a socketpair and its outputs are pipes. A `write` into a
// pipe whose reader has gone raises `SIGPIPE`, which would kill this process
// where node's ignores it; a socket takes `MSG_NOSIGNAL` and answers `EPIPE`
// instead. Its outputs are pipes because a pipe holds 64 KB where a Darwin
// socketpair holds 8, and a child writing more than that waits on every turn.
double ts_process_spawn(TsProcess *c, TsString *file, TsArray *args, TsString *cwd, TsArray *env,
                        int32_t has_env, TsArray *stdio, int32_t detached) {
  if (c->pid || c->reaped) return -EINVAL;
  if (!child_watch_ready()) return -errno;
  int32_t n = (int32_t)stdio->len;
  int (*ends)[2] = calloc((size_t)(n ? n : 1), sizeof *ends);
  char **argv = child_strings(args);
  char **envp = has_env ? child_strings(env) : NULL;
  if (!ends || !argv || (has_env && !envp)) {
    free(ends);
    child_strings_free(argv);
    child_strings_free(envp);
    return -ENOMEM;
  }
  int why = 0;
  for (int32_t i = 0; i < n; i++) {
    ends[i][0] = ends[i][1] = -1;
    double route = 0;
    memcpy(&route, stdio->data + i * stdio->elem_size, sizeof route);
    if (why || (int)route != STDIO_PIPE) continue;
    // `[0]` is this side's end and `[1]` the child's.
    if (i == 1 || i == 2) {
      int p[2];
      if (pipe(p) != 0) why = errno;
      else {
        ends[i][0] = p[0];
        ends[i][1] = p[1];
      }
    } else if (socketpair(AF_UNIX, SOCK_STREAM, 0, ends[i]) != 0) {
      why = errno;
    } else {
      // Darwin's socketpair holds 8 KB a side, which makes a 64 KB write
      // eight trips through the loop: libuv sizes each end of the ones it
      // makes to 64 KB for that reason, and so does this.
      int size = 64 * 1024;
      for (int k = 0; k < 2; k++) {
        setsockopt(ends[i][k], SOL_SOCKET, SO_RCVBUF, &size, sizeof size);
        setsockopt(ends[i][k], SOL_SOCKET, SO_SNDBUF, &size, sizeof size);
      }
    }
    if (ends[i][0] >= 0) child_cloexec(ends[i][0]);
  }
  pid_t pid = -1;
  if (!why) {
    posix_spawn_file_actions_t fa;
    posix_spawnattr_t attr;
    why = posix_spawn_file_actions_init(&fa);
    if (!why) why = posix_spawnattr_init(&attr);
    if (!why) {
      short flags = 0;
#ifdef POSIX_SPAWN_SETSID
      if (detached) flags |= POSIX_SPAWN_SETSID;
#else
      (void)detached;
#endif
      // A child starts with every signal at its default, whatever this process
      // ignores or catches: `SIGCHLD`'s handler here is not the child's.
      sigset_t all;
      sigemptyset(&all);
      posix_spawnattr_setsigmask(&attr, &all);
      sigset_t defaults;
      sigfillset(&defaults);
      sigdelset(&defaults, SIGKILL);
      sigdelset(&defaults, SIGSTOP);
      posix_spawnattr_setsigdefault(&attr, &defaults);
      flags |= POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF;
#ifdef POSIX_SPAWN_CLOEXEC_DEFAULT
      // Only the descriptors `stdio` names reach the child, every other one
      // closing as the child starts, which is libuv's flag on Darwin.
      flags |= POSIX_SPAWN_CLOEXEC_DEFAULT;
#endif
      posix_spawnattr_setflags(&attr, flags);
      for (int32_t i = 0; i < n; i++) {
        double route = 0;
        memcpy(&route, stdio->data + i * stdio->elem_size, sizeof route);
        int r = (int)route;
        if (r == STDIO_PIPE) {
          posix_spawn_file_actions_adddup2(&fa, ends[i][1], i);
        } else if (r == STDIO_IGNORE) {
          posix_spawn_file_actions_addopen(&fa, i, "/dev/null", i == 0 ? O_RDONLY : O_RDWR, 0);
        } else if (r != i) {
          posix_spawn_file_actions_adddup2(&fa, r, i);
        } else {
          // This process's own descriptor in the same place, kept open
          // across the start whatever its close-on-exec says.
#ifdef POSIX_SPAWN_CLOEXEC_DEFAULT
          posix_spawn_file_actions_addinherit_np(&fa, i);
#else
          if (i > 2) posix_spawn_file_actions_adddup2(&fa, i, i);
#endif
        }
      }
      if (cwd && cwd->len) spawn_chdir(&fa, tsi_cstr(cwd));
      why = child_spawn_resolved(&pid, tsi_cstr(file), &fa, &attr, argv, envp ? envp : environ);
      posix_spawnattr_destroy(&attr);
      posix_spawn_file_actions_destroy(&fa);
    }
  }
  // The ends the child owns, closed here whichever way it went: closing them
  // is what makes the reads on this side see an end at all.
  for (int32_t i = 0; i < n; i++) {
    if (ends[i][1] >= 0) close(ends[i][1]);
  }
  child_strings_free(argv);
  child_strings_free(envp);
  if (why) {
    for (int32_t i = 0; i < n; i++) {
      if (ends[i][0] >= 0) close(ends[i][0]);
    }
    free(ends);
    return -why;
  }
  c->pid = (int32_t)pid;
  c->nstdio = n;
  c->stdio = calloc((size_t)(n ? n : 1), sizeof *c->stdio);
  for (int32_t i = 0; i < n; i++) {
    if (ends[i][0] >= 0) c->stdio[i] = tsi_stream_wrap_new(ends[i][0]);
  }
  free(ends);
  // The list's own reference, which is what keeps a running child alive.
  ts_process_dup(c);
  c->next = child_live;
  child_live = c;
  child_watch_sync();
  return 0;
}

// The handle over piped descriptor `i`, handed over once.
TsStreamWrap *ts_process_stdio(TsProcess *c, double i) {
  int32_t at = (int32_t)i;
  if (at < 0 || at >= c->nstdio || !c->stdio[at]) {
    tsi_throw_named("TypeError", "this descriptor of the child is not a pipe, or was taken");
  }
  TsStreamWrap *h = c->stdio[at];
  c->stdio[at] = NULL;
  return h;
}

double ts_process_pid(TsProcess *c) { return (double)c->pid; }

// `kill(signal)`: zero, or the negative errno. A child already reaped is
// `ESRCH`, which node's `kill` answers `false` for rather than raising.
double ts_process_kill(TsProcess *c, double sig) {
  if (c->reaped || c->pid <= 0) return -ESRCH;
  if (kill((pid_t)c->pid, (int)sig) != 0) return -errno;
  return 0;
}

// The signal a `kill` names, by name or by number, as `process.kill` takes it.
int tsi_signal_arg(void *sig);
double ts_process_signal(void *sig) { return (double)tsi_signal_arg(sig); }

// `close`: `onexit` goes, and a child still running is no longer waited for.
void ts_process_close(TsProcess *c) {
  void *f = c->onexit;
  c->onexit = NULL;
  if (f) ts_closure_drop(f);
  if (c->next || child_live == c) child_forget(c);
}

void ts_process_ref(TsProcess *c) {
  c->refed = 1;
  child_watch_sync();
}

void ts_process_unref(TsProcess *c) {
  c->refed = 0;
  child_watch_sync();
}

// ------------------------------------------------------------ `spawnSync`
//
// The same run answering everything about it rather than raising: node hands
// back the status, the signal, the outputs and the pid, and an `error` in front
// of them only where the child could not be started. That key is what the
// presence word is for, so a run that started lists six keys and one that did
// not lists seven, which is what `Object.keys` answers in node.
//
// Two records because the outputs are strings under an encoding and `Buffer`s
// without one. Their layouts are the same pointers in the same places: the run
// fills one `SpawnRun`, and each entry point copies it into its own record.
#define SPAWN_SYNC_FIELDS \
  void *error;            \
  TsArray *output;        \
  double pid;             \
  TsString *signal;       \
  double status;          \
  void *stderr_;          \
  void *stdout_;          \
  int32_t present;

typedef struct { SPAWN_SYNC_FIELDS } SpawnRun;
typedef struct { SPAWN_SYNC_FIELDS } TsRecSpawnSyncText;
typedef struct { SPAWN_SYNC_FIELDS } TsRecSpawnSyncBytes;

#define SPAWN_SYNC_RECORD(T, run)              \
  do {                                         \
    const SpawnRun got = (run);                \
    T *rec = ts_alloc((int64_t)sizeof *rec);   \
    rec->error = got.error;                    \
    rec->output = got.output;                  \
    rec->pid = got.pid;                        \
    rec->signal = got.signal;                  \
    rec->status = got.status;                  \
    rec->stderr_ = got.stderr_;                \
    rec->stdout_ = got.stdout_;                \
    rec->present = got.present;                \
    return rec;                                \
  } while (0)

// In the layout's own order, which is alphabetical.
#define SPAWN_HAS_ERROR 1
#define SPAWN_HAS_OUTPUT 2
#define SPAWN_HAS_PID 4
#define SPAWN_HAS_SIGNAL 8
#define SPAWN_HAS_STATUS 16
#define SPAWN_HAS_STDERR 32
#define SPAWN_HAS_STDOUT 64

static void *spawn_output(ChildBuf *b, int routed, int text) {
  if (routed != CHILD_PIPE) {
    free(b->data);
    return tsi_null;
  }
  return text ? (void *)child_text(b) : (void *)child_bytes(b);
}

static SpawnRun spawn_sync(TsString *file, TsArray *args,
                           TsString *cwd, TsString *input,
                           int32_t stdio, int text,
                           const TsElemOps *ops,
                           const TsElemOps *item_ops) {
  (void)ops;
  int64_t n = args ? args->len : 0;
  if (n > CHILD_MAX_ARGS - 2) {
    tsi_throw_message("spawnSync takes at most 4094 arguments");
  }
  const char **parts = calloc((size_t)n + 1, sizeof *parts);
  if (!parts) trap("out of memory running a command");
  parts[0] = tsi_cstr(file);
  for (int64_t i = 0; i < n; i++) {
    TsString *s = NULL;
    memcpy(&s, args->data + i * args->elem_size, sizeof s);
    parts[i + 1] = tsi_cstr(s);
  }
  ChildArgs a = {NULL, NULL, NULL};
  int ok = child_args_build(&a, parts, n + 1);
  free(parts);
  if (!ok) {
    child_args_free(&a);
    trap("out of memory running a command");
  }
  const int routes[3] = {stdio & 3, (stdio >> 2) & 3, (stdio >> 4) & 3};
  ChildBuf out = {NULL, 0, 0};
  ChildBuf err = {NULL, 0, 0};
  int status = 0;
  pid_t pid = 0;
  const char *fed = input ? tsi_utf8(input) : NULL;
  int64_t fed_len = input ? input->len : 0;
  int why = child_run(a.argv, cwd && cwd->len ? tsi_cstr(cwd) : NULL, fed,
                      fed_len, &out, &err, &status, 0, routes, &pid);

  SpawnRun run;
  SpawnRun *r = &run;
  r->present = SPAWN_HAS_OUTPUT | SPAWN_HAS_PID | SPAWN_HAS_SIGNAL |
               SPAWN_HAS_STATUS | SPAWN_HAS_STDERR | SPAWN_HAS_STDOUT;
  r->error = NULL;
  r->status = tsi_opt_num_null();
  r->signal = tsi_null;
  if (why) {
    // Node's message names the file alone and the code, and leaves both
    // outputs `undefined` rather than `null`: there was no child to have any.
    const char *code;
    const char *what;
    tsi_uv_error(why, &code, &what);
    (void)what;
    char msg[4096];
    snprintf(msg, sizeof msg, "spawnSync %s %s", a.argv[0], code);
    child_args_free(&a);
    free(out.data);
    free(err.data);
    r->error = tsi_error_new(msg);
    r->present |= SPAWN_HAS_ERROR;
    r->output = tsi_null;
    r->pid = 0;
    r->stdout_ = NULL;
    r->stderr_ = NULL;
    return run;
  }
  child_args_free(&a);
  if (WIFEXITED(status)) {
    r->status = (double)WEXITSTATUS(status);
  } else if (WIFSIGNALED(status)) {
    r->signal = ts_str_new_lit(tsi_signal_name(WTERMSIG(status)));
  }
  r->pid = (double)pid;
  r->stdout_ = spawn_output(&out, routes[1], text);
  r->stderr_ = spawn_output(&err, routes[2], text);
  // `[stdin, stdout, stderr]`, whose first is always `null`: node keeps what
  // the parent wrote to the child nowhere. The two outputs are the same values
  // as the fields, so each is counted once more for its second holder.
  TsArray *list = ts_array_new(TS_PTR, 3, item_ops);
  void *items[3] = {tsi_null, r->stdout_, r->stderr_};
  if (item_ops && item_ops->dup) {
    item_ops->dup(items[1]);
    item_ops->dup(items[2]);
  }
  memcpy(list->data, items, sizeof items);
  r->output = list;
  return run;
}

TsRecSpawnSyncText *ts_spawn_sync_text(TsString *file, TsArray *args,
                                       TsString *cwd, TsString *input,
                                       int32_t stdio, const TsElemOps *ops,
                                       const TsElemOps *item_ops) {
  SPAWN_SYNC_RECORD(TsRecSpawnSyncText, spawn_sync(file, args, cwd, input, stdio, 1, ops, item_ops));
}

TsRecSpawnSyncBytes *ts_spawn_sync(TsString *file, TsArray *args,
                                   TsString *cwd, TsString *input,
                                   int32_t stdio, const TsElemOps *ops,
                                   const TsElemOps *item_ops) {
  SPAWN_SYNC_RECORD(TsRecSpawnSyncBytes, spawn_sync(file, args, cwd, input, stdio, 0, ops, item_ops));
}
