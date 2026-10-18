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
#include "nodestream.h"
#include "poll.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <errno.h>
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

// ------------------------------------------------------- the asynchronous two
//
// `exec` and `execFile`, which are the same run on a pool thread with the
// outcome handed to a callback rather than raised.
//
// Node's shape here differs from the synchronous one in three ways, each
// measured rather than assumed: the callback takes `(error, stdout, stderr)`
// and is given all three even where the command failed, the two outputs are
// strings by default where `execSync` answers a `Buffer`, and the standard
// error is captured without also being forwarded.
//
// The callback is called directly rather than through a reaction over a
// promise. A promise settles one way or the other and carries one value; this
// callback is handed the error *and* both outputs at once, which is not a
// shape a settled promise has.
typedef struct {
  TsWork w;
  ChildArgs args;
  // Copied, because the strings they came from belong to the loop thread and
  // the run happens on another.
  char *cwd;
  char *input;
  int64_t input_len;
  // The label a failure names, which for `exec` is the command line and for
  // `execFile` is the file and its arguments joined.
  char *label;
  ChildBuf out;
  ChildBuf err;
  int why;
  int failed;
  void *cb;
} ChildAsync;

static void child_async_run(TsWork *w) {
  ChildAsync *a = (ChildAsync *)w;
  int status = 0;
  a->why = child_run(a->args.argv, a->cwd, a->input, a->input_len, &a->out,
                     &a->err, &status, 0, NULL, NULL);
  a->failed = !a->why && (!WIFEXITED(status) || WEXITSTATUS(status) != 0);
}

// Three pointers, which is what the callback was compiled as. A shim rather
// than a cast, for the reason the element tables give: calling through a
// converted function pointer is undefined and is what a control-flow integrity
// check looks at.
static void call3(void *closure, void *a, void *b, void *c) {
  const TsClosureRef *f = closure;
  void (*call)(void *, void *, void *, void *, int64_t) =
      (void (*)(void *, void *, void *, void *, int64_t))f->code;
  call(f->env, a, b, c, 3);
}

static void child_async_done(TsWork *w) {
  ChildAsync *a = (ChildAsync *)w;
  char msg[8192];
  ChildRun r = {a->out, a->err, a->why, a->failed};
  void *err = NULL;
  if (child_message(msg, sizeof msg, &r, a->label, "spawn")) {
    err = tsi_error_new(msg);
  }
  // Both outputs reach the callback whichever way it went, which is node's
  // answer and is why they are built before the error is looked at.
  TsString *out = child_text(&a->out);
  TsString *bad = child_text(&a->err);
  call3(a->cb, err ? err : tsi_null, out, bad);
  ts_str_drop(out);
  ts_str_drop(bad);
  if (err && tsi_error_ops) tsi_error_ops->drop(err);
  ts_closure_drop(a->cb);
  child_args_free(&a->args);
  free(a->cwd);
  free(a->input);
  free(a->label);
  free(a);
}

// A copy of a string the pool thread may read, or NULL where there was none.
static char *child_copy(TsString *s, int64_t *len) {
  if (len) *len = 0;
  if (!s || !s->len) return NULL;
  const char *p = tsi_bytes(s);
  char *out = malloc((size_t)s->len + 1);
  if (!out) return NULL;
  memcpy(out, p, (size_t)s->len);
  out[s->len] = 0;
  if (len) *len = s->len;
  return out;
}

// The half both spellings share: everything copied off the loop thread, the
// work submitted, and the callback held until it runs.
static void child_async(const char *const *parts, int64_t n, const char *label,
                        TsString *cwd, TsString *input, void *cb) {
  ChildAsync *a = calloc(1, sizeof *a);
  if (!a) trap("out of memory running a command");
  if (!child_args_build(&a->args, parts, n)) {
    child_args_free(&a->args);
    free(a);
    trap("out of memory running a command");
  }
  a->label = strdup(label);
  a->cwd = child_copy(cwd, NULL);
  a->input = child_copy(input, &a->input_len);
  a->w.run = child_async_run;
  a->w.done = child_async_done;
  ts_obj_dup(cb);
  a->cb = cb;
  if (!tsi_loop_submit(&a->w)) {
    ts_closure_drop(a->cb);
    child_args_free(&a->args);
    free(a->cwd);
    free(a->input);
    free(a->label);
    free(a);
    tsi_throw_message("could not start a command");
  }
}

void ts_exec_async(TsString *command, TsString *cwd, TsString *input, void *cb) {
  const char *parts[] = {"/bin/sh", "-c", tsi_cstr(command)};
  child_async(parts, 3, parts[2], cwd, input, cb);
}

void ts_exec_file_async(TsString *file, TsArray *args, TsString *cwd,
                        TsString *input, void *cb) {
  int64_t n = args ? args->len : 0;
  if (n > CHILD_MAX_ARGS - 2) {
    tsi_throw_message("execFile takes at most 4094 arguments");
  }
  const char **parts = calloc((size_t)n + 1, sizeof *parts);
  if (!parts) trap("out of memory running a command");
  parts[0] = tsi_cstr(file);
  for (int64_t i = 0; i < n; i++) {
    TsString *s = NULL;
    memcpy(&s, args->data + i * args->elem_size, sizeof s);
    parts[i + 1] = tsi_cstr(s);
  }
  // The label is the same join `execFileSync` names, built by the same code:
  // `child_args_build` writes it, so this borrows one to read it and then
  // hands the parts to the asynchronous half.
  ChildArgs naming = {NULL, NULL, NULL};
  if (!child_args_build(&naming, parts, n + 1)) {
    child_args_free(&naming);
    free(parts);
    trap("out of memory running a command");
  }
  child_async(parts, n + 1, naming.label, cwd, input, cb);
  child_args_free(&naming);
  free(parts);
}

// ------------------------------------------------------------------- spawn
//
// A child whose output a program reads as it arrives and whose exit reaches it
// as an event, where the two above run one to completion and answer what it
// wrote.
//
// **`SIGCHLD` to a self-pipe, not `pidfd_open`.** `pidfd` is Linux 5.3 and
// Darwin wants `EVFILT_PROC`, which `tsi_poll_add` cannot express: `poll.h`
// abstracts descriptors and not processes. A handler that writes one byte is
// async-signal-safe and is one code path on both.
//
// **Only a registered pid is reaped.** `execSync` above does its own blocking
// `waitpid` on its own child, and a reaper that took every child there is would
// make that one fail with `ECHILD`.
typedef struct TsChildProcess {
  int32_t rc;
  int32_t kind;
  int32_t pid;
  // What `exit` and `close` carry. Node reports a code and a null signal, or a
  // null code and the signal's name, and never both.
  int32_t code;
  int32_t sig;
  int32_t reaped;
  int32_t killed;
  int32_t closed;
  // The `errno` where the child never started, kept apart from `code` because
  // node reports both: the message names it and `exitCode` is its negative.
  int32_t start_error;
  // What the failure names, which is the file as the call wrote it.
  char *label;
  // The arguments after it, which a failure to start carries as `spawnargs`.
  TsArray *spawnargs;
  // How many of the two output streams have yet to end. `close` waits for
  // them: a grandchild holding the write end open after the child has gone
  // makes `exit` and `close` two moments rather than one, which they are under
  // node.
  int32_t pending;
  TsReadable *out;
  TsReadable *err;
  TsNodeWritable *in;
  TsListener *on_spawn;
  TsListener *on_exit;
  TsListener *on_close;
  TsListener *on_error;
  // The live list, which the reaper walks and which keeps a running child
  // alive: node's loop waits for one with no listener at all.
  struct TsChildProcess *next;
} TsChildProcess;

static TsChildProcess *child_live;

// Whether the loop should be watching for a child to finish, which is a
// question `child_forget` asks before `child_watch_sync` is written.
static void child_watch_sync(void);

void ts_child_dup(void *p) {
  TsChildProcess *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("dup of a ChildProcess whose count is already negative", c);
  if (c->kind != TS_OBJ_CHILD)
    rc_fail("dup of a ChildProcess with a corrupt kind, probably already freed", c);
#endif
  c->rc++;
}

// The listeners, released at the terminal state rather than when the count
// falls, for the reason `readable_release` in `nodestream.c` gives: a listener
// that captured the child it is on is a cycle nothing here collects, and
// `close` is the point after which nothing more can be emitted.
static void child_release(TsChildProcess *c) {
  tsi_listeners_free(&c->on_spawn);
  tsi_listeners_free(&c->on_exit);
  tsi_listeners_free(&c->on_close);
  tsi_listeners_free(&c->on_error);
}

void ts_child_drop(void *p) {
  TsChildProcess *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("drop of a ChildProcess whose count is already negative", c);
  if (c->kind != TS_OBJ_CHILD)
    rc_fail("drop of a ChildProcess with a corrupt kind, probably already freed", c);
#endif
  if (--c->rc > 0) return;
  child_release(c);
  free(c->label);
  if (c->spawnargs) ts_array_drop(c->spawnargs);
  if (c->out) ts_readable_drop(c->out);
  if (c->err) ts_readable_drop(c->err);
  if (c->in) ts_node_writable_drop(c->in);
  ts_free(c, (int64_t)sizeof(TsChildProcess));
}

TS_ELEM_OPS(ts_elem_child, void, ts_child_dup, ts_child_drop);

// The list's own reference, given back where the child can say nothing more.
// That is what stops a program exiting while a child is still running and what
// lets it exit once one has finished.
static void child_forget(TsChildProcess *c) {
  for (TsChildProcess **at = &child_live; *at; at = &(*at)->next) {
    if (*at != c) continue;
    *at = c->next;
    c->next = NULL;
    ts_child_drop(c);
    child_watch_sync();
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

// `close`, which node emits where the child has been reaped **and** both of
// its output streams have ended, whichever is later.
static void child_maybe_close(TsChildProcess *c) {
  if (c->closed || !c->reaped || c->pending > 0) return;
  c->closed = 1;
  double code = c->sig ? tsi_opt_num_null() : (double)c->code;
  void *sig = c->sig ? (void *)ts_str_new_lit(tsi_signal_name(c->sig)) : tsi_null;
  tsi_emit_close(&c->on_close, code, sig);
  if (c->sig && sig) ts_str_drop(sig);
  child_release(c);
  child_forget(c);
}

// One of the two output streams reaching its end.
static void child_stream_ended(void *ctx) {
  TsChildProcess *c = ctx;
  if (c->pending > 0) c->pending--;
  child_maybe_close(c);
}

// The child has been reaped. `exit` carries the code and the signal the way
// node does: a number and a null, or a null and the signal's name.
static void child_exited(TsChildProcess *c, int status) {
  if (c->reaped) return;
  c->reaped = 1;
  if (WIFSIGNALED(status)) {
    c->sig = WTERMSIG(status);
    c->code = 0;
  } else {
    c->code = WIFEXITED(status) ? WEXITSTATUS(status) : 0;
    c->sig = 0;
  }
  double code = c->sig ? tsi_opt_num_null() : (double)c->code;
  void *sig = c->sig ? (void *)ts_str_new_lit(tsi_signal_name(c->sig)) : tsi_null;
  tsi_emit_close(&c->on_exit, code, sig);
  if (c->sig && sig) ts_str_drop(sig);
  child_maybe_close(c);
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
  fl = fcntl(fd, F_GETFD, 0);
  if (fl >= 0) fcntl(fd, F_SETFD, fl | FD_CLOEXEC);
}

static int32_t child_watching;

// Watched only while a child is live. A registration is work the loop waits
// on, so one held for the life of the process is a program that never exits;
// the handler stays installed either way, which costs a program that spawned
// once nothing.
static void child_watch_sync(void) {
  int want = child_live ? TS_POLL_READ : 0;
  int was = child_watching ? TS_POLL_READ : 0;
  if (want == was || child_signal_pipe[0] < 0) return;
  if (!tsi_loop_watch(child_signal_pipe[0], was, want, &child_wait)) return;
  child_watching = want ? 1 : 0;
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
void tsi_child_reap(void *tag, int32_t what) {
  (void)tag;
  (void)what;
  char drain[64];
  while (read(child_signal_pipe[0], drain, sizeof drain) > 0) {
  }
  // Over a copy of the list, because emitting `exit` runs a program's listener
  // and that listener may spawn, kill or let go of anything.
  for (TsChildProcess *c = child_live; c;) {
    TsChildProcess *next = c->next;
    if (!c->reaped) {
      int status = 0;
      pid_t got = waitpid((pid_t)c->pid, &status, WNOHANG);
      if (got == (pid_t)c->pid) {
        ts_child_dup(c);
        child_exited(c, status);
        ts_child_drop(c);
      }
    }
    c = next;
  }
}

#define TS_CHILD_ON(fn, slot)                                                 \
  void fn(TsChildProcess *c, void *cb, double mode, const TsElemOps *ops) {    \
    (void)ops;                                                                 \
    tsi_listen(&c->slot, cb, (int32_t)mode);                                   \
  }

TS_CHILD_ON(ts_child_on_spawn, on_spawn)
TS_CHILD_ON(ts_child_on_exit, on_exit)
TS_CHILD_ON(ts_child_on_close, on_close)
TS_CHILD_ON(ts_child_on_error, on_error)

// node answers `null` for a stream `stdio` sent elsewhere, which the type
// this answers at has no room for, so asking for one stops by name.
static void child_unpiped(const void *stream, const char *name) {
  if (stream) return;
  char message[160];
  snprintf(message, sizeof message,
           "this child's %s is not piped, its `stdio` option having sent it elsewhere, "
           "and node's null for it is not built",
           name);
  tsi_throw_named("TypeError", message);
}

TsReadable *ts_child_stdout(TsChildProcess *c) {
  child_unpiped(c->out, "stdout");
  ts_readable_dup(c->out);
  return c->out;
}

TsReadable *ts_child_stderr(TsChildProcess *c) {
  child_unpiped(c->err, "stderr");
  ts_readable_dup(c->err);
  return c->err;
}

TsNodeWritable *ts_child_stdin(TsChildProcess *c) {
  child_unpiped(c->in, "stdin");
  ts_node_writable_dup(c->in);
  return c->in;
}

double ts_child_pid(TsChildProcess *c) { return (double)c->pid; }
int32_t ts_child_killed(TsChildProcess *c) { return c->killed; }

// `null` until it has exited, and null for one a signal took: node reports a
// code or a signal and never both.
double ts_child_exit_code(TsChildProcess *c) {
  if (!c->reaped || c->sig) return tsi_opt_num_null();
  return (double)c->code;
}

TsString *ts_child_signal_code(TsChildProcess *c) {
  if (!c->reaped || !c->sig) return tsi_null;
  return ts_str_new_lit(tsi_signal_name(c->sig));
}

// `kill([signal])`, whose default is `SIGTERM` and whose answer is whether the
// signal was delivered. A child already reaped is `false` rather than an
// error, which is node's answer.
int tsi_signal_arg(void *sig);

int32_t ts_child_kill(TsChildProcess *c, void *sig) {
  int which = tsi_signal_arg(sig);
  if (c->reaped || c->pid <= 0) return 0;
  if (kill((pid_t)c->pid, which) != 0) return 0;
  c->killed = 1;
  return 1;
}

// The one this half exists for. The spawn is `child_run`'s, split in two: the
// same descriptors and the same `posix_spawnp`, with the draining replaced by
// three streams the loop drives.
static void child_failed_to_start(void *ctx) {
  TsChildProcess *c = ctx;
  char msg[4300];
  const char *code;
  const char *text;
  tsi_uv_error(c->start_error, &code, &text);
  (void)text;
  snprintf(msg, sizeof msg, "spawn %s %s", c->label ? c->label : "", code);
  char syscall[4200];
  snprintf(syscall, sizeof syscall, "spawn %s", c->label ? c->label : "");
  const TsSysCall call = {.syscall = syscall, .path = c->label ? c->label : "", .args = c->spawnargs};
  void *err = tsi_system_error(msg, c->start_error, &call);
  tsi_emit1(&c->on_error, err);
  if (err && tsi_error_ops) tsi_error_ops->drop(err);
  // Node fires `close` with the negative errno, never fires `exit` at all, and
  // leaves that same number in `exitCode`.
  c->closed = 1;
  tsi_emit_close(&c->on_close, (double)c->code, tsi_null);
  child_release(c);
  child_forget(c);
}

static void child_started(void *ctx) {
  TsChildProcess *c = ctx;
  tsi_emit0(&c->on_spawn);
}

static void child_deferred_drop(void *ctx) { ts_child_drop(ctx); }

// Where `spawn`'s `stdio` sends one of the child's three descriptors: a pipe
// this side reads or writes, this process's own descriptor, or nowhere.

// What a `spawn` call's options say about the child. A null `cwd` is this
// process's directory and a null `envp` its environment.
typedef struct {
  const char *cwd;
  char *const *envp;
  int stdio[3];
} ChildOptions;

static TsChildProcess *child_spawn(const char *const *parts, int64_t n, const ChildOptions *o) {
  static const ChildOptions plain = {NULL, NULL, {CHILD_PIPE, CHILD_PIPE, CHILD_PIPE}};
  if (!o) o = &plain;
  TsChildProcess *c = ts_alloc((int64_t)sizeof(TsChildProcess));
  memset(c, 0, sizeof *c);
  c->rc = 1;
  c->kind = TS_OBJ_CHILD;
  c->pid = -1;
  c->label = n > 0 ? strdup(parts[0]) : NULL;

  ChildArgs args = {NULL, NULL, NULL};
  int in[2] = {-1, -1};
  int out[2] = {-1, -1};
  int err[2] = {-1, -1};
  int why = 0;
  if (!child_args_build(&args, parts, n) || !child_watch_ready()) {
    why = ENOMEM;
  } else if (o->stdio[0] == CHILD_PIPE && socketpair(AF_UNIX, SOCK_STREAM, 0, in) != 0) {
    why = errno;
  } else if (o->stdio[1] == CHILD_PIPE && pipe(out) != 0) {
    why = errno;
  } else if (o->stdio[2] == CHILD_PIPE && pipe(err) != 0) {
    why = errno;
  } else {
    posix_spawn_file_actions_t fa;
    why = posix_spawn_file_actions_init(&fa);
    if (!why) {
      child_route(&fa, 0, in, 1, o->stdio[0]);
      child_route(&fa, 1, out, 1, o->stdio[1]);
      child_route(&fa, 2, err, 1, o->stdio[2]);
      if (o->cwd) spawn_chdir(&fa, o->cwd);
      pid_t pid = -1;
      why = posix_spawnp(&pid, args.argv[0], &fa, NULL, args.argv, o->envp ? o->envp : environ);
      posix_spawn_file_actions_destroy(&fa);
      if (!why) c->pid = (int32_t)pid;
    }
  }
  // The ends the child owns, closed here whichever way it went: closing them
  // is what makes the reads below see an end at all.
  if (in[1] >= 0) close(in[1]);
  if (out[1] >= 0) close(out[1]);
  if (err[1] >= 0) close(err[1]);
  child_args_free(&args);

  if (why) {
    if (in[0] >= 0) close(in[0]);
    if (out[0] >= 0) close(out[0]);
    if (err[0] >= 0) close(err[0]);
    c->start_error = why;
    const int64_t given = n > 0 ? n - 1 : 0;
    c->spawnargs = ts_array_new((int64_t)sizeof(TsString *), given, &ts_elem_str);
    for (int64_t i = 0; i < given; i++) {
      TsString *part = ts_str_new_lit(parts[i + 1]);
      memcpy(c->spawnargs->data + i * (int64_t)sizeof part, &part, sizeof part);
    }
    c->code = -why;
    c->sig = 0;
    // Reaped in the sense that asks: nothing is coming, so `exitCode` answers
    // rather than staying null, which is node's answer for one that never ran.
    c->reaped = 1;
    // Reported a turn later, so the listeners a program registers after the
    // call are the ones that hear it. The read half does the same.
    ts_child_dup(c);
    tsi_defer(child_failed_to_start, c, child_deferred_drop);
    return c;
  }

  // `close` waits on the outputs this side reads, which are the piped ones.
  c->pending = (out[0] >= 0) + (err[0] >= 0);
  c->out = out[0] >= 0 ? tsi_readable_over_pipe(out[0], child_stream_ended, c) : NULL;
  c->err = err[0] >= 0 ? tsi_readable_over_pipe(err[0], child_stream_ended, c) : NULL;
  c->in = in[0] >= 0 ? tsi_writable_over_fd(in[0]) : NULL;
  // The list's own reference, which is what keeps a running child alive: node's
  // loop waits for one with no listener at all.
  ts_child_dup(c);
  c->next = child_live;
  child_live = c;
  child_watch_sync();
  ts_child_dup(c);
  tsi_defer(child_started, c, child_deferred_drop);
  return c;
}

TsChildProcess *ts_spawn_child(TsString *file, TsArray *args) {
  int64_t n = args ? args->len : 0;
  if (n > CHILD_MAX_ARGS - 2) {
    tsi_throw_message("spawn takes at most 4094 arguments");
  }
  const char **parts = calloc((size_t)n + 1, sizeof *parts);
  if (!parts) trap("out of memory starting a process");
  parts[0] = tsi_cstr(file);
  for (int64_t i = 0; i < n; i++) {
    TsString *s = NULL;
    memcpy(&s, args->data + i * args->elem_size, sizeof s);
    parts[i + 1] = tsi_cstr(s);
  }
  TsChildProcess *c = child_spawn(parts, n + 1, NULL);
  free(parts);
  return c;
}

// The environment a record gives a child: `key=value` for each entry, and
// none for one holding `undefined`, as node leaves those out.
static char **child_env(TsMap *env) {
  TsArray *keys = ts_record_keys(env);
  char **envp = calloc((size_t)keys->len + 1, sizeof *envp);
  if (!envp) trap("out of memory starting a process");
  int64_t at = 0;
  for (int64_t i = 0; i < keys->len; i++) {
    TsString *key = NULL;
    memcpy(&key, keys->data + i * keys->elem_size, sizeof key);
    uint64_t *slot = ts_map_slot_str(env, key);
    TsString *value = NULL;
    if (slot) memcpy(&value, slot, sizeof value);
    if (!value || (void *)value == tsi_null) continue;
    const char *k = tsi_cstr(key);
    const char *v = tsi_cstr(value);
    size_t length = strlen(k) + strlen(v) + 2;
    envp[at] = malloc(length);
    if (!envp[at]) trap("out of memory starting a process");
    snprintf(envp[at], length, "%s=%s", k, v);
    at++;
  }
  ts_array_drop(keys);
  return envp;
}

// `spawn` with its options: a directory to start in, an environment to start
// with, and where each of the three descriptors goes, two bits apiece in
// `stdio`, the first descriptor lowest.
TsChildProcess *ts_spawn_child_with(TsString *file, TsArray *args, TsString *cwd, TsMap *env, int32_t stdio) {
  int64_t n = args ? args->len : 0;
  if (n > CHILD_MAX_ARGS - 2) {
    tsi_throw_message("spawn takes at most 4094 arguments");
  }
  const char **parts = calloc((size_t)n + 1, sizeof *parts);
  if (!parts) trap("out of memory starting a process");
  parts[0] = tsi_cstr(file);
  for (int64_t i = 0; i < n; i++) {
    TsString *s = NULL;
    memcpy(&s, args->data + i * args->elem_size, sizeof s);
    parts[i + 1] = tsi_cstr(s);
  }
  char **envp = env ? child_env(env) : NULL;
  const ChildOptions o = {
      .cwd = cwd ? tsi_cstr(cwd) : NULL,
      .envp = envp,
      .stdio = {stdio & 3, (stdio >> 2) & 3, (stdio >> 4) & 3},
  };
  TsChildProcess *c = child_spawn(parts, n + 1, &o);
  if (envp) {
    for (char **e = envp; *e; e++) free(*e);
    free(envp);
  }
  free(parts);
  return c;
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
