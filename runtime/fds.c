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

#include <errno.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

// One per descriptor, and never freed: they outlive every value that names
// them, so a count on them would only ever go up.
static TsStdio streams[3];
static int ready;

static void ensure(void) {
  if (ready) return;
  for (int i = 0; i < 3; i++) {
    streams[i].rc = TS_RC_PERSISTENT;
    streams[i].kind = TS_OBJ_STDIO;
    streams[i].fd = i;
    streams[i].tty = -1;
  }
  ready = 1;
}

void ts_stdio_dup(void *p) { (void)p; }
void ts_stdio_drop(void *p) { (void)p; }

TS_ELEM_OPS(ts_elem_stdio, void, ts_stdio_dup, ts_stdio_drop);

TsStdio *ts_stdio(double fd) {
  ensure();
  int i = (int)fd;
  if (i < 0 || i > 2) trap("only the standard descriptors have a stream");
  return &streams[i];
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
  tsi_stdio_put(s, ts_str_flatten(chunk), (size_t)chunk->len);
  tsi_stdio_flush(s);
  return 1;
}

int32_t ts_stdio_write_bytes(TsStdio *s, TsArray *chunk) {
  tsi_log_flush();
  tsi_stdio_put(s, (const char *)chunk->data, (size_t)chunk->len);
  tsi_stdio_flush(s);
  return 1;
}

double ts_stdio_fd(TsStdio *s) { return (double)s->fd; }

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
  struct winsize ws;
  if (ioctl(s->fd, TIOCGWINSZ, &ws) < 0) return tsi_opt_num_absent();
  return want_rows ? (double)ws.ws_row : (double)ws.ws_col;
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
