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
#include "collections.h"
#include "except.h"
#include "fs.h"
#include "rt.h"
#include "text.h"

#include <errno.h>
#include <poll.h>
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

// The whole run: start the child, feed it, drain it, and wait for it. Answers
// zero where the child ran and an `errno` where it could not be started, which
// is the difference between a command that failed and one that is not there.
static int child_run(char *const argv[], const char *cwd, const char *input,
                     int64_t input_len, ChildBuf *out, ChildBuf *err,
                     int *wait_status) {
  int inpair[2] = {-1, -1};
  int outpipe[2] = {-1, -1};
  int errpipe[2] = {-1, -1};
  int why = 0;
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, inpair) != 0) return errno;
  if (pipe(outpipe) != 0) {
    why = errno;
    goto closing;
  }
  if (pipe(errpipe) != 0) {
    why = errno;
    goto closing;
  }

  posix_spawn_file_actions_t fa;
  if ((why = posix_spawn_file_actions_init(&fa)) != 0) goto closing;
  posix_spawn_file_actions_adddup2(&fa, inpair[1], 0);
  posix_spawn_file_actions_adddup2(&fa, outpipe[1], 1);
  posix_spawn_file_actions_adddup2(&fa, errpipe[1], 2);
  posix_spawn_file_actions_addclose(&fa, inpair[0]);
  posix_spawn_file_actions_addclose(&fa, outpipe[0]);
  posix_spawn_file_actions_addclose(&fa, errpipe[0]);
  if (cwd) posix_spawn_file_actions_addchdir_np(&fa, cwd);

  pid_t pid = -1;
  why = posix_spawnp(&pid, argv[0], &fa, NULL, argv, environ);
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
      } else {
        // Forwarded as well as kept, which is what node does: a build script
        // sees the child's diagnostics as it runs and the message a failure
        // throws carries them too.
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
  const char *fed = input ? tsi_bytes(input) : NULL;
  int64_t fed_len = input ? input->len : 0;
  r.why = child_run(argv, cwd && cwd->len ? tsi_cstr(cwd) : NULL, fed, fed_len,
                    &r.out, &r.err, &status);
  r.failed = !r.why && (!WIFEXITED(status) || WEXITSTATUS(status) != 0);
  return r;
}

// Node's own two shapes: a command that could not be started names `spawnSync`
// and the code, and one that ran and failed names itself and carries the
// standard error it wrote. Answers whether there was a failure at all.
static int child_message(char *msg, size_t room, const ChildRun *r,
                         const char *shown) {
  if (r->why) {
    const char *code;
    const char *text;
    tsi_uv_error(r->why, &code, &text);
    (void)text;
    snprintf(msg, room, "spawnSync %s %s", shown, code);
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
  int bad = child_message(msg, sizeof msg, &r, label);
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
