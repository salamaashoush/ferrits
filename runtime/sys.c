// The clock, console.log, and the node surface: process, fs and path.
#include "async.h"
#include "buf.h"
#include "fds.h"
#include "pool.h"
#include "rt.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include <dirent.h>
#include <errno.h>
#include <locale.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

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
// for the length of the call and puts it back, so the walk `build.rs` emits
// does not have to thread a receiver through every helper.
//
// Resolved rather than optional: `bind` writes the global one here when it is
// given nothing, so opening a line is a load and not a null check and a
// ternary. That was two branches on a path taken once per line.
static TsConsole *active;

static void console_init(void);
static int log_first = 1;
// `util.format` is `console.log` without the write, so the sink is swapped for
// a buffer rather than the walk being written twice.
static TsBuf capture;
static int capturing;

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

static void console_init(void) {
  global_console.rc = TS_RC_PERSISTENT;
  global_console.kind = TS_OBJ_CONSOLE;
  global_console.out = ts_stdio(1);
  global_console.err = ts_stdio(2);
  global_console.group_width = 2;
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
static char cbuf[TS_LINE_CAP];
static size_t clen;
// Where the line goes: one of the active console's two streams.
static TsStdio *ctarget;

static void console_flush(void) {
  if (!clen || !ctarget) {
    clen = 0;
    return;
  }
  tsi_stdio_big(ctarget, cbuf, clen);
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
    tsi_stdio_big(ctarget, p, n);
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
  bytes[n] = 0;
  clen = 0;
  tsi_buf_reset(&capture);
  return tsi_str_alloc(bytes, (int64_t)n);
}

static void sep(void) {
  if (!log_first) out_byte(' ');
  log_first = 0;
}

void ts_log_str(TsString *s) {
  sep();
  out_put(ts_str_flatten(s), (size_t)s->len);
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
  out_put(ts_str_flatten(s), (size_t)s->len);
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

// `%i` truncates toward zero, and anything that is not a number at all is
// `NaN` rather than a guess.
void ts_log_raw_int(double x) {
  log_first = 0;
  if (isnan(x) || isinf(x)) {
    out_put(isnan(x) ? "NaN" : (x > 0 ? "Infinity" : "-Infinity"),
            isnan(x) ? 3u : (x > 0 ? 8u : 9u));
    return;
  }
  char buf[32];
  int64_t n = tsi_num_to_buf(trunc(x), buf);
  out_put(buf, (size_t)n);
}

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

static Label *labels;
static size_t nlabels, caplabels;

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
  argv_cache = ts_array_new(8, 0, &ts_elem_str);
  argv_cache->rc = TS_RC_PERSISTENT;
  // process.argv[0] is the executable and [1] is the script; a compiled
  // binary has no script, so the executable is repeated to keep the familiar
  // "user arguments start at index 2" shape.
  for (int i = 0; i < argc + 1; i++) {
    TsString *s = ts_str_new_lit(i == 0 ? argv[0] : argv[i - 1]);
    memcpy(ts_array_push_slot(argv_cache), &s, 8);
  }
}

TsArray *ts_argv(void) {
  if (!argv_cache) {
    argv_cache = ts_array_new(8, 0, &ts_elem_str);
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
    TsString *k = tsi_str_alloc(kb, kn);
    TsString *v = ts_str_new_lit(eq + 1);
    uint64_t *slot = ts_map_insert(env_cache, 0, k);
    memcpy(slot, &v, 8);
  }
  return env_cache;
}

[[noreturn]] void ts_exit(double code) { exit((int)code); }

TsString *ts_cwd(void) {
  char buf[4096];
  if (!getcwd(buf, sizeof buf)) return ts_str_new_lit("");
  return ts_str_new_lit(buf);
}

// Errors surface as a thrown `Error`, so `try`/`catch` works on IO.
//
// The object has to be the one the program would have built, or catching it
// reads a field that is not there: extending `Error` puts a vtable pointer in
// front of the message and makes every offset here wrong. The compiler says
// what the layout is at startup, and this fills that in rather than inventing
// its own.
[[noreturn]] static void throw_errno(const char *what, TsString *path) {
  char buf[1024];
  snprintf(buf, sizeof buf, "%s '%.*s': %s", what, (int)path->len,
           ts_str_flatten(path), strerror(errno));
  TsString *msg = ts_str_new_lit(buf);
  if (!tsi_error_size) {
    // No `Error` of the shape this knows how to fill in, so there is nothing
    // the program could usefully catch. Report it and stop.
    fputs("Uncaught Error: ", stderr);
    fwrite(ts_str_flatten(msg), 1, (size_t)msg->len, stderr);
    fputc('\n', stderr);
    exit(1);
  }
  void *err = ts_alloc((int64_t)tsi_error_size);
  if (tsi_error_vtable) memcpy(err, &tsi_error_vtable, sizeof tsi_error_vtable);
  memcpy((char *)err + tsi_error_msg_off, &msg, sizeof msg);
  ts_throw(err, tsi_error_ops);
}

TsString *ts_read_file(TsString *path) {
  FILE *f = fopen(tsi_cstr(path), "rb");
  if (!f) throw_errno("ENOENT: cannot open", path);
  fseek(f, 0, SEEK_END);
  long n = ftell(f);
  fseek(f, 0, SEEK_SET);
  char *buf = bump((size_t)n + 1);
  size_t got = fread(buf, 1, (size_t)n, f);
  fclose(f);
  buf[got] = 0;
  return tsi_str_alloc(buf, (int64_t)got);
}

void ts_write_file(TsString *path, TsString *data, int32_t append) {
  FILE *f = fopen(tsi_cstr(path), append ? "ab" : "wb");
  if (!f) throw_errno("EACCES: cannot write", path);
  fwrite(ts_str_flatten(data), 1, (size_t)data->len, f);
  fclose(f);
}

int32_t ts_exists(TsString *path) { return access(tsi_cstr(path), F_OK) == 0; }

// Node's order, which is not the directory's: libuv reads a directory through
// `scandir` and sorts the names with `strcmp`. Handing back the order the
// filesystem happened to store them in is a divergence that shows up as a
// different line on another machine.
static int readdir_name_cmp(const void *a, const void *b) {
  TsString *const *x = a;
  TsString *const *y = b;
  return strcmp(tsi_cstr(*x), tsi_cstr(*y));
}

TsArray *ts_readdir(TsString *path) {
  DIR *d = opendir(tsi_cstr(path));
  if (!d) throw_errno("ENOENT: cannot read directory", path);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  struct dirent *e;
  while ((e = readdir(d))) {
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
    TsString *s = ts_str_new_lit(e->d_name);
    memcpy(ts_array_push_slot(out), &s, 8);
  }
  closedir(d);
  qsort(out->data, (size_t)out->len, 8, readdir_name_cmp);
  return out;
}

void ts_mkdir(TsString *path, int32_t recursive) {
  const char *p = tsi_cstr(path);
  if (!recursive) {
    if (mkdir(p, 0777) && errno != EEXIST) throw_errno("EACCES: cannot mkdir", path);
    return;
  }
  char buf[4096];
  snprintf(buf, sizeof buf, "%s", p);
  for (char *c = buf + 1; *c; c++) {
    if (*c != '/') continue;
    *c = 0;
    mkdir(buf, 0777);
    *c = '/';
  }
  if (mkdir(buf, 0777) && errno != EEXIST) throw_errno("EACCES: cannot mkdir", path);
}

void ts_unlink(TsString *path) {
  if (remove(tsi_cstr(path))) throw_errno("ENOENT: cannot remove", path);
}

TsString *ts_path_join(TsArray *parts) {
  char buf[4096];
  size_t n = 0;
  for (int64_t i = 0; i < parts->len; i++) {
    TsString *p = ts_load_ptr(parts->data + i * 8);
    if (p->len == 0) continue;
    const char *d = ts_str_flatten(p);
    int64_t len = p->len;
    if (n && d[0] == '/') { d++; len--; }
    if (n && buf[n - 1] != '/') buf[n++] = '/';
    while (len && d[len - 1] == '/') len--;
    if (n + (size_t)len >= sizeof buf) trap("path too long");
    memcpy(buf + n, d, (size_t)len);
    n += (size_t)len;
  }
  buf[n] = 0;
  char *out = bump(n + 1);
  memcpy(out, buf, n + 1);
  return tsi_str_alloc(out, (int64_t)n);
}

TsString *ts_basename(TsString *p) {
  const char *d = tsi_cstr(p);
  const char *slash = strrchr(d, '/');
  return ts_str_new_lit(slash ? slash + 1 : d);
}

TsString *ts_dirname(TsString *p) {
  const char *d = tsi_cstr(p);
  const char *slash = strrchr(d, '/');
  if (!slash) return ts_str_new_lit(".");
  if (slash == d) return ts_str_new_lit("/");
  char *b = bump((size_t)(slash - d) + 1);
  memcpy(b, d, (size_t)(slash - d));
  b[slash - d] = 0;
  return tsi_str_alloc(b, slash - d);
}

TsString *ts_extname(TsString *p) {
  TsString *base = ts_basename(p);
  const char *d = tsi_cstr(base);
  const char *dot = strrchr(d, '.');
  if (!dot || dot == d) return ts_str_new_lit("");
  return ts_str_new_lit(dot);
}

TsString *ts_platform(void) {
#if defined(__APPLE__)
  return ts_str_new_lit("darwin");
#elif defined(_WIN32)
  return ts_str_new_lit("win32");
#else
  return ts_str_new_lit("linux");
#endif
}


