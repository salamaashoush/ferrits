// `process.stdout`, `process.stderr` and `process.stdin`, as real descriptors.
//
// These are objects rather than three helpers writing to a fixed number,
// because node's are objects and a program reads them as such: `.fd`,
// `.isTTY`, `.columns`, and a `.write` whose answer says whether the caller
// should wait. A `Console` is then two of these rather than a second copy of
// the writing code, which is what node's `Console` is too.
//
// The buffer belongs to the stream, and `console.log` writes through the same
// one. That is what keeps the two in order: a program that mixes
// `console.log` with `process.stdout.write` sees them interleaved as it wrote
// them, where two buffers would have shown them apart.
//
// The flush stays per line and per write, which is what node does on POSIX:
//
//   Writes may be synchronous depending on what the stream is connected to.
//   Files: synchronous on Windows and POSIX. Pipes and sockets: synchronous on
//   Windows and POSIX.
//
// so a line is on the other side before the next statement runs.
#include "rt.h"
#include "fds.h"
#include "text.h"

#include <pthread.h>
#include <errno.h>
#include <string.h>
#include "except.h"
#include "async.h"
#include "emitter.h"
#include "fs.h"

#include <stdlib.h>
#ifndef __wasi__
#include <sys/ioctl.h>
#endif
#include <sys/stat.h>
#ifndef __wasi__
#include <termios.h>
#endif
#include <unistd.h>

// One per descriptor, and never freed: they outlive every value that names
// them, so a count on them would only ever go up.
static TsStdio streams[3];

// Answered lazily and then remembered; the definition is further down, beside
// the properties that ask it.
static int is_tty(TsStdio *s);

// Once for the process, whichever thread asks first: a worker and the main
// thread reaching `process.stdout` together used to each run this, and the
// second put a resolved `tty` back to unknown under the first.
static pthread_once_t streams_once = PTHREAD_ONCE_INIT;
static void streams_init(void) {
  for (int i = 0; i < 3; i++) {
    streams[i].rc = TS_RC_PERSISTENT;
    streams[i].kind = TS_OBJ_STDIO;
    streams[i].fd = i;
    streams[i].tty = -1;
    streams[i].reader = i == 0;
    pthread_mutex_init(&streams[i].lock, NULL);
  }
}
static void ensure(void) { pthread_once(&streams_once, streams_init); }

// The three standard streams are persistent and cost nothing to count. A
// stream a program opened over a descriptor of its own is not: it is allocated,
// it holds a saved terminal state, and it has to be given back.
void ts_stdio_dup(void *p) {
  TsStdio *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
  s->rc++;
}

void ts_stdio_drop(void *p) {
  TsStdio *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
  if (--s->rc > 0) return;
  // Raw mode is the terminal's state and not this object's, so a stream that
  // turned it on puts it back rather than leaving a shell nobody can type into.
  if (s->raw) tsi_stdio_raw(s, 0);
  tsi_stdio_flush(s);
  // `TsBuf` is `malloc` memory holding bytes and nothing counted, so it goes
  // back the way it came; the header is the runtime's.
  free(s->buf.data);
  ts_free(s, (int64_t)sizeof(TsStdio));
}

TS_ELEM_OPS(ts_elem_stdio, void, ts_stdio_dup, ts_stdio_drop);

TsStdio *ts_stdio(double fd) {
  ensure();
  int i = (int)fd;
  if (i < 0 || i > 2) trap("only the standard descriptors have a stream");
  return &streams[i];
}

// A stream over a descriptor the program opened itself, which is what
// `new tty.WriteStream(fd)` and `new tty.ReadStream(fd)` are.
//
// Node refuses a descriptor that is not a terminal here rather than answering a
// stream that reports `undefined` for everything, and so does this: the whole
// point of asking for one is that it is a terminal.
TsStdio *ts_tty_open(double fd, int32_t reader) {
  int i = (int)fd;
  // Node's rule and not `isatty`, which is not the same test and answers
  // differently for the two descriptors a program actually redirects to.
  // libuv refuses a regular file and a character device that is not a
  // terminal, and takes a pipe or a socket; a stream over one of those then
  // reports `isTTY: true` and no size, which is what node answers and is why
  // `tty` is set here rather than asked for later.
  struct stat st;
  int ok = i >= 0 && (isatty(i) || (fstat(i, &st) == 0 &&
                                    (S_ISFIFO(st.st_mode) || S_ISSOCK(st.st_mode))));
  if (!ok) {
    tsi_throw_named("Error", "the descriptor cannot be a terminal stream");
  }
  TsStdio *s = ts_alloc((int64_t)sizeof(TsStdio));
  memset(s, 0, sizeof *s);
  pthread_mutex_init(&s->lock, NULL);
  s->rc = 1;
  s->kind = TS_OBJ_STDIO;
  s->fd = i;
  s->tty = 1;
  s->reader = reader;
  return s;
}

// Raw mode: every key as it is typed, with no line editing, no echo and no
// signal characters. What a terminal program that reads keys needs, and what
// `ferrits:tui` asks for through its own path.
//
// The first call saves what the terminal was, so that turning it off restores
// exactly that rather than a guess at what it should be.
void tsi_stdio_raw(TsStdio *s, int on) {
#ifdef __wasi__
  (void)s;
  (void)on;
  return;
#else
  struct termios t;
  if (on) {
    if (s->raw) return;
    if (tcgetattr(s->fd, &s->saved) < 0) return;
    t = s->saved;
    cfmakeraw(&t);
    if (tcsetattr(s->fd, TCSAFLUSH, &t) < 0) return;
    s->raw = 1;
    return;
  }
  if (!s->raw) return;
  tcsetattr(s->fd, TCSAFLUSH, &s->saved);
  s->raw = 0;
#endif
}

void ts_stdio_set_raw(TsStdio *s, int32_t on) {
  if (!is_tty(s)) return;
  tsi_stdio_raw(s, on ? 1 : 0);
}

// `false` on a terminal that is not in raw mode and *absent* otherwise, which
// is the same shape `isTTY` has and for the same reason: node puts the property
// on `tty.ReadStream` and nowhere else.
void *ts_stdio_is_raw(TsStdio *s) {
  if (!is_tty(s)) return NULL;
  int32_t *box = ts_alloc(4);
  *box = s->raw ? 1 : 0;
  return box;
}

// A write that failed, `EPIPE` once the reader of a pipe has gone, reaches the
// stream's `error` listeners a turn later as node's system error does. With
// none it is an uncaught error, as node's unhandled `error` event is: the
// loop that wrote runs to its end and the program then stops with exit 1.
static void stdio_emit_error(void *ctx) {
  TsStdio *s = ctx;
  const int err = s->failed;
  s->failed = 0;
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  char msg[64];
  snprintf(msg, sizeof msg, "write %s", code);
  const TsSysCall call = {.syscall = "write"};
  void *error = tsi_system_error(msg, err, &call);
  if (!s->on_error) {
    tsi_uncaught(error, tsi_error_ops, 0);
    return;
  }
  tsi_emit1(&s->on_error, error);
  if (error && tsi_error_ops) tsi_error_ops->drop(error);
}

static void stdio_failed(TsStdio *s, int err) {
  if (s->failed) return;
  s->failed = err;
  tsi_defer_tick(stdio_emit_error, s, NULL);
}

void ts_stdio_on_error(void *p, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsStdio *)p)->on_error, cb, (int32_t)mode);
}

_Thread_local TsStdioForward tsi_stdio_forward;

// The bytes out of the descriptor, or to the parent where this thread is a
// worker and the stream is one of the standard ones. A short write is
// retried, and an interrupted one is not an error: `write` answering EINTR has
// written nothing and is asked again.
// Answers the errno a write stopped on, or zero.
static int stdio_write_all(TsStdio *s, const char *p, size_t n) {
  if (n == 0) return 0;
  if (tsi_stdio_forward && s->rc == TS_RC_PERSISTENT && s->fd != 0 && tsi_stdio_forward(s->fd, p, n))
    return 0;
  size_t off = 0;
  while (off < n) {
    ssize_t k = write(s->fd, p + off, n - off);
    if (k < 0) {
      if (errno == EINTR) continue;
      return errno;
    }
    off += (size_t)k;
  }
  return 0;
}

static void stdio_out(TsStdio *s, const char *p, size_t n) {
  int err = stdio_write_all(s, p, n);
  if (err) stdio_failed(s, err);
}

// A console's line, whose failure node swallows: `Console` writes with an
// `error` listener of its own that does nothing, so `console.log` into a
// closed pipe exits 0 where `process.stdout.write` into one throws. Kept apart
// from `stdio_out` so a program that only logs links none of the error a
// stream raises, which was most of a hello world.
void tsi_stdio_quiet(TsStdio *s, const char *p, size_t n) {
  (void)stdio_write_all(s, s->buf.data, s->buf.len);
  tsi_buf_reset(&s->buf);
  (void)stdio_write_all(s, p, n);
}

// Everything buffered, then written.
void tsi_stdio_flush(TsStdio *s) {
  stdio_out(s, s->buf.data, s->buf.len);
  tsi_buf_reset(&s->buf);
}

// A write larger than the buffer goes straight out rather than growing it to
// hold a megabyte nobody will reuse.
void tsi_stdio_big(TsStdio *s, const char *p, size_t n) {
  tsi_stdio_flush(s);
  stdio_out(s, p, n);
}

void tsi_stdio_forwarded(int fd, const char *p, size_t n) {
  TsStdio *s = ts_stdio(fd);
  tsi_log_flush();
  tsi_stdio_lock(s);
  tsi_stdio_big(s, p, n);
  tsi_stdio_unlock(s);
}

// `writable.write(chunk)`. The answer is whether the caller may keep going
// without waiting for `drain`, and here it always may: the write has already
// happened by the time this returns.
int32_t ts_stdio_write(TsStdio *s, TsString *chunk) {
  // Whatever a console line has built goes first, so the two stay in the
  // order the program wrote them.
  tsi_log_flush();
  tsi_stdio_lock(s);
  tsi_stdio_put(s, tsi_utf8(chunk), (size_t)chunk->len);
  tsi_stdio_flush(s);
  tsi_stdio_unlock(s);
  return 1;
}

void ts_next_tick(void *closure);

// `write(chunk, callback)`: the callback is called a turn after the write, as
// node calls it once the chunk is out, which is how a program waits for its
// output before it exits.
int32_t ts_stdio_write_then(TsStdio *s, TsString *chunk, void *callback) {
  int32_t more = ts_stdio_write(s, chunk);
  if (callback) ts_next_tick(callback);
  return more;
}

int32_t ts_stdio_write_bytes(TsStdio *s, TsArray *chunk) {
  tsi_log_flush();
  tsi_stdio_lock(s);
  tsi_stdio_put(s, (const char *)chunk->data, (size_t)chunk->len);
  tsi_stdio_flush(s);
  tsi_stdio_unlock(s);
  return 1;
}

// The descriptor, and *absent* for a stream the program opened itself.
//
// Node's, and not a choice here: `tty.WriteStream` is a `net.Socket`
// underneath and has no `fd` property at all, while `process.stdout.fd` is 1.
// The three standard streams are the persistent ones, which is what tells them
// apart without a second field.
double ts_stdio_fd(TsStdio *s) {
  if (s->rc != TS_RC_PERSISTENT) return tsi_opt_num_absent();
  return (double)s->fd;
}

int tsi_stdio_fd_of(TsStdio *s) { return s->fd; }

static int is_tty(TsStdio *s) {
  if (s->tty < 0) s->tty = isatty(s->fd) ? 1 : 0;
  return s->tty;
}

// `isTTY` is `true` on a terminal and *absent* otherwise, which is why this
// answers a pointer: node puts the property on `tty.WriteStream` and not on
// the `Socket` or `SyncWriteStream` a redirected descriptor gets, so reading
// it through a pipe is `undefined` rather than `false`.
int tsi_stdio_is_tty_of(TsStdio *s) { return is_tty(s); }

void *ts_stdio_is_tty(TsStdio *s) {
  if (!is_tty(s)) return NULL;
  int32_t *box = ts_alloc(4);
  *box = 1;
  return box;
}

// The terminal's size, and `undefined` when there is no terminal to ask.
// The size, or the absence of one. An optional number is a double, so this
// answers a double: there is nothing to allocate.
static double size_of(TsStdio *s, int want_rows) {
  if (!is_tty(s)) return tsi_opt_num_absent();
#ifdef __wasi__
  (void)want_rows;
  return tsi_opt_num_absent();
#else
  struct winsize ws;
  if (ioctl(s->fd, TIOCGWINSZ, &ws) < 0) return tsi_opt_num_absent();
  return want_rows ? (double)ws.ws_row : (double)ws.ws_col;
#endif
}

double ts_stdio_columns(TsStdio *s) { return size_of(s, 0); }
double ts_stdio_rows(TsStdio *s) { return size_of(s, 1); }

// ------------------------------------------------------------------ colour
//
// `getColorDepth` in node's `lib/internal/tty.js`, its tables with it, and
// `shouldColorize` in `lib/internal/util/colors.js` over that. Both are the
// environment's answer: neither asks a terminal what it can do, so nothing
// here does either.
//
// The environment is `process.env` as the program has it now, which is what
// `tsi_env_text` in `sys.c` reads and why.
const char *tsi_env_text(const char *name);
void ts_emit_warning(TsString *text, TsString *type);

// Node tests most of these names for a value that is there and not empty, and
// the rest for being there at all, which is `tsi_env_text` alone.
static int env_set(const char *name) {
  const char *value = tsi_env_text(name);
  return value && *value;
}

enum { COLORS_2 = 1, COLORS_16 = 4, COLORS_256 = 8, COLORS_16M = 24 };

typedef struct {
  const char *name;
  int depth;
} ColorEnv;

// Read in this order, the first one set deciding.
static const ColorEnv CI_ENVS[] = {
    {"APPVEYOR", COLORS_256},      {"BUILDKITE", COLORS_256},
    {"CIRCLECI", COLORS_16M},      {"DRONE", COLORS_256},
    {"GITEA_ACTIONS", COLORS_16M}, {"GITHUB_ACTIONS", COLORS_16M},
    {"GITLAB_CI", COLORS_256},     {"TRAVIS", COLORS_256},
};

static const ColorEnv TERM_ENVS[] = {
    {"eterm", COLORS_16},       {"cons25", COLORS_16},   {"console", COLORS_16},
    {"cygwin", COLORS_16},      {"dtterm", COLORS_16},   {"gnome", COLORS_16},
    {"hurd", COLORS_16},        {"jfbterm", COLORS_16},  {"konsole", COLORS_16},
    {"kterm", COLORS_16},       {"mlterm", COLORS_16},   {"mosh", COLORS_16M},
    {"putty", COLORS_16},       {"st", COLORS_16},       {"rxvt-unicode-24bit", COLORS_16M},
    {"terminator", COLORS_16M}, {"xterm-kitty", COLORS_16M},
};

// Node lowers `TERM` before it reads the table and the patterns under it, so
// these compare that way rather than copy a name of any length to lower it.
static int lower_starts(const char *s, const char *prefix) {
  for (; *prefix; s++, prefix++) {
    const int c = *s >= 'A' && *s <= 'Z' ? *s + 32 : *s;
    if (c != *prefix) return 0;
  }
  return 1;
}

static int lower_is(const char *s, const char *word) {
  return lower_starts(s, word) && s[strlen(word)] == 0;
}

static int lower_has(const char *s, const char *word) {
  for (; *s; s++) {
    if (lower_starts(s, word)) return 1;
  }
  return 0;
}

// `TERM_ENVS_REG_EXP`: four words anywhere in the name, five it may start
// with, and `/^con[0-9]*x[0-9]/`.
static int term_is_coloured(const char *term) {
  static const char *const ANYWHERE[] = {"ansi", "color", "linux", "direct"};
  static const char *const AT_START[] = {"rxvt", "screen", "xterm", "vt100", "vt220"};
  for (size_t i = 0; i < sizeof ANYWHERE / sizeof ANYWHERE[0]; i++) {
    if (lower_has(term, ANYWHERE[i])) return 1;
  }
  for (size_t i = 0; i < sizeof AT_START / sizeof AT_START[0]; i++) {
    if (lower_starts(term, AT_START[i])) return 1;
  }
  if (!lower_starts(term, "con")) return 0;
  const char *p = term + 3 + strspn(term + 3, "0123456789");
  return (*p == 'x' || *p == 'X') && p[1] >= '0' && p[1] <= '9';
}

// `/^(9\.(0*[1-9]\d*)\.|\d{2,}\.)/`, which is TeamCity 9.1 and later.
static int teamcity_is_coloured(const char *version) {
  const size_t major = strspn(version, "0123456789");
  if (major >= 2 && version[major] == '.') return 1;
  if (version[0] != '9' || version[1] != '.') return 0;
  const char *minor = version + 2;
  const size_t digits = strspn(minor, "0123456789");
  return minor[digits] == '.' && strspn(minor, "0") < digits;
}

// Node's `warnOnDeactivatedColors`, said once for the process as its `warned`
// makes it.
static void warn_ignored(void) {
  static int warned;
  if (warned) return;
  const int off = env_set("NODE_DISABLE_COLORS");
  const int no = env_set("NO_COLOR");
  if (!off && !no) return;
  warned = 1;
  char text[128];
  snprintf(text, sizeof text,
           "The '%s%s%s' env is ignored due to the 'FORCE_COLOR' env being set.",
           off ? "NODE_DISABLE_COLORS" : "", off && no ? "' and '" : "",
           no ? "NO_COLOR" : "");
  TsString *message = ts_str_new_lit(text);
  ts_emit_warning(message, NULL);
  ts_str_drop(message);
}

static int forced_depth(const char *force) {
  int depth = COLORS_2;
  if (!*force || strcmp(force, "1") == 0 || strcmp(force, "true") == 0) depth = COLORS_16;
  else if (strcmp(force, "2") == 0) depth = COLORS_256;
  else if (strcmp(force, "3") == 0) depth = COLORS_16M;
  if (depth != COLORS_2) warn_ignored();
  return depth;
}

static int unforced_depth(void) {
  const char *term = tsi_env_text("TERM");
  if (env_set("NODE_DISABLE_COLORS") || env_set("NO_COLOR")
      || (term && strcmp(term, "dumb") == 0)) {
    return COLORS_2;
  }
  if (env_set("TMUX")) return COLORS_16M;
  if (tsi_env_text("TF_BUILD") && tsi_env_text("AGENT_NAME")) return COLORS_16;
  if (tsi_env_text("CI")) {
    for (size_t i = 0; i < sizeof CI_ENVS / sizeof CI_ENVS[0]; i++) {
      if (tsi_env_text(CI_ENVS[i].name)) return CI_ENVS[i].depth;
    }
    const char *name = tsi_env_text("CI_NAME");
    return name && strcmp(name, "codeship") == 0 ? COLORS_256 : COLORS_2;
  }
  const char *teamcity = tsi_env_text("TEAMCITY_VERSION");
  if (teamcity) return teamcity_is_coloured(teamcity) ? COLORS_16 : COLORS_2;
  const char *program = tsi_env_text("TERM_PROGRAM");
  if (program && strcmp(program, "iTerm.app") == 0) {
    const char *version = tsi_env_text("TERM_PROGRAM_VERSION");
    const int before3 = !version || !*version
                        || (version[0] >= '0' && version[0] <= '2' && version[1] == '.');
    return before3 ? COLORS_256 : COLORS_16M;
  }
  if (program && (strcmp(program, "HyperTerm") == 0 || strcmp(program, "MacTerm") == 0)) {
    return COLORS_16M;
  }
  if (program && strcmp(program, "Apple_Terminal") == 0) return COLORS_256;
  const char *colorterm = tsi_env_text("COLORTERM");
  if (colorterm && (strcmp(colorterm, "truecolor") == 0 || strcmp(colorterm, "24bit") == 0)) {
    return COLORS_16M;
  }
  if (term && *term) {
    if (strstr(term, "truecolor")) return COLORS_16M;
    if (strncmp(term, "xterm-256", 9) == 0) return COLORS_256;
    for (size_t i = 0; i < sizeof TERM_ENVS / sizeof TERM_ENVS[0]; i++) {
      if (lower_is(term, TERM_ENVS[i].name)) return TERM_ENVS[i].depth;
    }
    if (term_is_coloured(term)) return COLORS_16;
  }
  return colorterm && *colorterm ? COLORS_16 : COLORS_2;
}

// `getColorDepth`. Node has it on `tty.WriteStream` alone, so a descriptor
// that is no terminal has no answer of node's to match: it is the two colours
// of no colour at all here, unless `FORCE_COLOR` says otherwise as it does for
// everything else that asks.
double ts_stdio_color_depth(TsStdio *s) {
  const char *force = tsi_env_text("FORCE_COLOR");
  if (force) return forced_depth(force);
  return is_tty(s) ? unforced_depth() : COLORS_2;
}

// A `ReadStream` is a terminal with no `getColorDepth` to ask, and node takes
// that as a yes.
int tsi_stdio_colorize(TsStdio *s) {
  const char *force = tsi_env_text("FORCE_COLOR");
  if (force) return forced_depth(force) > 2;
  if (!s) s = ts_stdio(1);
  if (!is_tty(s)) return 0;
  return s->reader || unforced_depth() > 2;
}

int32_t ts_stdio_has_colors(TsStdio *s, double count) {
  double want = count > 0 ? count : 16;
  double depth = ts_stdio_color_depth(s);
  double have = 1;
  for (int i = 0; i < (int)depth; i++) have *= 2;
  return have >= want ? 1 : 0;
}

// `stream.end()`. There is nothing to close: a standard descriptor outlives
// the program's interest in it, and node's own `process.stdout` cannot be
// closed either. What it can do is make sure everything written has gone.
void ts_stdio_end(TsStdio *s) { tsi_stdio_flush(s); }
