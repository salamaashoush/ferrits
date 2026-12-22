// The clock, console.log, and the node surface: process, fs and path.
#include "async.h"
#include "buf.h"
#include "fds.h"
#include "pool.h"
#include "rt.h"
#include "collections.h"
#include "except.h"
#include "fs.h"
#include "bigint.h"
#include "text.h"

#include <dirent.h>
#include <errno.h>
#include <math.h>
#include <limits.h>
#include <locale.h>
#include <signal.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef __wasi__
#include <grp.h>
#include <pwd.h>
#endif
#include <sys/resource.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

// The vendored libraries, for their version strings alone. Each is a macro in
// its own header, so `process.versions` cannot report a version other than the
// one that is linked.
#include <nghttp2/nghttp2ver.h>
#include <openssl/crypto.h>
#include <zlib-ng.h>

#if defined(__APPLE__)
#include <mach-o/dyld.h>
#include <mach/mach.h>
#else
#include <malloc.h>
#include <sys/syscall.h>
#endif

// -------------------------------------------------------------------- time

// `Date.now()`, which is the wall clock and not the monotonic one.
//
// This read `CLOCK_MONOTONIC`, so it answered milliseconds since boot: a
// program printing `Date.now()` got a small number, and `new Date()` was
// somewhere in January 1970. Nothing caught it because the only caller was
// `Date.now()` and no example compared it against an engine, there being no
// fixed answer to compare against.
//
// The event loop and the poller are the monotonic ones and they call
// `clock_gettime` themselves, which is why this can be the wall clock without
// making a timer jump when somebody sets the system time.
int64_t ts_now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_REALTIME, &ts);
  return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

// ------------------------------------------------------------- console.log
//
// Straight to a descriptor rather than through `FILE *`.
//
// A line is several pieces: `console.log("a", 1, true)` is three values, two
// separators and a newline. Through stdio each of those is a call that takes
// the stream lock, and the lock is the cost, not the copy. This keeps one
// buffer, appends into it, and writes once at the end of the line.
//
// The flush stays per line, which is what node does and why:
//
//   libc block-buffers anything that is not a terminal, so a server that
//   wrote its port and then served for an hour showed nothing for that hour.
//   Node writes stdout through on every `console.log`, to a pipe and to a file
//   alike, so a line is on the other side by the time the next statement runs.
//
// So the syscall count is unchanged and only the work between syscalls is
// gone. Switching streams flushes, which is what keeps stdout and stderr in
// the order the program wrote them.

// Defined with the rest of the console surface below; a line's indentation is
// written by `begin`, which is above it.
static void put_indent(void);

// A `Console` is the pair of streams it writes to plus the group state it
// keeps. The global `console` is one of these over descriptors 1 and 2, and
// `new Console(out, err)` is another; both run the code below, which is what
// node does too rather than keeping a second implementation for the global.
typedef struct TsConsole {
  int32_t rc;
  int32_t kind;
  TsStdio *out;
  TsStdio *err;
  int32_t group_depth;
  int32_t group_width;
} TsConsole;

static TsConsole global_console;
// Whichever console a call is running on. A method on an instance sets this
// for the length of the call and puts it back, so the walk `crates/ferrits/build.rs` emits
// does not have to thread a receiver through every helper.
//
// Resolved rather than optional: `bind` writes the global one here when it is
// given nothing, so opening a line is a load and not a null check and a
// ternary. That was two branches on a path taken once per line.
//
// Per thread, as is everything below that belongs to the line being built: a
// worker's `console.log` and the main thread's are two lines in flight at
// once, and one buffer between them wrote the main thread's line twice, the
// second time from the worker's flush. Each thread resolves the global
// console for itself the first time it opens a line.
static _Thread_local TsConsole *active;

static void console_init(void);
static _Thread_local int log_first = 1;
// `util.format` is `console.log` without the write, so the sink is swapped for
// a buffer rather than the walk being written twice.
static _Thread_local TsBuf capture;
static _Thread_local int capturing;

// `new Console(out, err)`. A counted object, unlike the global one, because a
// program can make as many as it likes and drop them.
TsConsole *ts_console_new(TsStdio *out, TsStdio *err, double indent) {
  TsConsole *c = ts_alloc((int64_t)sizeof(TsConsole));
  c->rc = 1;
  c->kind = TS_OBJ_CONSOLE;
  c->out = out;
  c->err = err ? err : out;
  c->group_depth = 0;
  c->group_width = (int32_t)indent;
  if (c->group_width < 0) c->group_width = 0;
  return c;
}

void ts_console_dup(void *p) {
  TsConsole *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("dup of a console whose count is already negative", c);
  if (c->kind != TS_OBJ_CONSOLE)
    rc_fail("dup of a console with a corrupt kind, probably already freed", c);
#endif
  c->rc++;
}

void ts_console_drop(void *p) {
  TsConsole *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("drop of a console whose count is already negative", c);
  if (c->kind != TS_OBJ_CONSOLE)
    rc_fail("drop of a console with a corrupt kind, probably already freed", c);
#endif
  if (--c->rc > 0) return;
  ts_free(c, (int64_t)sizeof(TsConsole));
}

TS_ELEM_OPS(ts_elem_console, void, ts_console_dup, ts_console_drop);

// Which console the next call runs on. The compiler brackets a method on an
// instance with this and its undoing, so the walk it emits is the same one the
// global uses rather than a second copy parameterised by a receiver.
// Binding takes a reference, and unbinding gives it back.
//
// The convention everywhere else here is that a helper borrows its arguments,
// and this one cannot: it keeps the pointer in `active` for the length of the
// call. A method call is very often the *last* use of a console, so the
// release landed immediately after the bind and the walk then wrote through a
// freed object. What it wrote went to whatever the descriptor field had
// become, which was nowhere.
void *ts_console_bind(void *c) {
  if (!active) console_init();
  TsConsole *was = active;
  TsConsole *next = c ? c : &global_console;
  ts_console_dup(next);
  active = next;
  return was;
}

void ts_console_unbind(void *was) {
  ts_console_drop(active);
  active = was ? was : &global_console;
}

// The global console is one object for the process and is set up once,
// whichever thread opens the first line; `active` is that thread's.
static pthread_once_t console_once = PTHREAD_ONCE_INIT;
static void global_console_init(void) {
  global_console.rc = TS_RC_PERSISTENT;
  global_console.kind = TS_OBJ_CONSOLE;
  global_console.out = ts_stdio(1);
  global_console.err = ts_stdio(2);
  global_console.group_width = 2;
}
static void console_init(void) {
  pthread_once(&console_once, global_console_init);
  active = &global_console;
}

static inline TsConsole *console_now(void) {
  if (!active) console_init();
  return active;
}

// The line is built in a buffer of this file's own, and written to whichever
// descriptor the console names when the line ends.
//
// It went through the stream's buffer for a while, so that `console.log` and
// `process.stdout.write` could not get out of order. That cost 8% and the
// reason is small: a static array's bounds are a constant the compiler folds
// into the compare, where a buffer behind a pointer needs its end loaded, once
// per piece and a dozen pieces a line.
//
// The ordering does not need a shared buffer, only that neither holds anything
// when the other runs. A console line flushes when it ends and a stream write
// flushes when it returns, so both are empty between operations; the flush at
// the top of `ts_stdio_write` is what makes that true rather than merely
// likely.
#define TS_LINE_CAP 8192
static _Thread_local char cbuf[TS_LINE_CAP];
static _Thread_local size_t clen;
// Where the line goes: one of the active console's two streams.
static _Thread_local TsStdio *ctarget;

static void console_flush(void) {
  if (!clen || !ctarget) {
    clen = 0;
    return;
  }
  tsi_stdio_lock(ctarget);
  tsi_stdio_quiet(ctarget, cbuf, clen);
  tsi_stdio_unlock(ctarget);
  clen = 0;
}

// Anything the runtime prints outside a console line goes through stdio, so
// the line buffer has to be empty before it does or the two orders disagree.
void tsi_log_flush(void) { console_flush(); }

// The line does not fit. Capturing is only asked about here, on the cold
// path: a captured line spills to the heap and a printed one goes out.
//
// It used to be asked on every piece, and a line is a dozen of them. That
// check was most of what `util.format` cost the ordinary `console.log` that
// never captures anything, which is the wrong way round.
static void out_put_slow(const char *p, size_t n) {
  if (capturing) {
    tsi_buf_put(&capture, cbuf, clen);
    clen = 0;
    tsi_buf_put(&capture, p, n);
    return;
  }
  console_flush();
  if (n >= TS_LINE_CAP) {
    tsi_stdio_lock(ctarget);
    tsi_stdio_quiet(ctarget, p, n);
    tsi_stdio_unlock(ctarget);
    return;
  }
  tsi_copy_small(cbuf, p, n);
  clen = n;
}

static inline void out_put(const char *p, size_t n) {
  if (clen + n <= TS_LINE_CAP) {
    tsi_copy_small(cbuf + clen, p, n);
    clen += n;
    return;
  }
  out_put_slow(p, n);
}

// One byte, which is what a separator and a newline are. `tsi_copy_small`
// writes `o[0]`, `o[n >> 1]` and `o[n - 1]` for a short run, so for a single
// character it stored the same address three times, once per argument on
// every line.
static inline void out_byte(char ch) {
  if (clen < TS_LINE_CAP) {
    cbuf[clen++] = ch;
    return;
  }
  out_put_slow(&ch, 1);
}

// Defined with the rest of the console surface below; a line's indentation is
// written by `begin`, which is above it.
static void put_indent(void);

// One `console_now` per line rather than two, and no indentation work at all
// outside a group: `put_indent` used to be called unconditionally and resolve
// the console again to find a depth that is almost always zero.
void ts_log_begin(void) {
  log_first = 1;
  TsConsole *c = console_now();
  ctarget = c->out;
  if (c->group_depth) put_indent();
}
void ts_err_begin(void) {
  log_first = 1;
  TsConsole *c = console_now();
  ctarget = c->err;
  if (c->group_depth) put_indent();
}
void ts_log_end(void) {
  if (capturing) return;
  out_byte('\n');
  console_flush();
}
void ts_err_end(void) { ts_log_end(); }

// `util.format` builds its answer in the same buffer a line is built in, so
// the writing path does not have to know which it is doing. What differs is
// only the end: a line is flushed to a descriptor and a format is taken as a
// string.
void ts_fmt_begin(void) {
  console_flush();
  capturing = 1;
  log_first = 1;
  clen = 0;
  tsi_buf_reset(&capture);
}

TsString *ts_fmt_end(void) {
  capturing = 0;
  // Everything past the first 8 KB spilled to the heap, which almost nothing
  // does; the rest is still in the line buffer.
  size_t n = capture.len + clen;
  char *bytes = tsi_bump_k(n + 1, TS_K_STR_DATA);
  if (capture.len) memcpy(bytes, capture.data, capture.len);
  memcpy(bytes + capture.len, cbuf, clen);
  // A format's pieces meet, and a seam may be the two halves of a pair.
  const int64_t len = tsi_wtf8_canon(bytes, (int64_t)n);
  bytes[len] = 0;
  clen = 0;
  tsi_buf_reset(&capture);
  return tsi_str_from_buf(bytes, n + 1, len, u16_len_of(bytes, len));
}

static void sep(void) {
  if (!log_first) out_byte(' ');
  log_first = 0;
}

// A line leaves as UTF-8, and a format being captured stays the string it is
// becoming, lone surrogates and all.
void ts_log_str(TsString *s) {
  // A `String` object prints as the inspector writes one, at any depth.
  if (ts_string_is_object(s)) {
    TsString *shown = tsi_inspect_str(s);
    sep();
    out_put(capturing ? ts_str_flatten(shown) : tsi_utf8(shown), (size_t)shown->len);
    ts_str_drop(shown);
    return;
  }
  sep();
  out_put(capturing ? ts_str_flatten(s) : tsi_utf8(s), (size_t)s->len);
}

void ts_log_num(double x) {
  sep();
  // `console.log(-0)` shows the sign; `String(-0)` does not. Both are JS.
  if (x == 0 && signbit(x)) {
    out_put("-0", 2);
    return;
  }
  // Into a stack buffer rather than through `ts_num_to_str`, which allocates a
  // `TsString` the caller has no way to release: printing is not a value the
  // program holds, so every number logged leaked a header and its bytes. 32 is
  // enough for every double, which is what `tsi_num_to_buf` documents.
  char buf[32];
  int64_t n = tsi_num_to_buf(x, buf);
  out_put(buf, (size_t)n);
}

// The substituted half of a format string, which owes no separator: `%s`
// glues to whatever text is either side of it.
void ts_log_raw(TsString *s) {
  log_first = 0;
  out_put(capturing ? ts_str_flatten(s) : tsi_utf8(s), (size_t)s->len);
}

void ts_log_raw_num(double x) {
  log_first = 0;
  if (x == 0 && signbit(x)) {
    out_put("-0", 2);
    return;
  }
  char buf[32];
  int64_t n = tsi_num_to_buf(x, buf);
  out_put(buf, (size_t)n);
}

// `%i` is `parseInt` of the number's own text: its digits up to the point
// or the exponent, so 1e21 is 1, 5e-7 is 5, Infinity is `NaN`, and a
// negative fraction keeps its sign on a zero.
void ts_log_raw_int(double x) {
  char buf[40];
  const int64_t n = tsi_num_to_buf(x, buf);
  buf[n] = 0;
  int64_t end = buf[0] == '-' ? 1 : 0;
  while (end < n && buf[end] >= '0' && buf[end] <= '9') end++;
  if (end == (buf[0] == '-' ? 1 : 0)) {
    ts_log_raw_num((double)NAN);
    return;
  }
  buf[end] = 0;
  ts_log_raw_num(strtod(buf, NULL));
}

// `%f` is `parseFloat` of the number's text, which is the number again but
// for a negative zero, whose text is "0".
void ts_log_raw_float(double x) { ts_log_raw_num(x == 0 ? 0.0 : x); }

void ts_log_raw_i64(int64_t v) {
  log_first = 0;
  char buf[24];
  int64_t n = tsi_int_to_buf(v, buf);
  out_put(buf, (size_t)n);
}

void ts_log_raw_bool(int32_t b) {
  log_first = 0;
  out_put(b ? "true" : "false", b ? 4u : 5u);
}

// A format string the program built rather than wrote, or one that arrived
// through a spread, stepped a placeholder at a time as its arguments are
// written: node's own scan, which the compiler runs over a literal while
// compiling. The first value written decides: a string is the format, and
// anything else makes the line plain. A stack, because a value being written
// may run code that formats a line of its own.
enum { FMT_FIRST, FMT_SCAN, FMT_PLAIN, FMT_DONE };

typedef struct {
  TsString *fmt;
  const char *s;
  int64_t len, at, last, left;
  int32_t state;
} FmtCursor;

static _Thread_local FmtCursor *fmt_stack;
static _Thread_local int32_t fmt_depth, fmt_cap;

static void fmt_write(const FmtCursor *c, int64_t from, int64_t to) {
  log_first = 0;
  if (to > from) out_put(c->s + from, (size_t)(to - from));
}

// What is left of the string once the arguments have run out or it has no
// placeholder left: `%%` is one `%` and the rest is text, and whatever comes
// after it is separated from it by a space, as node joins the arguments the
// format did not take.
static void fmt_rest(FmtCursor *c) {
  while (c->at + 1 < c->len) {
    if (c->s[c->at] != '%') {
      c->at++;
      continue;
    }
    if (c->s[c->at + 1] == '%') {
      fmt_write(c, c->last, c->at + 1);
      c->last = c->at + 2;
    }
    c->at += 2;
  }
  fmt_write(c, c->last, c->len);
  c->state = FMT_DONE;
}

void ts_fmt_start(double total) {
  if (fmt_depth == fmt_cap) {
    fmt_cap = fmt_cap ? fmt_cap * 2 : 4;
    FmtCursor *grown = realloc(fmt_stack, (size_t)fmt_cap * sizeof *fmt_stack);
    if (!grown) trap("out of memory formatting a line");
    fmt_stack = grown;
  }
  fmt_stack[fmt_depth++] = (FmtCursor){.left = (int64_t)total, .state = FMT_FIRST};
}

// The placeholder the next argument meets: its letter, or zero where it is
// written as a plain argument.
double ts_fmt_next(void) {
  FmtCursor *c = &fmt_stack[fmt_depth - 1];
  c->left--;
  if (c->state == FMT_FIRST) {
    c->state = FMT_PLAIN;
    return 0;
  }
  if (c->state != FMT_SCAN) return 0;
  while (c->at + 1 < c->len) {
    if (c->s[c->at] != '%') {
      c->at++;
      continue;
    }
    const char next = c->s[c->at + 1];
    switch (next) {
      case 's': case 'd': case 'i': case 'f': case 'j': case 'o': case 'O': case 'c':
        fmt_write(c, c->last, c->at);
        c->at += 2;
        c->last = c->at;
        return next;
      case '%':
        fmt_write(c, c->last, c->at + 1);
        c->last = c->at + 2;
        break;
      default: break;
    }
    c->at += 2;
  }
  fmt_rest(c);
  return 0;
}

// A string argument, which is the format where it comes first; -1 then, and
// nothing is written for it. A format with nothing after it is written as it
// is, `%%` and all, as node answers a lone string.
double ts_fmt_next_str(TsString *s) {
  FmtCursor *c = &fmt_stack[fmt_depth - 1];
  // A `String` object first is an object, which node prints rather than
  // reading as the format.
  if (c->state != FMT_FIRST || ts_string_is_object(s)) return ts_fmt_next();
  c->left--;
  ts_str_dup(s);
  c->fmt = s;
  c->s = capturing ? ts_str_flatten(s) : tsi_utf8(s);
  c->len = s->len;
  if (c->left == 0) {
    sep();
    out_put(c->s, (size_t)c->len);
    c->state = FMT_DONE;
  } else {
    c->state = FMT_SCAN;
  }
  return -1;
}

void ts_fmt_close(void) {
  FmtCursor *c = &fmt_stack[--fmt_depth];
  if (c->state == FMT_SCAN) fmt_rest(c);
  if (c->fmt) ts_str_drop(c->fmt);
}

void ts_log_int(int64_t v) {
  char buf[24];
  int64_t n = tsi_int_to_buf(v, buf);
  sep();
  out_put(buf, (size_t)n);
}

void ts_log_bool(int32_t b) {
  sep();
  out_put(b ? "true" : "false", b ? 4u : 5u);
}

// ------------------------------------------------------- console: the rest
//
// `group` indents everything printed until `groupEnd`, on both streams, which
// is why the indent is written by `begin` rather than by the group call. Node's
// default width is two and the constructor's `groupIndentation` is what changes
// it.

void ts_console_group(void) { console_now()->group_depth++; }
void ts_console_group_end(void) {
  TsConsole *c = console_now();
  if (c->group_depth > 0) c->group_depth--;
}
void ts_console_indent_width(double n) {
  TsConsole *c = console_now();
  c->group_width = (int32_t)n;
  if (c->group_width < 0) c->group_width = 0;
}

static void put_indent(void) {
  // A captured line is a value rather than output, so it carries no group
  // indentation: `util.format` answers the same string inside a group as out.
  if (capturing) return;
  static const char spaces[] = "                                ";
  const int64_t width = (int64_t)sizeof spaces - 1;
  TsConsole *c = console_now();
  int64_t n = (int64_t)c->group_depth * c->group_width;
  while (n > 0) {
    size_t k = n > width ? (size_t)width : (size_t)n;
    out_put(spaces, k);
    n -= (int64_t)k;
  }
}

// `count` and `time` are keyed by a label, and a program uses a handful. A
// linear scan over a few entries beats hashing them, and the labels are almost
// always literals so the comparison is a length check that fails immediately.
typedef struct {
  char *name;
  size_t n;
  int64_t count;
  int64_t start_ns;
  int timing;
} Label;

// A worker's console is its own, as node's is: its counts and timers start
// fresh and are not the main thread's.
static _Thread_local Label *labels;
static _Thread_local size_t nlabels, caplabels;

static void labels_finish(void) {
  for (size_t i = 0; i < nlabels; i++) free(labels[i].name);
  free(labels);
  labels = NULL;
  nlabels = caplabels = 0;
}

static int64_t mono_ns(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static Label *label_find(const char *d, size_t n, int create) {
  for (size_t i = 0; i < nlabels; i++) {
    if (labels[i].n == n && memcmp(labels[i].name, d, n) == 0) return &labels[i];
  }
  if (!create) return NULL;
  if (nlabels == caplabels) {
    if (!caplabels) tsi_thread_finisher(labels_finish);
    caplabels = caplabels ? caplabels * 2 : 8;
    Label *grown = realloc(labels, caplabels * sizeof(Label));
    if (!grown) trap("out of memory tracking a console label");
    labels = grown;
  }
  Label *l = &labels[nlabels++];
  l->name = malloc(n + 1);
  if (!l->name) trap("out of memory tracking a console label");
  memcpy(l->name, d, n);
  l->name[n] = 0;
  l->n = n;
  l->count = 0;
  l->start_ns = 0;
  l->timing = 0;
  return l;
}

// `label: value`, which is the one line shape `count` and `timeEnd` share.
static void log_labelled(const char *d, size_t n, const char *val, size_t vn) {
  ts_log_begin();
  out_put(d, n);
  out_put(": ", 2);
  out_put(val, vn);
  ts_log_end();
}

void ts_console_count(TsString *label) {
  const char *d = ts_str_flatten(label);
  Label *l = label_find(d, (size_t)label->len, 1);
  l->count++;
  char buf[24];
  int64_t k = tsi_int_to_buf(l->count, buf);
  log_labelled(d, (size_t)label->len, buf, (size_t)k);
}

void ts_console_count_reset(TsString *label) {
  const char *d = ts_str_flatten(label);
  Label *l = label_find(d, (size_t)label->len, 0);
  if (l) l->count = 0;
}

void ts_console_time(TsString *label) {
  const char *d = ts_str_flatten(label);
  Label *l = label_find(d, (size_t)label->len, 1);
  // A second `console.time` with the same label is a warning in node and does
  // not restart the clock.
  if (l->timing) return;
  l->timing = 1;
  l->start_ns = mono_ns();
}

// node's `formatTime`, which changes unit rather than scaling: milliseconds
// under a second, seconds under a minute, and `m:ss.mmm` past that.
static size_t format_time(double ms, char *out) {
  char *o = out;
  if (ms >= 60000.0) {
    int64_t total = (int64_t)ms;
    int64_t hours = total / 3600000;
    int64_t rest = total % 3600000;
    int64_t minutes = rest / 60000;
    double seconds = (double)(rest % 60000) / 1000.0;
    char sbuf[32];
    int k = snprintf(sbuf, sizeof sbuf, "%.3f", seconds);
    const char *dot = memchr(sbuf, '.', (size_t)k);
    size_t whole = dot ? (size_t)(dot - sbuf) : (size_t)k;
    if (hours != 0) {
      o += snprintf(o, 48, "%lld:%02lld:", (long long)hours, (long long)minutes);
    } else {
      o += snprintf(o, 48, "%lld:", (long long)minutes);
    }
    if (whole < 2) *o++ = '0';
    memcpy(o, sbuf, (size_t)k);
    o += k;
    const char *tail = hours != 0 ? " (h:mm:ss.mmm)" : " (m:ss.mmm)";
    size_t tn = strlen(tail);
    memcpy(o, tail, tn);
    o += tn;
    return (size_t)(o - out);
  }
  if (ms >= 1000.0) {
    o += snprintf(o, 32, "%.3fs", ms / 1000.0);
    return (size_t)(o - out);
  }
  // `Number(ms.toFixed(3))` in node, which drops the zeros `toFixed` added.
  char b[32];
  int k = snprintf(b, sizeof b, "%.3f", ms);
  while (k > 1 && b[k - 1] == '0') k--;
  if (k > 1 && b[k - 1] == '.') k--;
  memcpy(o, b, (size_t)k);
  o += k;
  memcpy(o, "ms", 2);
  o += 2;
  return (size_t)(o - out);
}

// `keep` is what separates `timeLog` from `timeEnd`.
static void time_report(TsString *label, int keep) {
  const char *d = ts_str_flatten(label);
  Label *l = label_find(d, (size_t)label->len, 0);
  if (!l || !l->timing) {
    // node reports this through `process.emitWarning`, which prefixes the
    // process id and adds the line about `--trace-warnings`. Neither is
    // comparable between runs, so no test pins them; what is matched is the
    // text a person reads.
    char head[32];
    int hn = snprintf(head, sizeof head, "(node:%lld) ", (long long)getpid());
    ts_err_begin();
    out_put(head, (size_t)hn);
    out_put("Warning: No such label '", 24);
    out_put(d, (size_t)label->len);
    out_put("' for console.timeEnd()", 23);
    ts_err_end();
    ts_err_begin();
    out_put("(Use `node --trace-warnings ...` to show where the warning was created)", 71);
    ts_err_end();
    return;
  }
  double ms = (double)(mono_ns() - l->start_ns) / 1e6;
  char buf[64];
  size_t n = format_time(ms, buf);
  log_labelled(d, (size_t)label->len, buf, n);
  if (!keep) l->timing = 0;
}

void ts_console_time_end(TsString *label) { time_report(label, 0); }
void ts_console_time_log(TsString *label) { time_report(label, 1); }

// Only a terminal can be cleared, which is what node checks too: to a pipe or
// a file this writes nothing rather than escape sequences nobody asked for.
void ts_console_clear(void) {
  const char *term = getenv("TERM");
  if (!isatty(1) || (term && strcmp(term, "dumb") == 0)) return;
  ctarget = console_now()->out;
  out_put("\x1b[1;1H\x1b[0J", 10);
  console_flush();
}

// ------------------------------------------------------------ node surface

static TsArray *argv_cache = NULL;
static TsMap *env_cache = NULL;
extern char **environ;

void ts_init_argv(int argc, char **argv) {
  setlocale(LC_ALL, "");
  // A program that keeps running has to have already printed what it printed.
  //
  // libc block-buffers anything that is not a terminal, so a server that wrote
  // its port and then served for an hour showed nothing for that hour: the
  // line sat in a buffer nothing was going to flush. Every example here exits
  // promptly, which flushes, so this was invisible until something did not.
  //
  // Node writes stdout through on every `console.log`, to a pipe and to a file
  // alike, so a line is on the other side by the time the next statement runs.
  // Matching that costs a write syscall per line where the destination is not
  // a terminal, which is the same thing node pays, and the alternative is
  // output whose arrival depends on how much of it there has been.
  // `console.log` no longer goes through stdio, but anything else the
  // runtime prints still does, and a program that mixes them wants them in
  // order.
  setvbuf(stdout, NULL, _IOLBF, 0);
#ifndef __wasi__
  // Node ignores `SIGPIPE`, so a write to a pipe whose reader has gone fails
  // with `EPIPE` and reaches the stream's `error` event, where the default
  // disposition killed the program with status 141 before it could.
  signal(SIGPIPE, SIG_IGN);
#endif
  argv_cache = ts_array_new(TS_PTR, 0, &ts_elem_str);
  argv_cache->rc = TS_RC_PERSISTENT;
  // process.argv[0] is the executable and [1] is the script; a compiled
  // binary has no script, so the executable is repeated to keep the familiar
  // "user arguments start at index 2" shape.
  // Persistent like the array: every thread reads `process.argv`, and a
  // string a worker counts with the thread-local encoding the main thread
  // made it in is a count two threads write at once. That corrupted one of
  // these strings in a compiled checker every few runs.
  for (int i = 0; i < argc + 1; i++) {
    TsString *s = ts_str_new_lit(i == 0 ? argv[0] : argv[i - 1]);
    s->rc = TS_RC_PERSISTENT;
    ts_store_ptr(ts_array_push_slot(argv_cache), s);
  }
}

TsArray *ts_argv(void) {
  if (!argv_cache) {
    argv_cache = ts_array_new(TS_PTR, 0, &ts_elem_str);
    argv_cache->rc = TS_RC_PERSISTENT;
  }
  return argv_cache;
}

TsMap *ts_env(void) {
  if (env_cache) return env_cache;
  env_cache = ts_map_new(1, NULL, NULL);
  tsi_map_persist(env_cache);
  for (char **e = environ; e && *e; e++) {
    const char *eq = strchr(*e, '=');
    if (!eq) continue;
    int64_t kn = eq - *e;
    char *kb = bump((size_t)kn + 1);
    memcpy(kb, *e, (size_t)kn);
    kb[kn] = 0;
    // Persistent, for the reason `process.argv`'s are.
    TsString *k = tsi_str_alloc(kb, kn);
    TsString *v = ts_str_new_lit(eq + 1);
    k->rc = TS_RC_PERSISTENT;
    v->rc = TS_RC_PERSISTENT;
    uint64_t *slot = ts_map_insert(env_cache, 0, k);
    *slot = tsi_ptr_word(v);
  }
  return env_cache;
}

// One name out of `process.env` as the program has it now, borrowed, or NULL
// where it is not there.
//
// The table and not `getenv`, for a runtime rule node writes over
// `process.env`: an assignment there goes into the table and never reaches
// the C environment, so a program that sets `NO_COLOR` for itself has to be
// read from where it wrote. A program that never asked for the table cannot
// have written to it, and is answered without one being built.
const char *tsi_env_text(const char *name) {
  if (!env_cache) return getenv(name);
  const int64_t n = (int64_t)strlen(name);
  TsString key = {
      .rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = n, .data = name, .u16len = n};
  const uint64_t *slot = ts_map_slot_str(env_cache, &key);
  if (!slot) return NULL;
  TsString *value = tsi_word_ptr(*slot);
  return value ? tsi_cstr(value) : NULL;
}

TsString *ts_cwd(void) {
  char buf[4096];
  if (!getcwd(buf, sizeof buf)) return ts_str_new_lit("");
  return ts_str_new_lit(buf);
}

// Made once: the platform cannot change under a running process, and a server
// that reads `process.platform` per request used to allocate five bytes for it
// per request. Persistent, so handing it out costs nothing and releasing it
// does nothing.
TsString *ts_platform(void) {
  static TsString *slot = NULL;
  if (!slot) {
#if defined(__APPLE__)
    slot = ts_str_new_lit("darwin");
#elif defined(_WIN32)
    slot = ts_str_new_lit("win32");
#elif defined(__wasi__)
    // Not one of node's, node never running as a module; a program that
    // branches on the platform gets the name of the one it is on.
    slot = ts_str_new_lit("wasi");
#else
    slot = ts_str_new_lit("linux");
#endif
    slot->rc = TS_RC_PERSISTENT;
  }
  return slot;
}



// ------------------------------------------------------------------ process
//
// What node exposes on the `process` object beyond the argument vector, the
// environment and the standard descriptors, all of which are above.

// The executable this program is, which node answers from `uv_exepath`.
// `/proc/self/exe` on Linux and `_NSGetExecutablePath` on Darwin, with argv[0]
// behind both: a program run through a path the kernel cannot answer for
// still has the name it was invoked by.
TsString *ts_exec_path(void) {
  char buf[4096];
#if defined(__APPLE__)
  uint32_t n = sizeof buf;
  if (_NSGetExecutablePath(buf, &n) == 0) {
    char real[4096];
    if (realpath(buf, real)) return ts_str_new_lit(real);
    return ts_str_new_lit(buf);
  }
#else
  ssize_t n = readlink("/proc/self/exe", buf, sizeof buf - 1);
  if (n > 0) {
    buf[n] = 0;
    return ts_str_new_lit(buf);
  }
#endif
  TsArray *av = ts_argv();
  if (av->len > 0) {
    TsString *s = ts_load_ptr(av->data);
    ts_str_dup(s);
    return s;
  }
  return ts_str_new_lit("");
}

// `process.argv0`, which is the name the program was invoked by rather than
// the path it resolved to. `ts_init_argv` repeated argv[0] into slot 1, so
// slot 0 is still the original.
TsString *ts_argv0(void) {
  TsArray *av = ts_argv();
  if (av->len == 0) return ts_str_new_lit("");
  TsString *s = ts_load_ptr(av->data);
  ts_str_dup(s);
  return s;
}

// node's own `execArgv` is the flags given to the node binary, and a compiled
// program has none: everything on the command line is the program's own and is
// already in `argv`.
TsArray *ts_exec_argv(void) {
  return ts_array_new(TS_PTR, 0, &ts_elem_str);
}

// `process.title`, which node initialises to the executable's base name and
// lets a program change. The stored one is what a later read answers; changing
// what `ps` shows means rewriting argv in place, which is not something a
// program can observe from inside itself.
static TsString *title_cache = NULL;

TsString *ts_title(void) {
  if (!title_cache) {
    TsString *p = ts_exec_path();
    const char *d = tsi_cstr(p);
    const char *slash = strrchr(d, '/');
    title_cache = ts_str_new_lit(slash ? slash + 1 : d);
    title_cache->rc = TS_RC_PERSISTENT;
    ts_str_drop(p);
  }
  ts_str_dup(title_cache);
  return title_cache;
}

// The bytes are copied rather than the pointer kept: what the caller passed is
// borrowed, and a substring view of a larger string would otherwise be held
// alive for the life of the process by a title nobody reads.
void ts_set_title(TsString *t) {
  title_cache = ts_str_new_lit(tsi_cstr(t));
  title_cache->rc = TS_RC_PERSISTENT;
}

// glibc stopped caching `getpid` in 2.25, so both of these are a syscall every
// time they are read. Node's are plain number properties set once at start-up,
// so reading one in a loop costs nothing there; caching here is what makes the
// two the same read rather than the same answer at a different price.
double ts_pid(void) {
  static double cached = 0;
  if (cached == 0) cached = (double)getpid();
  return cached;
}

double ts_ppid(void) {
  static double cached = 0;
#ifdef __wasi__
  // A module has no parent it can name; the emulated `getpid` answers 42
  // and this answers the process nothing is above.
  cached = 1;
#else
  if (cached == 0) cached = (double)getppid();
#endif
  return cached;
}
#ifdef __wasi__
// WASI has no users and no groups: a module runs as whoever instantiated it
// and cannot ask. The getters answer as a process with no identity would,
// and the setters refuse the way node's do on a platform without them.
double ts_getuid(void) { return 0; }
double ts_geteuid(void) { return 0; }
double ts_getgid(void) { return 0; }
double ts_getegid(void) { return 0; }
TsArray *ts_getgroups(void) { return ts_array_new(8, 0, NULL); }
[[noreturn]] void ts_proc_setid(int64_t which, double id, TsString *name) {
  (void)which;
  (void)id;
  (void)name;
  tsi_throw_named("Error", "ENOSYS, WASI has no user identity to set");
}
[[noreturn]] void ts_proc_setgroups(TsArray *ids) {
  (void)ids;
  tsi_throw_named("Error", "ENOSYS, WASI has no user identity to set");
}
[[noreturn]] void ts_proc_initgroups(double uid, TsString *user, double gid, TsString *group) {
  (void)uid;
  (void)user;
  (void)gid;
  (void)group;
  tsi_throw_named("Error", "ENOSYS, WASI has no user identity to set");
}
#else
double ts_getuid(void) { return (double)getuid(); }
double ts_geteuid(void) { return (double)geteuid(); }
double ts_getgid(void) { return (double)getgid(); }
double ts_getegid(void) { return (double)getegid(); }

TsArray *ts_getgroups(void) {
  gid_t gids[NGROUPS_MAX];
  int n = getgroups(NGROUPS_MAX, gids);
  if (n < 0) n = 0;
  TsArray *out = ts_array_new(8, n, NULL);
  for (int i = 0; i < n; i++) {
    double d = (double)gids[i];
    memcpy(out->data + i * 8, &d, 8);
  }
  return out;
}

// ------------------------------------------------------- the credentials
//
// Which of the four `ts_proc_setid` is setting. The compiler passes the
// constant, so four members are one helper and one syscall each.
enum { TS_ID_UID, TS_ID_EUID, TS_ID_GID, TS_ID_EGID };

// What node throws when one of these fails, which is not what a failed `fs`
// call throws: `EPERM, Operation not permitted` is the code from libuv's table
// and the text from `strerror`, where an `fs` error is both from libuv's.
[[noreturn]] static void cred_fail(int err) {
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  (void)text;
  char msg[256];
  snprintf(msg, sizeof msg, "%s, %s", code, strerror(err));
  tsi_throw_named("Error", msg);
}

// A user or a group named rather than numbered. Node looks the name up and
// says which kind of identifier it could not find, so an unknown one is its
// own message rather than the syscall's.
static uid_t uid_of_name(TsString *name) {
  const char *n = tsi_cstr(name);
  struct passwd pw;
  struct passwd *out = NULL;
  char buf[4096];
  if (getpwnam_r(n, &pw, buf, sizeof buf, &out) != 0 || !out) {
    char msg[4200];
    snprintf(msg, sizeof msg, "User identifier does not exist: %s", n);
    tsi_throw_named("Error", msg);
  }
  return out->pw_uid;
}

static gid_t gid_of_name(TsString *name) {
  const char *n = tsi_cstr(name);
  struct group gr;
  struct group *out = NULL;
  char buf[4096];
  if (getgrnam_r(n, &gr, buf, sizeof buf, &out) != 0 || !out) {
    char msg[4200];
    snprintf(msg, sizeof msg, "Group identifier does not exist: %s", n);
    tsi_throw_named("Error", msg);
  }
  return out->gr_gid;
}

// `name` is null where the program wrote a number, which is the whole
// difference between the two forms node accepts.
void ts_proc_setid(int64_t which, double id, TsString *name) {
  int ok;
  if (which == TS_ID_UID || which == TS_ID_EUID) {
    uid_t u = name ? uid_of_name(name) : (uid_t)id;
    ok = which == TS_ID_UID ? setuid(u) == 0 : seteuid(u) == 0;
  } else {
    gid_t g = name ? gid_of_name(name) : (gid_t)id;
    ok = which == TS_ID_GID ? setgid(g) == 0 : setegid(g) == 0;
  }
  if (!ok) cred_fail(errno);
}

void ts_proc_setgroups(TsArray *ids) {
  int64_t n = ids ? ids->len : 0;
  if (n > NGROUPS_MAX) n = NGROUPS_MAX;
  gid_t gids[NGROUPS_MAX];
  for (int64_t i = 0; i < n; i++) {
    double d;
    memcpy(&d, ids->data + i * ids->elem_size, sizeof d);
    gids[i] = (gid_t)d;
  }
  if (setgroups((size_t)n, gids) != 0) cred_fail(errno);
}

// `initgroups(user, extraGroup)`. The user is a name to the syscall, so a
// number is looked up first; the group is a number to it, so a name is.
void ts_proc_initgroups(double uid, TsString *user, double gid,
                        TsString *group) {
  char name[256];
  if (user) {
    snprintf(name, sizeof name, "%s", tsi_cstr(user));
  } else {
    struct passwd pw;
    struct passwd *out = NULL;
    char buf[4096];
    if (getpwuid_r((uid_t)uid, &pw, buf, sizeof buf, &out) != 0 || !out) {
      char msg[128];
      snprintf(msg, sizeof msg, "User identifier does not exist: %d", (int)uid);
      tsi_throw_named("Error", msg);
    }
    snprintf(name, sizeof name, "%s", out->pw_name);
  }
  gid_t g = group ? gid_of_name(group) : (gid_t)gid;
#if defined(__APPLE__)
  // Darwin's `initgroups` takes the group as an `int`.
  if (initgroups(name, (int)g) != 0) cred_fail(errno);
#else
  if (initgroups(name, g) != 0) cred_fail(errno);
#endif
}
#endif

void ts_chdir(TsString *dir) {
  const char *p = tsi_cstr(dir);
  if (chdir(p) == 0) return;
  // node's own wording, which is libuv's error table rather than
  // `strerror`'s: `runtime/fs.c` is where the two are held together.
  // Node names where the process was as well as where it was sent.
  const int err = errno;
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  char from[4096];
  if (!getcwd(from, sizeof from)) from[0] = 0;
  char msg[8400];
  snprintf(msg, sizeof msg, "%s: %s, chdir '%s' -> '%s'", code, text, from, p);
  const TsSysCall call = {.syscall = "chdir", .path = from, .dest = p};
  tsi_throw_system(msg, err, &call);
}

// `umask()` reads and `umask(m)` sets, and reading is a set of what was already
// there: there is no syscall that only reads.
double ts_umask(double m, int64_t given) {
#ifdef __wasi__
  // WASI has no process mask: a `path_open` takes the mode it is given.
  // The default every Unix starts from is what is answered and remembered.
  static double mask = 022;
  double was = mask;
  if (given > 0) mask = m;
  return was;
#else
  if (given > 0) return (double)umask((mode_t)m);
  mode_t was = umask(0);
  umask(was);
  return (double)was;
#endif
}

// Seconds this process has been running, fractional, which is what node
// answers. The monotonic clock rather than the wall one, so setting the system
// time does not move it.
// When this process started, on both clocks, latched together before `main`.
//
// A constructor and not a lazy first call. Latching on first use made
// `performance.now()` answer nearly zero whenever it was first asked rather
// than milliseconds since the process began, and it latched the two clocks at
// two different moments, so `performance.timeOrigin + performance.now()` and
// `Date.now()` disagreed by however long the program had been running in
// between. Node reads both at startup and so does this.
static double t_mono_s;
static double t_wall_ms;

__attribute__((constructor)) static void tsi_clock_origin(void) {
  struct timespec m;
  struct timespec w;
  clock_gettime(CLOCK_MONOTONIC, &m);
  clock_gettime(CLOCK_REALTIME, &w);
  t_mono_s = (double)m.tv_sec + (double)m.tv_nsec / 1e9;
  t_wall_ms = (double)w.tv_sec * 1e3 + (double)w.tv_nsec / 1e6;
}

static double start_mono_s(void) {
  // A constructor in another translation unit may have asked first, which is
  // the one case the latch above has not run yet.
  if (t_mono_s == 0) tsi_clock_origin();
  return t_mono_s;
}

// The wall clock at the same instant, which is what `performance.timeOrigin`
// answers. Two clocks rather than one because they measure different things:
// the monotonic one cannot be moved by setting the system time and has no
// epoch, and the wall one has an epoch and can be moved. Node reads both once
// at startup for exactly this pair.
static double start_wall_ms(void) {
  if (t_wall_ms == 0) tsi_clock_origin();
  return t_wall_ms;
}

// The origin is taken before the reading and not after. Taken after, the first
// call sets `t0` from a clock read that happened *later* than its own, so
// `process.uptime()` answered a small negative number on the first call of a
// program that never asked twice.
double ts_process_uptime(void) {
  double t0 = start_mono_s();
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec + (double)ts.tv_nsec / 1e9 - t0;
}

// `performance.now()` and `performance.timeOrigin`, which are the same two
// readings in the units the Web timing standard gives them: milliseconds since
// the origin, and the origin itself as milliseconds since the epoch.
double ts_perf_now(void) { return ts_process_uptime() * 1e3; }

double ts_perf_time_origin(void) { return start_wall_ms(); }

// ---------------------------------------------- `eventLoopUtilization`
//
// Alphabetical, which is the layout order rather than node's enumeration
// order. `crates/ferrits/src/api/record.rs` carries the other one and `abi-check` compares
// the two.
typedef struct {
  double active;
  double idle;
  double utilization;
} TsRecElu;

// The three, from a span of idle time and a span of loop time. `utilization`
// is NaN over a span of nothing, which is node's answer and not zero: a loop
// that has not run has no fraction of itself to report, and
// `eventLoopUtilization(a, a)` is exactly that case.
static TsRecElu *elu_new(double idle, double total) {
  TsRecElu *r = ts_alloc((int64_t)sizeof *r);
  r->idle = idle;
  r->active = total - idle;
  r->utilization = total > 0.0 ? r->active / total
                               : (tsi_loop_running() ? (double)NAN : 0.0);
  return r;
}

// Node's three shapes at one name. With nothing, the whole of the loop so far;
// with one, what has happened since that reading; with two, the span between
// them, the later one first.
TsRecElu *ts_perf_elu(TsRecElu *since, TsRecElu *before) {
  // Before the loop has begun there is nothing to be a fraction of, and node
  // answers zeroes with a utilisation of zero rather than the NaN the division
  // would give. It is the same answer whatever it was handed, which is why
  // this is ahead of both branches.
  if (!tsi_loop_running()) return elu_new(0.0, 0.0);
  if (since && before) {
    double idle = since->idle - before->idle;
    double busy = since->active - before->active;
    return elu_new(idle, idle + busy);
  }
  double idle = tsi_loop_idle_ms();
  double total = tsi_loop_elapsed_ms();
  if (since) {
    idle -= since->idle;
    total -= since->idle + since->active;
  }
  return elu_new(idle, total);
}

typedef struct {
  double bootstrapComplete;
  double duration;
  TsString *entryType;
  double environment;
  double idleTime;
  double loopExit;
  double loopStart;
  TsString *name;
  double nodeStart;
  double startTime;
  double v8Start;
} TsRecNodeTiming;

typedef struct {
  TsRecElu *eventLoopUtilization;
  TsRecNodeTiming *nodeTiming;
  double timeOrigin;
} TsRecPerfJson;

TsRecNodeTiming *ts_perf_node_timing(const TsElemOps *ops) {
  (void)ops;
  TsRecNodeTiming *r = ts_alloc((int64_t)sizeof *r);
  r->name = ts_str_new_lit("node");
  r->entryType = ts_str_new_lit("node");
  r->startTime = 0.0;
  r->duration = ts_perf_now();
  r->nodeStart = 0.0;
  r->v8Start = 0.0;
  r->bootstrapComplete = 0.0;
  r->environment = 0.0;
  r->loopStart = tsi_loop_running() ? 0.0 : -1.0;
  r->loopExit = -1.0;
  r->idleTime = tsi_loop_running() ? tsi_loop_idle_ms() : 0.0;
  return r;
}

TsRecPerfJson *ts_perf_to_json(const TsElemOps *ops, const TsElemOps *nt_ops,
                               const TsElemOps *elu_ops) {
  (void)ops;
  (void)elu_ops;
  TsRecPerfJson *r = ts_alloc((int64_t)sizeof *r);
  r->nodeTiming = ts_perf_node_timing(nt_ops);
  r->timeOrigin = ts_perf_time_origin();
  r->eventLoopUtilization = ts_perf_elu(NULL, NULL);
  return r;
}

static void *uncaught_capture_cb = NULL;
static void **uncaught_aux_cbs = NULL;
static size_t uncaught_aux_len = 0;
static size_t uncaught_aux_cap = 0;

void ts_set_uncaught_capture(void *cb) {
  if (!cb || cb == tsi_null) {
    if (uncaught_capture_cb) {
      ts_closure_drop(uncaught_capture_cb);
      uncaught_capture_cb = NULL;
    }
    return;
  }
  if (uncaught_capture_cb) {
    tsi_throw_named("Error", "The uncaught exception capture callback has already been set");
  }
  ts_obj_dup(cb);
  uncaught_capture_cb = cb;
}

void ts_add_uncaught_capture(void *cb) {
  if (!cb || cb == tsi_null) {
    tsi_throw_named("TypeError", "The \"fn\" argument must be of type function");
  }
  if (uncaught_aux_len == uncaught_aux_cap) {
    size_t next = uncaught_aux_cap ? uncaught_aux_cap * 2 : 4;
    void **grown = realloc(uncaught_aux_cbs, next * sizeof(void *));
    if (!grown) trap("out of memory growing uncaught capture callbacks");
    uncaught_aux_cbs = grown;
    uncaught_aux_cap = next;
  }
  ts_obj_dup(cb);
  uncaught_aux_cbs[uncaught_aux_len++] = cb;
}

int32_t ts_has_uncaught_capture(void) {
  return uncaught_capture_cb != NULL ? 1 : 0;
}

#if !defined(__wasi__) && !defined(_WIN32)
static void execve_free_vec(char **vec) {
  if (!vec) return;
  for (size_t i = 0; vec[i]; i++) free(vec[i]);
  free(vec);
}

static char **execve_env_from_map(TsMap *env) {
  size_t cap = 16, len = 0;
  char **vec = malloc(cap * sizeof(char *));
  if (!vec) trap("out of memory building execve env");
  ts_map_walk_open(env);
  for (int64_t pos = ts_map_walk_next(env, 0); pos >= 0; pos = ts_map_walk_next(env, pos + 1)) {
    TsString **kp = ts_map_walk_ks(env, pos);
    uint64_t *vp = ts_map_walk_val(env, pos);
    if (!kp || !*kp || !vp) continue;
    TsString *k = *kp;
    TsString *v = tsi_word_ptr(*vp);
    if (!v || (void *)v == tsi_null) continue;
    const char *kb = tsi_cstr(k);
    const char *vb = tsi_cstr(v);
    if (memchr(kb, 0, (size_t)k->len) || memchr(vb, 0, (size_t)v->len)) {
      ts_map_walk_close(env);
      vec[len] = NULL;
      execve_free_vec(vec);
      tsi_throw_named("TypeError",
                      "The argument 'env' must be an object with string keys and values without null bytes");
    }
    if (len + 2 > cap) {
      cap *= 2;
      char **grown = realloc(vec, cap * sizeof(char *));
      if (!grown) {
        ts_map_walk_close(env);
        vec[len] = NULL;
        execve_free_vec(vec);
        trap("out of memory growing execve env");
      }
      vec = grown;
    }
    size_t kl = (size_t)k->len;
    size_t vl = (size_t)v->len;
    char *entry = malloc(kl + 1 + vl + 1);
    if (!entry) {
      ts_map_walk_close(env);
      vec[len] = NULL;
      execve_free_vec(vec);
      trap("out of memory building execve env entry");
    }
    memcpy(entry, kb, kl);
    entry[kl] = '=';
    memcpy(entry + kl + 1, vb, vl);
    entry[kl + 1 + vl] = '\0';
    vec[len++] = entry;
  }
  ts_map_walk_close(env);
  vec[len] = NULL;
  return vec;
}
#endif

[[noreturn]] void ts_execve(TsString *file, TsArray *args, TsMap *env) {
#if defined(__wasi__) || defined(_WIN32)
  (void)file;
  (void)args;
  (void)env;
  tsi_throw_named("Error", "process.execve is not available on this platform");
#else
  const char *path = tsi_cstr(file);
  if (memchr(path, 0, (size_t)file->len)) {
    tsi_throw_named("TypeError", "The argument 'file' must be a string without null bytes");
  }
  char **argv = NULL;
  if (args && (void *)args != tsi_null && args->len > 0) {
    argv = calloc((size_t)args->len + 1, sizeof(char *));
    if (!argv) trap("out of memory building execve argv");
    for (int64_t i = 0; i < args->len; i++) {
      TsString *s = ts_load_ptr(args->data + i * TS_PTR);
      const char *sb = s ? tsi_cstr(s) : "";
      if (s && memchr(sb, 0, (size_t)s->len)) {
        execve_free_vec(argv);
        tsi_throw_named("TypeError", "The argument 'args' must contain strings without null bytes");
      }
      argv[i] = strdup(sb);
      if (!argv[i]) {
        execve_free_vec(argv);
        trap("out of memory copying execve arg");
      }
    }
  } else {
    argv = calloc(2, sizeof(char *));
    if (!argv) trap("out of memory building execve argv");
    argv[0] = strdup(path);
    if (!argv[0]) {
      execve_free_vec(argv);
      trap("out of memory copying execve path");
    }
  }
  char **envp_owned = NULL;
  char *const *envp = environ;
  if (env && (void *)env != tsi_null) {
    envp_owned = execve_env_from_map(env);
    envp = envp_owned;
  } else if (env_cache) {
    envp_owned = execve_env_from_map(env_cache);
    envp = envp_owned;
  }
  (void)execve(path, argv, envp);
  int err = errno;
  char path_copy[4096];
  snprintf(path_copy, sizeof path_copy, "%s", path);
  execve_free_vec(argv);
  execve_free_vec(envp_owned);
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  char msg[4352];
  snprintf(msg, sizeof msg, "%s: %s, execve '%s'", code, text, path_copy);
  const TsSysCall call = {.syscall = "execve", .path = path_copy};
  tsi_throw_system(msg, err, &call);
#endif
}

// --------------------------------------------------------- the user timing
//
// `performance.mark` and `performance.measure`, and the buffer they go into.
//
// A `PerformanceEntry` is a counted object rather than a record for one
// reason: node prints `PerformanceMark { name: 'a', ... }` and a record here
// prints as a plain object, so a record would be a divergence in the one
// printing that shows it. A builtin type is refused by `console.log` instead,
// which is what `Dirent` already does and is the honest answer.
//
// The buffer is a singly linked list in the order the entries were made, and
// `getEntries` sorts a copy of it by `startTime`, which is what node answers:
// a measure takes its start mark's instant, so it comes out ahead of a mark
// made after that one.
enum { TS_PERF_MARK = 0, TS_PERF_MEASURE = 1, TS_PERF_RESOURCE = 2, TS_PERF_FUNCTION = 3 };

typedef struct TsPerfEntry {
  int32_t rc;
  int32_t kind;
  TsString *name;
  int32_t what;
  double start;
  double duration;
  struct TsPerfEntry *next;
} TsPerfEntry;

// Held by the buffer as well as by whatever the program kept, so an entry
// cleared while a program is still holding one stays alive.
// The thread's own timeline, as a worker's `performance` is in node.
static _Thread_local TsPerfEntry *perf_head;
static _Thread_local TsPerfEntry *perf_tail;
// W3C Resource Timing default buffer size (250), per-thread like the timeline.
static _Thread_local uint32_t perf_resource_buffer_size = 250;
static _Thread_local void *perf_buffer_full_cb = NULL;

void ts_perf_entry_drop(void *p);

static void perf_finish(void) {
  while (perf_head) {
    TsPerfEntry *e = perf_head;
    perf_head = e->next;
    e->next = NULL;
    ts_perf_entry_drop(e);
  }
  perf_tail = NULL;
  if (perf_buffer_full_cb) {
    ts_closure_drop(perf_buffer_full_cb);
    perf_buffer_full_cb = NULL;
  }
}

void ts_perf_entry_dup(void *p) {
  TsPerfEntry *e = p;
  if (!e || e->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (e->rc < 0) rc_fail("dup of a PerformanceEntry whose count is already negative", e);
  if (e->kind != TS_OBJ_PERF_ENTRY)
    rc_fail("dup of a PerformanceEntry with a corrupt kind, probably already freed", e);
#endif
  e->rc++;
}

void ts_perf_entry_drop(void *p) {
  TsPerfEntry *e = p;
  if (!e || e->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (e->rc < 0) rc_fail("drop of a PerformanceEntry whose count is already negative", e);
  if (e->kind != TS_OBJ_PERF_ENTRY)
    rc_fail("drop of a PerformanceEntry with a corrupt kind, probably already freed", e);
#endif
  if (--e->rc > 0) return;
  if (e->name) ts_str_drop(e->name);
  ts_free(e, (int64_t)sizeof(TsPerfEntry));
}

TS_ELEM_OPS(ts_elem_perf_entry, void, ts_perf_entry_dup, ts_perf_entry_drop);

static TsPerfEntry *perf_new(TsString *name, int what, double start,
                             double duration) {
  TsPerfEntry *e = ts_alloc((int64_t)sizeof(TsPerfEntry));
  memset(e, 0, sizeof *e);
  e->rc = 1;
  e->kind = TS_OBJ_PERF_ENTRY;
  if (name) ts_str_dup(name);
  e->name = name;
  e->what = what;
  e->start = start;
  e->duration = duration;
  if (what == TS_PERF_RESOURCE) {
    uint32_t count = 0;
    for (TsPerfEntry *cur = perf_head; cur; cur = cur->next) {
      if (cur->what == TS_PERF_RESOURCE) count++;
    }
    if (count >= perf_resource_buffer_size) {
      if (perf_buffer_full_cb) {
        TsClosureRef *c = perf_buffer_full_cb;
        ts_obj_dup(c);
        void (*fn)(void *, int64_t) = (void (*)(void *, int64_t))c->code;
        fn(c->env, 0);
        ts_closure_drop(c);
      }
      return e;
    }
  }
  // The buffer's own reference, given back by `clearMarks`, `clearMeasures`,
  // and `clearResourceTimings`.
  ts_perf_entry_dup(e);
  if (!perf_head) tsi_thread_finisher(perf_finish);
  if (perf_tail) perf_tail->next = e;
  else perf_head = e;
  perf_tail = e;
  return e;
}

TsString *ts_perf_entry_name(TsPerfEntry *e) {
  ts_str_dup(e->name);
  return e->name;
}

// `"mark"`, `"measure"`, or `"resource"`, which is what tells node's entry
// classes apart and is the only thing a program can ask about which it is.
TsString *ts_perf_entry_type(TsPerfEntry *e) {
  const char *s = e->what == TS_PERF_MEASURE    ? "measure"
                  : e->what == TS_PERF_RESOURCE ? "resource"
                  : e->what == TS_PERF_FUNCTION ? "function"
                                                : "mark";
  return ts_str_new_lit(s);
}

double ts_perf_entry_start(TsPerfEntry *e) { return e->start; }
double ts_perf_entry_duration(TsPerfEntry *e) { return e->duration; }

TsPerfEntry *ts_perf_mark(TsString *name) {
  return perf_new(name, TS_PERF_MARK, ts_perf_now(), 0.0);
}

// The last mark of that name, which is node's answer where a name was marked
// twice: `measure(m, "d")` after two `d`s takes the second.
static TsPerfEntry *perf_mark_named(TsString *name) {
  TsPerfEntry *found = NULL;
  for (TsPerfEntry *e = perf_head; e; e = e->next) {
    if (e->what == TS_PERF_MARK && ts_str_eq(e->name, name)) found = e;
  }
  return found;
}

// Node's words, and its `SyntaxError`: there being one `Error` class here, the
// name is what tells a program which it caught.
[[noreturn]] static void perf_no_mark(TsString *name) {
  char msg[512];
  snprintf(msg, sizeof msg, "The \"%s\" performance mark has not been set",
           tsi_cstr(name));
  tsi_throw_named("SyntaxError", msg);
}

// `measure(name)` spans the whole process, `measure(name, start)` from that
// mark until now, and `measure(name, start, end)` between the two. All three
// are node's.
TsPerfEntry *ts_perf_measure(TsString *name, TsString *from, TsString *to) {
  double start = 0.0;
  double end = ts_perf_now();
  if (from) {
    TsPerfEntry *a = perf_mark_named(from);
    if (!a) perf_no_mark(from);
    start = a->start;
  }
  if (to) {
    TsPerfEntry *b = perf_mark_named(to);
    if (!b) perf_no_mark(to);
    end = b->start;
  }
  return perf_new(name, TS_PERF_MEASURE, start, end - start);
}

// Whether an entry answers a `getEntries*` question. `-1` for the type is
// every type, and a null name is every name.
static int perf_wanted(const TsPerfEntry *e, TsString *name, int what) {
  if (what >= 0 && e->what != what) return 0;
  if (name && !ts_str_eq(e->name, name)) return 0;
  return 1;
}

// Sorted by `startTime`, which is what node answers rather than the order the
// entries were made in: a measure takes its start mark's instant, so it comes
// out ahead of a mark made after that one. Insertion sort over a list that is
// short by construction, and stable, so two entries at the same instant keep
// the order they were made in.
static TsArray *perf_collect(TsString *name, int what) {
  int64_t n = 0;
  for (TsPerfEntry *e = perf_head; e; e = e->next) {
    if (perf_wanted(e, name, what)) n++;
  }
  TsArray *out = ts_array_new(TS_PTR, n, &ts_elem_perf_entry);
  int64_t at = 0;
  for (TsPerfEntry *e = perf_head; e; e = e->next) {
    if (!perf_wanted(e, name, what)) continue;
    int64_t i = at;
    while (i > 0) {
      TsPerfEntry *before = ts_load_ptr(out->data + (i - 1) * TS_PTR);
      if (before->start <= e->start) break;
      ts_store_ptr(out->data + i * TS_PTR, before);
      i--;
    }
    ts_perf_entry_dup(e);
    ts_store_ptr(out->data + i * TS_PTR, e);
    at++;
  }
  return out;
}

TsArray *ts_perf_entries(void) { return perf_collect(NULL, -1); }

static int perf_type_of(const char *s) {
  if (strcmp(s, "mark") == 0) return TS_PERF_MARK;
  if (strcmp(s, "measure") == 0) return TS_PERF_MEASURE;
  if (strcmp(s, "resource") == 0) return TS_PERF_RESOURCE;
  if (strcmp(s, "function") == 0) return TS_PERF_FUNCTION;
  // A type node has and this does not is nothing rather than every mark.
  return -2;
}

TsArray *ts_perf_entries_by_name(TsString *name, TsString *type) {
  int what = type ? perf_type_of(tsi_cstr(type)) : -1;
  return perf_collect(name, what);
}

TsArray *ts_perf_entries_by_type(TsString *type) {
  return perf_collect(NULL, perf_type_of(tsi_cstr(type)));
}

// The buffer gives its reference back; whatever the program kept stays alive,
// which is node's behaviour too.
static void perf_clear(TsString *name, int what) {
  TsPerfEntry **link = &perf_head;
  perf_tail = NULL;
  while (*link) {
    TsPerfEntry *e = *link;
    if (perf_wanted(e, name, what)) {
      *link = e->next;
      e->next = NULL;
      ts_perf_entry_drop(e);
      continue;
    }
    perf_tail = e;
    link = &e->next;
  }
}

void ts_perf_clear_marks(TsString *name) { perf_clear(name, TS_PERF_MARK); }

void ts_perf_clear_measures(TsString *name) {
  perf_clear(name, TS_PERF_MEASURE);
}

void ts_perf_clear_resource_timings(TsString *name) {
  perf_clear(name, TS_PERF_RESOURCE);
}

// WebIDL `unsigned long` (ToUint32) conversion, matching Node's
// `converters['unsigned long']`: non-finite values map to 0 and finite values
// wrap modulo 2^32, updating the cap without discarding buffered entries.
void ts_perf_set_resource_timing_buffer_size(double max_size) {
  if (!isfinite(max_size) || max_size == 0.0) {
    perf_resource_buffer_size = 0;
    return;
  }
  double t = trunc(max_size);
  double m = fmod(t, 4294967296.0);
  if (m < 0.0) m += 4294967296.0;
  perf_resource_buffer_size = (uint32_t)m;
}

void *ts_perf_get_onbufferfull(void) {
  if (!perf_buffer_full_cb) return tsi_null;
  ts_obj_dup(perf_buffer_full_cb);
  return perf_buffer_full_cb;
}

void ts_perf_set_onbufferfull(void *cb) {
  if (perf_buffer_full_cb) {
    ts_closure_drop(perf_buffer_full_cb);
    perf_buffer_full_cb = NULL;
  }
  if (cb && cb != tsi_null) {
    ts_obj_dup(cb);
    perf_buffer_full_cb = cb;
    tsi_thread_finisher(perf_finish);
  }
}

TsPerfEntry *ts_perf_mark_resource(TsString *name, double start_time, double duration) {
  return perf_new(name, TS_PERF_RESOURCE, start_time, duration);
}

TsPerfEntry *ts_perf_record_function(TsString *name, double start_time, double duration) {
  // Per Node.js spec, `performance.timerify` emits a `function` entry to
  // observers without adding it to the global `getEntries()` buffer.
  TsPerfEntry *e = ts_alloc((int64_t)sizeof(TsPerfEntry));
  memset(e, 0, sizeof *e);
  e->rc = 1;
  e->kind = TS_OBJ_PERF_ENTRY;
  if (name) ts_str_dup(name);
  e->name = name;
  e->what = TS_PERF_FUNCTION;
  e->start = start_time;
  e->duration = duration;
  return e;
}

// `process.constrainedMemory()`: what the control group this process is in
// allows it, which is what a program sizing a cache inside a container has to
// read rather than the machine's own total.
//
// **Node answers `UINT64_MAX` where there is no limit, not zero.** Its own
// documentation says zero; the measurement says otherwise, on a cgroup whose
// `memory.max` reads `max`, and `18446744073709552000` is that number as a
// double. `systemd-run --user --scope -p MemoryMax=100M` makes a limited one
// to check the other half against, and node answers exactly what the file
// says there.
//
// Version 2 is what every current system has and is what was measured here.
// Version 1 is read verbatim as well: its file holds a sentinel of its own for
// unlimited rather than a word, so there is nothing to translate, and this
// machine has no v1 hierarchy to hold the reading against.
static double cgroup_limit(void) {
#ifdef __linux__
  FILE *f = fopen("/proc/self/cgroup", "r");
  if (!f) return 0;
  char line[4096];
  char path[4096];
  path[0] = 0;
  int v2 = 0;
  while (fgets(line, sizeof line, f)) {
    size_t n = strlen(line);
    while (n && (line[n - 1] == '\n' || line[n - 1] == '\r')) line[--n] = 0;
    // Version 2 is one line, `0::<path>`, and the name on disk carries
    // whatever escapes systemd put in it: the directory is spelled the same
    // way, so nothing is unescaped here.
    if (strncmp(line, "0::", 3) == 0) {
      snprintf(path, sizeof path, "/sys/fs/cgroup%s/memory.max", line + 3);
      v2 = 1;
      break;
    }
    // Version 1 is a line per controller, `<id>:<controllers>:<path>`.
    char *first = strchr(line, ':');
    if (!first) continue;
    char *second = strchr(first + 1, ':');
    if (!second) continue;
    *second = 0;
    if (strstr(first + 1, "memory")) {
      snprintf(path, sizeof path, "/sys/fs/cgroup/memory%s/memory.limit_in_bytes",
               second + 1);
    }
  }
  fclose(f);
  if (!path[0]) return 0;
  FILE *lim = fopen(path, "r");
  if (!lim) return 0;
  char value[64];
  char *got = fgets(value, sizeof value, lim);
  fclose(lim);
  if (!got) return 0;
  if (v2 && strncmp(value, "max", 3) == 0) return (double)UINT64_MAX;
  errno = 0;
  char *end = NULL;
  unsigned long long n = strtoull(value, &end, 10);
  if (errno || end == value) return 0;
  return (double)n;
#else
  // Darwin has no control groups, and node answers zero there.
  return 0;
#endif
}

double ts_constrained_memory(void) { return cgroup_limit(); }

// `tty.isatty`, which is the one member of `node:tty` that is not a stream.
// Node answers false for a descriptor that is not open at all rather than
// raising, which is what `isatty` already does.
int32_t ts_isatty(double fd) {
  if (!(fd >= 0) || fd > 2147483647.0) return 0;
  return isatty((int)fd) ? 1 : 0;
}

// The monotonic clock in nanoseconds, which `process.hrtime` splits into
// seconds and a remainder and `process.hrtime.bigint` answers whole. One read
// either way: taking the two halves from two reads would let a second tick
// between them.
int64_t ts_hrtime_ns(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

// `process.exitCode`, which is a number the program sets and the process exits
// with. `emit.rs` returns this from `main` only in a program that sets it, so
// nothing else pays for the read.
static double exit_code_slot = -1;

double ts_exit_code(void) {
  if (exit_code_slot < 0) return tsi_opt_num_absent();
  return exit_code_slot;
}

void ts_set_exit_code(double v) { exit_code_slot = v; }

int32_t ts_exit_status(void) {
  return exit_code_slot < 0 ? 0 : (int32_t)exit_code_slot;
}

// `process.exit(code)` sets `process.exitCode` first, so an `exit`
// listener reads it; with no code it exits with the one already set.
[[noreturn]] void ts_exit(double code, int32_t given) {
  if (given) ts_set_exit_code(code);
  int status = ts_exit_status();
  tsi_procsig_exit(status);
  exit(status);
}

// `process.abort()`: node raises `SIGABRT` so a core dump names the process
// that failed, which `exit(134)` would not.
[[noreturn]] void ts_abort(void) {
  fflush(NULL);
  abort();
}

// The signal names node accepts where a number is not written. Only the ones
// this platform has: a name it does not is what the error names.
int tsi_signal_number(const char *name);
int tsi_signal_number(const char *name) {
  static const struct { const char *n; int v; } table[] = {
    {"SIGHUP", SIGHUP},   {"SIGINT", SIGINT},   {"SIGQUIT", SIGQUIT},
    {"SIGILL", SIGILL},   {"SIGTRAP", SIGTRAP}, {"SIGABRT", SIGABRT},
    {"SIGIOT", SIGABRT},  {"SIGBUS", SIGBUS},   {"SIGFPE", SIGFPE},
    {"SIGKILL", SIGKILL}, {"SIGUSR1", SIGUSR1}, {"SIGSEGV", SIGSEGV},
    {"SIGUSR2", SIGUSR2}, {"SIGPIPE", SIGPIPE}, {"SIGALRM", SIGALRM},
    {"SIGTERM", SIGTERM}, {"SIGCHLD", SIGCHLD}, {"SIGCONT", SIGCONT},
    {"SIGSTOP", SIGSTOP}, {"SIGTSTP", SIGTSTP}, {"SIGTTIN", SIGTTIN},
    {"SIGTTOU", SIGTTOU}, {"SIGURG", SIGURG},   {"SIGXCPU", SIGXCPU},
    {"SIGXFSZ", SIGXFSZ}, {"SIGVTALRM", SIGVTALRM}, {"SIGPROF", SIGPROF},
    {"SIGWINCH", SIGWINCH}, {"SIGSYS", SIGSYS},
#ifdef SIGPWR
    {"SIGPWR", SIGPWR},
#endif
#ifdef SIGSTKFLT
    {"SIGSTKFLT", SIGSTKFLT},
#endif
#ifdef SIGINFO
    {"SIGINFO", SIGINFO},
#endif
#ifdef SIGEMT
    {"SIGEMT", SIGEMT},
#endif
    {"SIGIO", SIGIO},
  };
  for (size_t i = 0; i < sizeof table / sizeof *table; i++)
    if (!strcmp(table[i].n, name)) return table[i].v;
  return -1;
}

/// The signal as node takes it, `process.kill` and `subprocess.kill` alike:
/// a name, a number, or left off for `SIGTERM`. A number is sent as it is,
/// `0` asking only whether the process is there.
int tsi_signal_arg(void *sig);
int tsi_signal_arg(void *sig) {
  uintptr_t bits = (uintptr_t)sig;
  void *bare = (void *)(bits & ~(uintptr_t)7);
  if (!sig) return tsi_signal_number("SIGTERM");
  if (tsi_unknown_slot[bits & 7] == TSI_UNK_NUM) return (int)tsi_num_get(sig);
  if (tsi_unknown_slot[bits & 7] == TSI_UNK_STR) {
    const char *name = tsi_cstr((TsString *)bare);
    int n = tsi_signal_number(name);
    if (n < 0) {
      char buf[128];
      snprintf(buf, sizeof buf, "Unknown signal: %s", name);
      tsi_throw_named("TypeError", buf);
    }
    return n;
  }
  tsi_throw_named("TypeError", "The \"signal\" argument must be of type string or number");
  return -1;
}

#ifdef __wasi__
[[noreturn]]
#endif
void ts_kill(double pid, void *sig) {
  int n = tsi_signal_arg(sig);
#ifdef __wasi__
  // WASI has no signals and no other process to send one to. node under a
  // WASI host cannot either, so what is refused is refused by name.
  (void)pid;
  (void)n;
  const TsSysCall call = {.syscall = "kill"};
  tsi_throw_system("kill ESRCH", ESRCH, &call);
#else
  if (kill((pid_t)pid, n)) {
    // node's system error: `kill ESRCH`, with the code and the call on it,
    // which is how a program tells a dead process from one it may not signal.
    const int err = errno;
    const char *code;
    const char *text;
    tsi_uv_error(err, &code, &text);
    char msg[64];
    snprintf(msg, sizeof msg, "kill %s", code);
    const TsSysCall call = {.syscall = "kill"};
    tsi_throw_system(msg, err, &call);
  }
#endif
}

// ------------------------------------------------------------ process records

// Alphabetical, which is the layout order. `crates/ferrits/src/api/record.rs` carries node's
// enumeration order, which is not this.
typedef struct {
  double arrayBuffers;
  double external;
  double heapTotal;
  double heapUsed;
  double rss;
} TsRecMemoryUsage;

typedef struct {
  double system;
  double user;
} TsRecCpuUsage;

typedef struct {
  double fsRead;
  double fsWrite;
  double involuntaryContextSwitches;
  double ipcReceived;
  double ipcSent;
  double majorPageFault;
  double maxRSS;
  double minorPageFault;
  double sharedMemorySize;
  double signalsCount;
  double swappedOut;
  double systemCPUTime;
  double unsharedDataSize;
  double unsharedStackSize;
  double userCPUTime;
  double voluntaryContextSwitches;
} TsRecResourceUsage;

// Resident bytes, which node reads from `/proc/self/statm` on Linux and from
// the Mach task info on Darwin.
double ts_rss(void) {
#if defined(__APPLE__)
  struct mach_task_basic_info info;
  mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
  if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &count) !=
      KERN_SUCCESS)
    return 0;
  return (double)info.resident_size;
#else
  FILE *f = fopen("/proc/self/statm", "r");
  if (!f) return 0;
  unsigned long total = 0, resident = 0;
  int got = fscanf(f, "%lu %lu", &total, &resident);
  fclose(f);
  if (got != 2) return 0;
  return (double)resident * (double)sysconf(_SC_PAGESIZE);
#endif
}

// What the allocator here is holding, which is what `heapTotal` and `heapUsed`
// mean for this runtime: node reports V8's heap and there is no V8. The two
// answer the same number because nothing here reserves a heap it has not used.
TsRecMemoryUsage *ts_memory_usage(const TsElemOps *ops) {
  (void)ops;
  TsRecMemoryUsage *r = ts_alloc((int64_t)sizeof *r);
  r->rss = ts_rss();
  r->heapTotal = 0;
  r->heapUsed = 0;
#if defined(__GLIBC__)
  // What the allocator holds, which is what a heap is here: node reports
  // V8's, and there is no V8. `arena` plus `hblkhd` is what has been asked of
  // the kernel and `uordblks` is what is handed out of it, which is as close
  // as the two names get.
  //
  // glibc only. macOS has no `mallinfo2` and musl has no malloc introspection
  // at all, so both answer the zero above; counting it here instead would put
  // an add on every allocation, which is what `--stats` is for and what an
  // ordinary build is deliberately without.
#if __GLIBC__ > 2 || __GLIBC_MINOR__ >= 33
  struct mallinfo2 mi = mallinfo2();
  r->heapTotal = (double)(mi.arena + mi.hblkhd);
  r->heapUsed = (double)mi.uordblks;
#else
  // A GNU triple pinned below 2.33, or zig's default glibc, which is older,
  // has only `mallinfo`, whose `int` fields wrap past two gigabytes; read as
  // unsigned they are right up to four. zig's headers are the newest glibc's
  // whatever the triple, and declare it deprecated in favour of the function
  // this library does not have, so it is named here as the library has it.
  extern struct mallinfo tsi_mallinfo(void) __asm__("mallinfo");
  struct mallinfo mi = tsi_mallinfo();
  r->heapTotal = (double)(unsigned)mi.arena + (double)(unsigned)mi.hblkhd;
  r->heapUsed = (double)(unsigned)mi.uordblks;
#endif
#endif
  // Neither means anything without an engine holding buffers outside its heap,
  // and every byte here is in the one above.
  r->external = 0;
  r->arrayBuffers = 0;
  return r;
}

// Microseconds of processor time, which is node's unit here and not the
// seconds `getrusage` reports.
TsRecCpuUsage *ts_cpu_usage(double prev_user, double prev_system,
                            const TsElemOps *ops) {
  (void)ops;
  struct rusage u;
  getrusage(RUSAGE_SELF, &u);
  TsRecCpuUsage *r = ts_alloc((int64_t)sizeof *r);
  r->user = (double)u.ru_utime.tv_sec * 1e6 + (double)u.ru_utime.tv_usec - prev_user;
  r->system = (double)u.ru_stime.tv_sec * 1e6 + (double)u.ru_stime.tv_usec - prev_system;
  return r;
}

// The calling thread's alone: `RUSAGE_THREAD` where the kernel has it, the
// thread's own basic information on Darwin, and the process's where a target
// has one thread anyway.
TsRecCpuUsage *ts_thread_cpu_usage(double prev_user, double prev_system,
                                   const TsElemOps *ops) {
  (void)ops;
  double user = 0, system = 0;
#if defined(__APPLE__)
  mach_port_t thread = mach_thread_self();
  thread_basic_info_data_t info;
  mach_msg_type_number_t count = THREAD_BASIC_INFO_COUNT;
  if (thread_info(thread, THREAD_BASIC_INFO, (thread_info_t)&info, &count) == KERN_SUCCESS) {
    user = (double)info.user_time.seconds * 1e6 + (double)info.user_time.microseconds;
    system = (double)info.system_time.seconds * 1e6 + (double)info.system_time.microseconds;
  }
  mach_port_deallocate(mach_task_self(), thread);
#else
  struct rusage u;
#if defined(RUSAGE_THREAD)
  getrusage(RUSAGE_THREAD, &u);
#else
  getrusage(RUSAGE_SELF, &u);
#endif
  user = (double)u.ru_utime.tv_sec * 1e6 + (double)u.ru_utime.tv_usec;
  system = (double)u.ru_stime.tv_sec * 1e6 + (double)u.ru_stime.tv_usec;
#endif
  TsRecCpuUsage *r = ts_alloc((int64_t)sizeof *r);
  r->user = user - prev_user;
  r->system = system - prev_system;
  return r;
}

TsRecResourceUsage *ts_resource_usage(const TsElemOps *ops) {
  (void)ops;
  struct rusage u;
  getrusage(RUSAGE_SELF, &u);
  TsRecResourceUsage *r = ts_alloc((int64_t)sizeof *r);
  r->userCPUTime = (double)u.ru_utime.tv_sec * 1e6 + (double)u.ru_utime.tv_usec;
  r->systemCPUTime = (double)u.ru_stime.tv_sec * 1e6 + (double)u.ru_stime.tv_usec;
  // node reports kilobytes here whatever the platform's own unit is: Linux's
  // `ru_maxrss` is already kilobytes and Darwin's is bytes.
#if defined(__APPLE__)
  r->maxRSS = (double)u.ru_maxrss / 1024.0;
#elif defined(__wasi__)
  r->maxRSS = 0;
#else
  r->maxRSS = (double)u.ru_maxrss;
#endif
#ifdef __wasi__
  // wasi-libc's `rusage` is the two times and nothing else: there is no
  // memory accounting, no paging and no scheduler behind a module.
  r->sharedMemorySize = 0;
  r->unsharedDataSize = 0;
  r->unsharedStackSize = 0;
  r->minorPageFault = 0;
  r->majorPageFault = 0;
  r->swappedOut = 0;
  r->fsRead = 0;
  r->fsWrite = 0;
  r->ipcSent = 0;
  r->ipcReceived = 0;
  r->signalsCount = 0;
  r->voluntaryContextSwitches = 0;
  r->involuntaryContextSwitches = 0;
#else
  r->sharedMemorySize = (double)u.ru_ixrss;
  r->unsharedDataSize = (double)u.ru_idrss;
  r->unsharedStackSize = (double)u.ru_isrss;
  r->minorPageFault = (double)u.ru_minflt;
  r->majorPageFault = (double)u.ru_majflt;
  r->swappedOut = (double)u.ru_nswap;
  r->fsRead = (double)u.ru_inblock;
  r->fsWrite = (double)u.ru_oublock;
  r->ipcSent = (double)u.ru_msgsnd;
  r->ipcReceived = (double)u.ru_msgrcv;
  r->signalsCount = (double)u.ru_nsignals;
  r->voluntaryContextSwitches = (double)u.ru_nvcsw;
  r->involuntaryContextSwitches = (double)u.ru_nivcsw;
#endif
  return r;
}

// This runtime's own version, under its own name. `process.versions.node` is
// absent rather than invented: a program that asks whether it is running under
// node deserves the answer it would get anywhere else that is not node.
// Each library's own version, read from its own header so that updating the
// vendored tree updates this and nothing has to remember to.
//
// `OPENSSL_VERSION_TEXT` is `"OpenSSL 1.1.1 (compatible; BoringSSL)"`, and
// node's key holds the version without the product name in front of it.
#define TSI_BORINGSSL_VERSION (&OPENSSL_VERSION_TEXT[sizeof("OpenSSL ") - 1])
#define TSI_ZLIBNG_VERSION ZLIBNG_VERSION
#define TSI_NGHTTP2_VERSION NGHTTP2_VERSION

TsMap *ts_versions(void) {
  static TsMap *cache = NULL;
  if (cache) {
    ts_map_dup(cache);
    return cache;
  }
  // `node` first, because that is the key a cross-runtime program reads and
  // node itself writes it first. It is the version this compiler is held
  // identical to by `just conformance`, not a version of node that is running:
  // there is none. Every node-compatible runtime answers this the same way,
  // bun and deno included, because the question it is asked is whether the
  // node API surface is there.
  //
  // Then one key per library that is actually linked, each reporting that
  // library's own version rather than the version node would give for it. A
  // program reads these to decide whether a codec or a cipher is there, so a
  // key that appears before the code does is worse than one that is missing,
  // and a number that is not true sends the same detection the wrong way.
  //
  // `openssl` is BoringSSL's own words for itself, which is the honest answer
  // to a question that has no other one: BoringSSL is not OpenSSL and has no
  // version of its own to give, and what it does have is the API level it
  // implements. bun answers `1.1.0` here on the same library. Keeping the
  // parenthesis means nobody reads this as OpenSSL while `parseFloat` still
  // gets the API level, which is what the detection is asking for.
  //
  // `zlib` is zlib-ng's version and not zlib's, for the reason
  // `runtime/vendor/NOTICE` gives for using it at all. bun, which also ships
  // zlib-ng, answers a commit hash here; a version is more use.
  //
  // Still absent, because still not linked: `v8`, `uv` and `icu`, which this
  // runtime has no equivalent of at all, and `brotli` and `zstd`, which
  // `node:zlib` declares and refuses by name.
  // 1 is the string key kind. It is not a capacity, which is the mistake this
  // comment exists to stop: passing 2 builds an object-keyed table, every
  // lookup by a string misses, and iteration still answers, so the map reads
  // as full and every `.node` reads as undefined.
  cache = ts_map_new(1, NULL, NULL);
  tsi_map_persist(cache);
  static const char *const pairs[][2] = {
      {"node", FERRITS_NODE_VERSION},
      {"ferrits", FERRITS_VERSION},
      {"openssl", TSI_BORINGSSL_VERSION},
      {"zlib", TSI_ZLIBNG_VERSION},
      {"nghttp2", TSI_NGHTTP2_VERSION},
  };
  for (size_t i = 0; i < sizeof pairs / sizeof pairs[0]; i++) {
    TsString *k = ts_str_new_lit(pairs[i][0]);
    TsString *v = ts_str_new_lit(pairs[i][1]);
    uint64_t *slot = ts_map_insert(cache, 0, k);
    *slot = tsi_ptr_word(v);
  }
  return cache;
}

// node's version, as bun and deno answer it: what a package's `engines`
// range is tested against. This runtime's own is `process.versions.ferrits`.
TsString *ts_version(void) { return ts_str_new_lit("v" FERRITS_NODE_VERSION); }

// The same clock read as `process.hrtime`, whole. A `bigint` because 64 bits
// of nanoseconds is past what a double holds exactly after about a hundred
// days of uptime, which is the reason node has this member at all.
TsBigInt *ts_hrtime_bigint(void) { return ts_bigint_from_i64(ts_hrtime_ns()); }

// node's `internalBinding("uv")` and the `ErrnoException` its library builds
// from one, for `lib/` code holding a negative errno from a handle: the
// message is the call, the code, and whatever the caller adds after it.
TsString *ts_uv_errname(double err) {
  const char *code;
  const char *text;
  tsi_uv_error((int)-err, &code, &text);
  return ts_str_new_lit(code);
}

void *ts_uv_errno_exception(double err, TsString *syscall, TsString *original) {
  const char *code;
  const char *text;
  tsi_uv_error((int)-err, &code, &text);
  const char *call = tsi_cstr(syscall);
  char msg[4300];
  if (original && original->len) snprintf(msg, sizeof msg, "%s %s %s", call, code, tsi_cstr(original));
  else snprintf(msg, sizeof msg, "%s %s", call, code);
  const TsSysCall at = {.syscall = call};
  return tsi_system_error(msg, (int)-err, &at);
}

// node's `ExceptionWithHostPort` and `UVExceptionWithHostPort`, which differ
// in whether libuv's words follow the code: `connect ECONNREFUSED
// 127.0.0.1:80` and `listen EADDRINUSE: address already in use :::80`. A port
// of zero or less is left out of the text and off the error, an address that
// is a path stands alone, and `additional` is the local end a connect was
// bound to.
static void *uv_host_port(double err, TsString *syscall, TsString *address, double port,
                          TsString *additional, int words) {
  const char *code;
  const char *text;
  tsi_uv_error((int)-err, &code, &text);
  const char *call = tsi_cstr(syscall);
  char addr[4200];
  snprintf(addr, sizeof addr, "%s", address ? tsi_cstr(address) : "");
  char details[4400] = "";
  if (port > 0) snprintf(details, sizeof details, " %s:%d", addr, (int)port);
  else if (addr[0]) snprintf(details, sizeof details, " %s", addr);
  char msg[4800];
  if (words) snprintf(msg, sizeof msg, "%s %s: %s%s", call, code, text, details);
  else snprintf(msg, sizeof msg, "%s %s%s", call, code, details);
  if (additional && additional->len) {
    size_t at = strlen(msg);
    snprintf(msg + at, sizeof msg - at, " - Local (%s)", tsi_cstr(additional));
  }
  const TsSysCall at = {.syscall = call, .address = addr, .port = (int32_t)port, .has_port = port != 0};
  return tsi_system_error(msg, (int)-err, &at);
}

void *ts_uv_exception_with_host_port(double err, TsString *syscall, TsString *address, double port,
                                     TsString *additional) {
  return uv_host_port(err, syscall, address, port, additional, 0);
}

void *ts_uv_uv_exception_with_host_port(double err, TsString *syscall, TsString *address, double port) {
  return uv_host_port(err, syscall, address, port, NULL, 1);
}

// What a child that never started reports: `spawn <file> <code>`, with the
// file as `path` and the arguments after `argv0` as `spawnargs`.
void *ts_uv_spawn_exception(double err, TsString *file, TsArray *args) {
  const char *code;
  const char *text;
  tsi_uv_error((int)-err, &code, &text);
  const char *path = tsi_cstr(file);
  char msg[4300];
  snprintf(msg, sizeof msg, "spawn %s %s", path, code);
  char syscall[4200];
  snprintf(syscall, sizeof syscall, "spawn %s", path);
  const TsSysCall at = {.syscall = syscall, .path = path, .args = args};
  return tsi_system_error(msg, (int)-err, &at);
}

void tsi_buf_grow(TsBuf *b, size_t need) {
  size_t want = b->cap ? b->cap * 2 : 1024;
  while (want < b->len + need) want *= 2;
  char *fresh = realloc(b->data, want);
  if (!fresh) trap("out of memory growing a buffer");
  b->data = fresh;
  b->cap = want;
}
