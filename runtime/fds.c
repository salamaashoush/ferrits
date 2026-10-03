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
TsStdio *ts_tty_open(double fd) {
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
  pthread_mutex_init(&s->lock, NULL);
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_STDIO;
  s->fd = i;
  s->tty = 1;
  return s;
}

// Raw mode: every key as it is typed, with no line editing, no echo and no
// signal characters. What a terminal program that reads keys needs, and what
// `tsllvm:tui` asks for through its own path.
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

// Everything buffered, then written. A short write is retried, and an
// interrupted one is not an error: `write` answering EINTR has written
// nothing and is asked again.
void tsi_stdio_flush(TsStdio *s) {
  size_t off = 0;
  while (off < s->buf.len) {
    ssize_t k = write(s->fd, s->buf.data + off, s->buf.len - off);
    if (k < 0) {
      if (errno == EINTR) continue;
      stdio_failed(s, errno);
      break;
    }
    off += (size_t)k;
  }
  tsi_buf_reset(&s->buf);
}

// A write larger than the buffer goes straight out rather than growing it to
// hold a megabyte nobody will reuse.
void tsi_stdio_big(TsStdio *s, const char *p, size_t n) {
  tsi_stdio_flush(s);
  size_t off = 0;
  while (off < n) {
    ssize_t k = write(s->fd, p + off, n - off);
    if (k < 0) {
      if (errno == EINTR) continue;
      stdio_failed(s, errno);
      break;
    }
    off += (size_t)k;
  }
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

// `getColorDepth`, which node answers from the environment before it answers
// from the terminal: `NO_COLOR` and `FORCE_COLOR` win over what the terminal
// says it can do.
double ts_stdio_color_depth(TsStdio *s) {
  const char *force = getenv("FORCE_COLOR");
  if (force && *force) {
    if (strcmp(force, "0") == 0 || strcmp(force, "false") == 0) return 1;
    if (strcmp(force, "1") == 0 || strcmp(force, "true") == 0) return 4;
    if (strcmp(force, "2") == 0) return 8;
    if (strcmp(force, "3") == 0) return 24;
    return 4;
  }
  const char *no = getenv("NO_COLOR");
  if (no && *no) return 1;
  if (!is_tty(s)) return 1;
  const char *term = getenv("TERM");
  if (!term || strcmp(term, "dumb") == 0) return 1;
  const char *ct = getenv("COLORTERM");
  if (ct && (strstr(ct, "truecolor") || strstr(ct, "24bit"))) return 24;
  if (strstr(term, "256")) return 8;
  return 4;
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
