// What the console needs from the standard descriptors.
//
// Named `fds` and not `stdio`, which is what it was: a header called `stdio.h`
// beside the runtime is found by `#include <stdio.h>` in every unit compiled
// with `-Iruntime`, so it shadowed the C standard one. That is a landmine
// wherever the include order happens to differ, and it is what broke the
// cross-platform check of `poll.c`.
//
// `console.log` writes through the same stream object `process.stdout.write`
// does, and through the same buffer, which is what keeps the two in the order
// the program wrote them. Two buffers would have shown them apart.
#ifndef TS_FDS_H
#define TS_FDS_H

#include "rt.h"

#include "buf.h"

#include <pthread.h>
// WASI has no terminal: a descriptor there is a file or a pipe the host
// handed in, `isatty` answers no, and there is no mode to save.
#ifndef __wasi__
#include <termios.h>
#endif

// Open here rather than behind a pointer because `console.log` appends to it
// several times a line, and a call across a translation unit for four bytes
// costs more than the bytes.
typedef struct TsStdio {
  int32_t rc;
  int32_t kind;
  int32_t fd;
  // -1 until asked, then 0 or 1. `isatty` is a syscall and a program that
  // colours its output asks once per line.
  int32_t tty;
  // Whether this stream put the terminal in raw mode, and what it was before.
  // The state belongs to the terminal rather than to the object, so a stream
  // that turned it on has to put it back: a program that exits without doing so
  // leaves a shell that echoes nothing.
  int32_t raw;
  // Whether this is node's `tty.ReadStream`, which is `process.stdin` and a
  // stream a program opened as one. The two classes are one type here and
  // differ in one thing a program can see: a `ReadStream` has no
  // `getColorDepth`, and `styleText` colours for one on being a terminal alone.
  int32_t reader;
#ifndef __wasi__
  struct termios saved;
#endif
  TsBuf buf;
  // Held around a write. A worker and the main thread share the three
  // standard streams, and a line from each is two `write` calls on one
  // descriptor, which is fine, and two hands on one buffer, which is not.
  pthread_mutex_t lock;
  // The `error` listeners, and the errno of a failed write waiting to reach
  // them: node emits a stream's error a turn after the write that failed.
  struct TsListener *on_error;
  int32_t failed;
} TsStdio;

#define TS_FDS_HIGH 8192

// The stream for a standard descriptor. Only 0, 1 and 2 have one.
TsStdio *ts_stdio(double fd);

// Everything buffered is written out. Called at the end of every console line
// and after every explicit write, which is what node does on POSIX.
void tsi_stdio_flush(TsStdio *s);
// Whatever a console line has built, written out. A stream write calls this
// first so the two cannot get out of order.
void tsi_log_flush(void);
// A write too large to be worth buffering goes straight to the descriptor.
void tsi_stdio_big(TsStdio *s, const char *p, size_t n);
// The same for a console's line, whose write errors are not raised.
void tsi_stdio_quiet(TsStdio *s, const char *p, size_t n);
// The two questions another unit asks of a stream it was handed. `readline`
// needs the descriptor to watch and whether the destination takes escape
// sequences, and neither is worth reaching into the struct for.
int tsi_stdio_fd_of(TsStdio *s);
int tsi_stdio_is_tty_of(TsStdio *s);
// Whether text bound for this stream is written with colour, which is node's
// `shouldColorize`. NULL is `process.stdout`, the stream node asks when it is
// given none.
int tsi_stdio_colorize(TsStdio *s);
// Raw mode, and putting back what was there. `ts_stdio_drop` calls this so a
// stream that goes out of scope cannot leave the terminal in it.
void tsi_stdio_raw(TsStdio *s, int on);

// Around a `tsi_stdio_put`/`tsi_stdio_flush` pair, or a `tsi_stdio_big`.
// The three below take the stream as they find it and lock nothing, so one
// write is one lock rather than one per piece.
// Where a worker's standard output and error go. Node's worker has no
// descriptors of its own: its `process.stdout` is a stream whose chunks the
// parent writes from its loop, so a worker's line never lands ahead of what
// the parent's current turn prints. The worker's thread sets this; it answers
// whether it took the bytes.
typedef int (*TsStdioForward)(int fd, const char *p, size_t n);
extern _Thread_local TsStdioForward tsi_stdio_forward;
// The parent's half: what a worker wrote, out through this thread's stream,
// which forwards it again where this thread is a worker too.
void tsi_stdio_forwarded(int fd, const char *p, size_t n);

static inline void tsi_stdio_lock(TsStdio *s) { pthread_mutex_lock(&s->lock); }
static inline void tsi_stdio_unlock(TsStdio *s) { pthread_mutex_unlock(&s->lock); }

static inline void tsi_stdio_put(TsStdio *s, const char *p, size_t n) {
  if (n >= TS_FDS_HIGH) {
    tsi_stdio_big(s, p, n);
    return;
  }
  if (s->buf.len + n > TS_FDS_HIGH) tsi_stdio_flush(s);
  tsi_buf_put(&s->buf, p, n);
}

#endif
