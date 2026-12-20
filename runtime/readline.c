// `node:readline` and `node:readline/promises`.
//
// An interface is a descriptor, a buffer of bytes that are not yet a whole
// line, a queue of lines that are, and whoever is waiting for one. The
// descriptor is watched only while something is waiting: the poller here is
// level-triggered, so one left registered with nowhere to deliver reports
// ready on every pass and spins the loop, which is the same rule
// `runtime/net.c` follows and for the same reason.
//
// Node's `Interface` is an `EventEmitter` over a stream, and this is not that.
// What it has to answer the same way is the order the lines come out in, what
// `question` resolves with, and what a `for await` sees at the end of the
// input, and those are the three things `tests/conformance/readline.ts`
// pins.
//
// One thing here is deliberately not node's, and it is worth writing down
// because it looks like a divergence and is not a behaviour node has. Node's
// `question` resumes the stream, so a chunk carrying two lines fires two
// `line` events and the second has no listener: the line is dropped. Whether
// that happens depends on where the chunk boundary fell, so
// `printf 'a\nb\n' | node prog` loses `b` and the same two lines written a
// tenth of a second apart do not. Nothing here reads ahead of a waiter, so no
// line is ever dropped, and a program that asks twice gets both answers
// whatever the timing was. Reproducing the loss would mean throwing input away
// on a schedule nobody can predict.
#include "async.h"
#include "collections.h"
#include "emitter.h"
#include "except.h"
#include "fds.h"
#include "poll.h"
#include "rt.h"
#include "readline.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef struct TsReadline {
  int32_t rc;
  int32_t kind;
  int fd;
  int interest;
  // The stream lines and prompts are written to, held. NULL where the
  // interface was made without one, which is what `output: undefined` is.
  TsStdio *out;
  int32_t terminal;
  // Whether a poller will take this descriptor at all. `epoll_ctl` refuses a
  // regular file with EPERM and `kqueue` reports one ready for ever, so a
  // program whose standard input is a file rather than a pipe is read on the
  // loop instead. That is what libuv does with a file too, and it is not an
  // edge case: `./prog < input.txt` is how a test feeds one.
  int32_t pollable;
  // A drain already queued for the next turn, so a second `step` in the same
  // turn does not queue another.
  int32_t draining;
  int32_t closed;
  // The input said it had no more. Distinct from `closed`, which is the
  // program saying so: a queued line still comes out after either.
  int32_t ended;
  int32_t paused;
  TsString *prompt;
  // Bytes read that are not yet a whole line.
  char *buf;
  int64_t len, cap;
  // Whole lines, oldest first, as a window into `lines`: `head` is where the
  // next one comes from and `nlines` how many are left. Taking one used to
  // shuffle the rest down, which is a move per line and so quadratic over a
  // file: 300,000 lines took 2.3 seconds against node's 26 milliseconds, and
  // all of it was the memmove.
  TsString **lines;
  int32_t head, nlines, lcap;
  // Promises waiting for a line, oldest first, each holding a reference.
  TsPromise **waiters;
  int32_t nwaiters, wcap;
  // The two events node's interface is usually used through. The lists are
  // `runtime/emitter.c`'s, which is what gives them `once`, `off`, order and
  // the rule that a listener may remove another while the list is walking.
  TsListener *on_line;
  TsListener *on_close;
} TsReadline;

static void rl_sync(TsReadline *r);
static void rl_drain(void *tag);
static void rl_drain_done(void *tag);

void ts_readline_dup(void *p) {
  TsReadline *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("dup of an interface whose count is already negative", r);
#endif
  r->rc++;
}

static void rl_free(TsReadline *r) {
  for (int32_t i = 0; i < r->nlines; i++) ts_str_drop(r->lines[r->head + i]);
  free(r->lines);
  for (int32_t i = 0; i < r->nwaiters; i++) ts_promise_drop(r->waiters[i]);
  free(r->waiters);
  free(r->buf);
  if (r->prompt) ts_str_drop(r->prompt);
  tsi_listeners_free(&r->on_line);
  tsi_listeners_free(&r->on_close);
  ts_free(r, (int64_t)sizeof *r);
}

void ts_readline_drop(void *p) {
  TsReadline *r = p;
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("drop of an interface whose count is already negative", r);
  if (r->kind != TS_OBJ_READLINE)
    rc_fail("drop of an interface with a corrupt kind, probably already freed", r);
#endif
  if (--r->rc > 0) return;
  // The registration holds a reference of its own, so a count that reached
  // zero means the poller has already let go.
  rl_free(r);
}

TS_ELEM_OPS(ts_elem_readline, void, ts_readline_dup, ts_readline_drop);

// What the poller should hold: readable, and only while something is waiting
// for a line and the input has not ended.
static void rl_poll_event(void *tag, int32_t what, int32_t err) {
  (void)err;
  tsi_readline_ready(tag, what);
}

static void rl_sync(TsReadline *r) {
  int live = r->nwaiters > 0 || tsi_listening(r->on_line);
  int want = (r->fd >= 0 && !r->ended && !r->paused && live) ? TS_POLL_READ : 0;
  if (want && !r->pollable) {
    // Nothing to register, so the read is a turn of the loop instead. One at a
    // time: a second `step` before the first drain has run joins it rather
    // than queueing a second.
    if (!r->draining) {
      r->draining = 1;
      ts_readline_dup(r);
      tsi_defer(rl_drain, r, rl_drain_done);
    }
    return;
  }
  int was = r->interest;
  if (want == was) return;
  static const TsPollTagOps rl_poll_ops = { ts_readline_dup, ts_readline_drop, rl_poll_event };
  if (!was && want) tsi_loop_register_tag(TS_OBJ_READLINE, &rl_poll_ops);
  if (!tsi_loop_watch(r->fd, was, want, r)) return;
  r->interest = want;
  if (!was) ts_readline_dup(r);
  else if (!want) ts_readline_drop(r);
}

static void rl_push_line(TsReadline *r, TsString *s) {
  if (r->head + r->nlines == r->lcap) {
    // Whatever has been taken already is room at the front, so the common
    // case of push-and-take in step never grows the array at all.
    if (r->head > r->lcap / 2) {
      memmove(r->lines, r->lines + r->head, (size_t)r->nlines * sizeof *r->lines);
      r->head = 0;
    } else {
      r->lcap = r->lcap ? r->lcap * 2 : 32;
      r->lines = realloc(r->lines, (size_t)r->lcap * sizeof *r->lines);
      if (!r->lines) trap("out of memory queueing a line");
    }
  }
  r->lines[r->head + r->nlines] = s;
  r->nlines++;
}

static TsString *rl_last_line(const TsReadline *r) {
  return r->nlines ? r->lines[r->head + r->nlines - 1] : NULL;
}

static TsString *rl_take_line(TsReadline *r) {
  if (!r->nlines) return NULL;
  TsString *s = r->lines[r->head++];
  if (--r->nlines == 0) r->head = 0;
  return s;
}

static void rl_push_waiter(TsReadline *r, TsPromise *p) {
  if (r->nwaiters == r->wcap) {
    r->wcap = r->wcap ? r->wcap * 2 : 4;
    r->waiters = realloc(r->waiters, (size_t)r->wcap * sizeof *r->waiters);
    if (!r->waiters) trap("out of memory waiting for a line");
  }
  ts_promise_dup(p);
  r->waiters[r->nwaiters++] = p;
}

static TsPromise *rl_take_waiter(TsReadline *r) {
  if (!r->nwaiters) return NULL;
  TsPromise *p = r->waiters[0];
  memmove(r->waiters, r->waiters + 1, (size_t)(--r->nwaiters) * sizeof *r->waiters);
  return p;
}

// Hands queued lines to queued waiters, oldest of each first, and tells
// whoever is left that the input has ended once it has.
static void rl_deliver(TsReadline *r) {
  while (r->nwaiters && r->nlines) {
    TsPromise *p = rl_take_waiter(r);
    TsString *s = rl_take_line(r);
    tsi_promise_settle_str(p, s);
    ts_promise_drop(p);
  }
  if (!r->ended) return;
  while (r->nwaiters) {
    TsPromise *p = rl_take_waiter(r);
    // The sequence is over, which is what `for await` reads through
    // `ts_readline_step_done`. A `question` that is still waiting stays
    // pending, exactly as node's does when the input closes under it.
    tsi_promise_end(p);
    ts_promise_drop(p);
  }
}

// A whole line, without its terminator. Node strips a `\r` before the `\n`,
// so a file written on Windows reads the same as one written here.
static void rl_split(TsReadline *r) {
  int64_t start = 0;
  for (int64_t i = 0; i < r->len; i++) {
    if (r->buf[i] != '\n') continue;
    int64_t end = i;
    if (end > start && r->buf[end - 1] == '\r') end--;
    char *b = bump((size_t)(end - start) + 1);
    memcpy(b, r->buf + start, (size_t)(end - start));
    b[end - start] = 0;
    rl_push_line(r, tsi_str_alloc(b, end - start));
    // A line is a line to a listener too, and node calls the listener as the
    // line arrives rather than when somebody asks for one.
    if (r->on_line) {
      TsString *line = rl_last_line(r);
      ts_str_dup(line);
      tsi_emit1(&r->on_line, line);
    }
    start = i + 1;
  }
  if (start) {
    memmove(r->buf, r->buf + start, (size_t)(r->len - start));
    r->len -= start;
  }
}

static void rl_end(TsReadline *r) {
  // Whatever is left without a terminator is still a line, which is what node
  // does with a file that has no final newline.
  if (r->len) {
    int64_t end = r->len;
    if (end > 0 && r->buf[end - 1] == '\r') end--;
    char *b = bump((size_t)end + 1);
    memcpy(b, r->buf, (size_t)end);
    b[end] = 0;
    rl_push_line(r, tsi_str_alloc(b, end));
    if (r->on_line) {
      TsString *line = rl_last_line(r);
      ts_str_dup(line);
      tsi_emit1(&r->on_line, line);
    }
    r->len = 0;
  }
  if (r->ended) return;
  r->ended = 1;
  tsi_emit0(&r->on_close);
  // The lists go now rather than when the count falls: a listener that closed
  // over its own interface is a cycle nothing else breaks.
  tsi_listeners_free(&r->on_line);
  tsi_listeners_free(&r->on_close);
}

// Reads what is there. Drains rather than stopping at the first line: the
// poller is level-triggered, so stopping early only means being called again,
// and reading to `EAGAIN` is what keeps one wake per burst. On a descriptor no
// poller will take this is a blocking read, which is what a file gives back
// immediately.
// How much is asked for at a time. A pipe holds 64K, so one call empties one,
// and a file is read in pieces rather than whole: reading a 300,000 line file
// in one go queues 300,000 strings before the first is looked at, where node
// keeps a chunk's worth live.
#define TS_RL_CHUNK 65536

// `stop_at_line` is the difference between the two kinds of descriptor. A
// poller is level-triggered, so one it woke has to be read until it says
// `EAGAIN` or it reports ready again immediately; a file has no such signal
// and is read a chunk at a time, until there is a line to hand over.
static void rl_read(TsReadline *r, int stop_at_line) {
  for (;;) {
    if (r->len + TS_RL_CHUNK > r->cap) {
      int64_t want = r->len + TS_RL_CHUNK + 1;
      r->cap = r->cap * 2 > want ? r->cap * 2 : want;
      r->buf = realloc(r->buf, (size_t)r->cap);
      if (!r->buf) trap("out of memory reading a line");
    }
    ssize_t n = read(r->fd, r->buf + r->len, TS_RL_CHUNK);
    if (n > 0) {
      r->len += n;
      rl_split(r);
      if (stop_at_line && r->nlines) return;
      continue;
    }
    if (n == 0) {
      rl_end(r);
      return;
    }
    if (errno == EINTR) continue;
    if (errno == EAGAIN || errno == EWOULDBLOCK) return;
    rl_end(r);
    return;
  }
}

void tsi_readline_ready(void *tag, int32_t mask) {
  (void)mask;
  TsReadline *r = tag;
  ts_readline_dup(r);
  rl_read(r, 0);
  rl_deliver(r);
  rl_sync(r);
  ts_readline_drop(r);
}

// One turn's worth of reading a descriptor the poller will not take. Reading
// inside `step` instead would settle the promise before the caller had it,
// which is a line delivered in the turn it was asked for rather than the next.
static void rl_drain(void *tag) {
  TsReadline *r = tag;
  r->draining = 0;
  rl_read(r, 1);
  rl_deliver(r);
  rl_sync(r);
}

static void rl_drain_done(void *tag) { ts_readline_drop(tag); }

static void set_nonblock(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

TsReadline *ts_readline_new(TsStdio *input, TsStdio *output, int32_t terminal,
                            TsString *prompt) {
  TsReadline *r = ts_alloc((int64_t)sizeof *r);
  memset(r, 0, sizeof *r);
  r->rc = 1;
  r->kind = TS_OBJ_READLINE;
  r->fd = input ? tsi_stdio_fd_of(input) : 0;
  r->terminal = terminal;
  // Held without a reference: the only streams there are are the three
  // standard descriptors, which are statics that outlive every interface.
  // `ts_stdio_dup` and `ts_stdio_drop` are both no-ops for the same reason.
  r->out = output;
  r->prompt = prompt ? prompt : ts_str_new_lit("> ");
  if (prompt) ts_str_dup(prompt);
  struct stat st;
  r->pollable = fstat(r->fd, &st) != 0 || !(S_ISREG(st.st_mode) || S_ISDIR(st.st_mode));
  // Only a descriptor the loop waits on: a file read has to come back with
  // what is there, and making the file non-blocking would change nothing
  // anyway.
  if (r->pollable) set_nonblock(r->fd);
  return r;
}

static void rl_write(TsReadline *r, const char *p, size_t n) {
  if (!r->out || !n) return;
  // Through the console's own buffer, so a prompt and a `console.log` come out
  // in the order the program wrote them.
  tsi_log_flush();
  tsi_stdio_lock(r->out);
  tsi_stdio_put(r->out, p, n);
  tsi_stdio_flush(r->out);
  tsi_stdio_unlock(r->out);
}

void ts_readline_write(TsReadline *r, TsString *s) {
  if (s) rl_write(r, ts_str_flatten(s), (size_t)s->len);
}

void ts_readline_set_prompt(TsReadline *r, TsString *p) {
  ts_str_dup(p);
  if (r->prompt) ts_str_drop(r->prompt);
  r->prompt = p;
}

TsString *ts_readline_get_prompt(TsReadline *r) {
  ts_str_dup(r->prompt);
  return r->prompt;
}

void ts_readline_prompt(TsReadline *r) {
  if (r->closed) return;
  r->paused = 0;
  rl_write(r, ts_str_flatten(r->prompt), (size_t)r->prompt->len);
  rl_sync(r);
}

// The next line, as a promise. `for await` reads this and asks
// `ts_readline_step_done` whether the input ended, which is the same pair a
// stream and an async generator answer.
TsPromise *ts_readline_step(TsReadline *r) {
  TsPromise *p = tsi_promise_for_str();
  if (r->nlines) {
    tsi_promise_settle_str(p, rl_take_line(r));
    return p;
  }
  if (r->ended || r->closed) {
    tsi_promise_end(p);
    return p;
  }
  rl_push_waiter(r, p);
  rl_sync(r);
  return p;
}

int32_t ts_readline_step_done(TsPromise *p) { return tsi_promise_ended(p); }

// `question(query)`: the query, then the next line.
TsPromise *ts_readline_question(TsReadline *r, TsString *query) {
  if (query) rl_write(r, ts_str_flatten(query), (size_t)query->len);
  return ts_readline_step(r);
}

void ts_readline_pause(TsReadline *r) {
  r->paused = 1;
  rl_sync(r);
}

void ts_readline_resume(TsReadline *r) {
  r->paused = 0;
  rl_sync(r);
}

// Gives the descriptor up and tells whoever was waiting that there is no more.
// The descriptor itself is not closed: it is the program's standard input, and
// node does not close that either.
void ts_readline_close(TsReadline *r) {
  if (r->closed) return;
  r->closed = 1;
  if (r->interest) {
    tsi_loop_watch(r->fd, r->interest, 0, r);
    r->interest = 0;
    ts_readline_drop(r);
  }
  rl_end(r);
  rl_deliver(r);
}

// The two listeners node's interface is usually used through. One helper per
// event, which is what `crates/ferrits/src/api/event.rs` names rather than a slot number.
void ts_readline_on_line(TsReadline *r, void *cb, double mode,
                         const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&r->on_line, cb, (int32_t)mode);
  // A listener is somewhere to deliver a line, which is what `rl_sync` asks
  // about: with one registered the descriptor is watched, or drained on the
  // loop where no poller will take it, with nothing awaiting. Doing the
  // registration here instead missed the second of those, so a program using
  // `on("line")` with a file for its input read nothing at all.
  rl_sync(r);
}

void ts_readline_on_close(TsReadline *r, void *cb, double mode,
                          const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&r->on_close, cb, (int32_t)mode);
}

// ------------------------------------------------------------- cursor moves

// The four escape sequences node writes, on the stream it was handed. Nothing
// is written where the destination is not a terminal, which is node's own
// check: a cursor move in a pipe is noise in the output.
static void esc(TsStdio *s, const char *p, size_t n) {
  if (!s || !tsi_stdio_is_tty_of(s)) return;
  tsi_log_flush();
  tsi_stdio_lock(s);
  tsi_stdio_put(s, p, n);
  tsi_stdio_flush(s);
  tsi_stdio_unlock(s);
}

void ts_readline_cursor_to(TsStdio *s, double x, double y, int32_t has_y) {
  char b[64];
  int n = has_y ? snprintf(b, sizeof b, "\x1b[%d;%dH", (int)y + 1, (int)x + 1)
                : snprintf(b, sizeof b, "\x1b[%dG", (int)x + 1);
  if (n > 0) esc(s, b, (size_t)n);
}

void ts_readline_move_cursor(TsStdio *s, double dx, double dy) {
  char b[64];
  size_t n = 0;
  int ix = (int)dx, iy = (int)dy;
  if (ix < 0) n += (size_t)snprintf(b + n, sizeof b - n, "\x1b[%dD", -ix);
  else if (ix > 0) n += (size_t)snprintf(b + n, sizeof b - n, "\x1b[%dC", ix);
  if (iy < 0) n += (size_t)snprintf(b + n, sizeof b - n, "\x1b[%dA", -iy);
  else if (iy > 0) n += (size_t)snprintf(b + n, sizeof b - n, "\x1b[%dB", iy);
  if (n) esc(s, b, n);
}

// node's directions: -1 to the left of the cursor, 1 to the right, 0 the whole
// line.
void ts_readline_clear_line(TsStdio *s, double dir) {
  const char *seq = dir < 0 ? "\x1b[1K" : dir > 0 ? "\x1b[0K" : "\x1b[2K";
  esc(s, seq, 4);
}

void ts_readline_clear_screen_down(TsStdio *s) { esc(s, "\x1b[0J", 4); }
