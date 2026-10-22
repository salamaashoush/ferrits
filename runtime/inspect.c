// `util.inspect`, which is what `console.log` prints a composite value with.
//
// Node's `console.log` is `util.format` over `util.inspect`, so an array or an
// object printed here has to come out exactly as node's does, down to where it
// decides to break a line. That decision is not simple and it is not ours: it
// is `reduceToSingleString` and `groupArrayElements` in
// `lib/internal/util/inspect.js`, ported here with their constants intact
// (`breakLength: 80`, `compact: 3`, `depth: 2`, `maxArrayLength: 100`).
//
// What is split between the two halves, and why:
//
//   the compiler knows every type ahead of time, so the *walk* is emitted,
//     once a type. Where node writes `[Object]` at the depth limit is asked of
//     the frames open here (`ts_ins_deep`), so one printer serves every depth
//     a type is reached at;
//   the runtime knows the *rendered widths*, which nothing static can, since
//     whether `{ a: 1, b: 2 }` fits on one line depends on how the numbers
//     came out. So entries are accumulated here and joined here.
//
// The accumulation is a stack of frames. The compiler opens one per composite,
// pushes each rendered child, and closes it; closing renders the frame and
// pushes the result as a single entry of its parent.
#include "buf.h"
#include "collections.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { INS_OBJECT = 0, INS_ARRAY = 1, INS_MAP = 2, INS_SET = 3 };

// node's `inspectDefaultOptions`, which is what `console.log` uses.
#define INS_BREAK_LENGTH 80
#define INS_COMPACT 3
#define INS_MAX_ARRAY 100

// Where the rendered pieces live.
//
// Every entry used to be its own `malloc`, freed when its frame closed. That
// is a pair of allocator calls per field and it was most of what formatting
// cost, so the pieces now go into one arena and an entry is an offset into it.
// Offsets rather than pointers because the arena moves when it grows.
//
// The arena and the entry stack are both reset when a top-level value is
// taken, so a program that logs in a loop reuses the same memory forever and
// the steady state allocates nothing at all.
typedef struct {
  size_t off, len;
} Entry;

// Every piece of this is the thread's own, the stack below included: a worker
// formats while the main thread does.
static _Thread_local TsBuf arena;
static _Thread_local Entry *ents;
static _Thread_local size_t ents_n, ents_cap;
// Rendering reads the arena and writes a result that then goes into it, so it
// builds here first: appending while reading could move what is being read.
static _Thread_local TsBuf scratch;

static void inspect_finish(void) {
  free(arena.data);
  free(scratch.data);
  free(ents);
  arena = (TsBuf){0};
  scratch = (TsBuf){0};
  ents = NULL;
  ents_n = ents_cap = 0;
}

typedef struct {
  // Where this frame's entries start in the shared stack.
  size_t first;
  int kind;
  size_t base_off, base_len;
  // Text that belongs to the opening brace rather than in front of it, which
  // is what node's `braces[0]` is: `[Object: null prototype] {` is one token
  // to the width calculation and `Map(2) {` is two. Getting that wrong is one
  // character of break length, which decides whether a line wraps.
  size_t pre_off, pre_len;
  int64_t more;
  // The deepest nesting reached inside this frame, which is what node's
  // `ctx.currentDepth - recurseTimes < ctx.compact` test needs.
  int depth;
  // The key this frame is the value of, held while the frame is open so the
  // entries inside it do not consume it. Without this `{ a: { b: 1 } }` loses
  // the `a:` to the inner frame's first entry.
  size_t key_off, key_len;
  int has_key;
  // An error, whose base is its stack: with no property after it the stack is
  // all node writes, where any other empty object still writes its braces.
  int bare;
  // Formatted as a class's own `inspect` formats its fields, a fresh object
  // whose result is then placed here: undici's `Headers`, `ReadableStream` and
  // `Response` do this, so whether one fits on a line is asked at indentation
  // zero and without the class's name in front of the brace.
  int fresh;
} Frame;

static _Thread_local Frame stack[32];
static _Thread_local int top = -1;

static void *xgrow(void *p, size_t n) {
  void *q = realloc(p, n);
  if (!q) trap("out of memory formatting a value for console");
  return q;
}

static inline void arena_reserve(size_t n) { tsi_buf_reserve(&arena, n); }
static inline size_t arena_put(const char *p, size_t n) {
  return tsi_buf_put(&arena, p, n);
}
// Scratch is always written from the start, so its length stays zero and
// `tip` answers the whole of it.
static inline char *scratch_for(size_t n) { return tsi_buf_tip(&scratch, n); }

static void ents_push(size_t off, size_t len) {
  if (ents_n == ents_cap) {
    if (!ents_cap) tsi_thread_finisher(inspect_finish);
    ents_cap = ents_cap ? ents_cap * 2 : 32;
    ents = xgrow(ents, ents_cap * sizeof(Entry));
  }
  ents[ents_n].off = off;
  ents[ents_n].len = len;
  ents_n++;
}

// ------------------------------------------------------------- the entries

// A pending key, written before the next value as `key: `.
static _Thread_local size_t pending_off, pending_len;
static _Thread_local int has_pending;

// A pending brace prefix, taken by the next frame that opens.
static _Thread_local size_t brace_off, brace_len;
static _Thread_local int has_brace;

static void emit_entry(const char *body, size_t n) {
  if (has_pending) {
    // The key and the value become one entry, which is what the width
    // calculation measures and what the join writes.
    arena_reserve(pending_len + n);
    size_t off = arena.len;
    memcpy(arena.data + off, arena.data + pending_off, pending_len);
    memcpy(arena.data + off + pending_len, body, n);
    arena.len += pending_len + n;
    has_pending = 0;
    ents_push(off, pending_len + n);
    return;
  }
  ents_push(arena_put(body, n), n);
}

// The same for a value already in the arena, by its offset: reserving room
// for the key may move the arena, and a pointer into it taken before would
// then copy from freed memory. A nested object long enough to grow the arena
// as it was attached printed as NUL bytes.
static void emit_arena_entry(size_t body_off, size_t n) {
  if (has_pending) {
    arena_reserve(pending_len + n);
    size_t off = arena.len;
    memcpy(arena.data + off, arena.data + pending_off, pending_len);
    memcpy(arena.data + off + pending_len, arena.data + body_off, n);
    arena.len += pending_len + n;
    has_pending = 0;
    ents_push(off, pending_len + n);
    return;
  }
  ents_push(body_off, n);
}

void ts_ins_word(TsString *s) {
  const char *d = ts_str_flatten(s);
  emit_entry(d, (size_t)s->len);
}

void ts_ins_num(double x) {
  char buf[40];
  size_t n;
  if (x == 0 && signbit(x)) {
    memcpy(buf, "-0", 2);
    n = 2;
  } else {
    n = (size_t)tsi_num_to_buf(x, buf);
  }
  emit_entry(buf, n);
}

void ts_ins_int(int64_t v) {
  char buf[24];
  size_t n = (size_t)tsi_int_to_buf(v, buf);
  emit_entry(buf, n);
}

void ts_ins_bool(int32_t b) {
  emit_entry(b ? "true" : "false", b ? 4u : 5u);
}

// node's `strEscape`: single quotes unless the text has one and no double
// quote, then double; unless it has both and no backtick, then a backtick.
// Only then does the escaping change, which is why the quote is chosen first.
static int pick_quote(const char *d, size_t n) {
  int has_single = 0, has_double = 0, has_back = 0;
  for (size_t i = 0; i < n; i++) {
    if (d[i] == '\'') has_single = 1;
    else if (d[i] == '"') has_double = 1;
    else if (d[i] == '`') has_back = 1;
  }
  if (!has_single) return '\'';
  if (!has_double) return '"';
  if (!has_back) return '`';
  return '\'';
}

static const char *const META[32] = {
    "\\x00", "\\x01", "\\x02", "\\x03", "\\x04", "\\x05", "\\x06", "\\x07",
    "\\b",   "\\t",   "\\n",   "\\x0B", "\\f",   "\\r",   "\\x0E", "\\x0F",
    "\\x10", "\\x11", "\\x12", "\\x13", "\\x14", "\\x15", "\\x16", "\\x17",
    "\\x18", "\\x19", "\\x1A", "\\x1B", "\\x1C", "\\x1D", "\\x1E", "\\x1F",
};

// Whether a run of bytes needs any escaping at all, which almost every string
// does not: the common path is then one `memcpy` between two quotes.
static int needs_escape(const char *d, size_t n, int q) {
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    if (c < 32 || c == '\\' || (int)c == q || c == 0x7f) return 1;
    if (c == 0xED && i + 2 < n && ((unsigned char)d[i + 1] & 0xE0) == 0xA0) return 1;
  }
  return 0;
}

// The quoted form of a string as it appears *inside* a container, written into
// `out`. A string logged on its own is written raw, which is the one place
// `console.log("a")` and `console.log(["a"])` disagree.
static size_t quote_into(char *out, const char *d, size_t n) {
  int q = pick_quote(d, n);
  char *o = out;
  *o++ = (char)q;
  if (!needs_escape(d, n, q)) {
    memcpy(o, d, n);
    o += n;
  } else {
    for (size_t i = 0; i < n; i++) {
      unsigned char c = (unsigned char)d[i];
      if (c < 32) {
        size_t k = strlen(META[c]);
        memcpy(o, META[c], k);
        o += k;
      } else if (c == '\\' || (int)c == q) {
        *o++ = '\\';
        *o++ = (char)c;
      } else if (c == 0x7f) {
        memcpy(o, "\\x7F", 4);
        o += 4;
      } else if (c == 0xED && i + 2 < n && ((unsigned char)d[i + 1] & 0xE0) == 0xA0) {
        // A lone surrogate, which is all three bytes like these can be in a
        // string: node writes the code unit's escape.
        static const char HEX[] = "0123456789abcdef";
        const unsigned unit = 0xD000u | ((unsigned)d[i + 1] & 0x3Fu) << 6 | ((unsigned)d[i + 2] & 0x3Fu);
        o[0] = '\\', o[1] = 'u';
        for (int k = 0; k < 4; k++) o[2 + k] = HEX[unit >> (12 - 4 * k) & 0xF];
        o += 6;
        i += 2;
      } else {
        *o++ = (char)c;
      }
    }
  }
  *o++ = (char)q;
  return (size_t)(o - out);
}

TsString *ts_ins_take(void);

// A `String` object, which node prints as the string it wraps in brackets and
// then, where a program hung properties on it, those as an object's are.
static void ins_string_object(TsString *s) {
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  char *buf = scratch_for(n * 6 + 16);
  memcpy(buf, "[String: ", 9);
  size_t k = 9 + quote_into(buf + 9, d, n);
  buf[k++] = ']';
  void (*print)(void *) = NULL;
  void *props = tsi_string_props_printer(s, &print);
  if (!props || !print) {
    emit_entry(buf, k);
    return;
  }
  buf[k++] = ' ';
  brace_off = arena_put(buf, k);
  brace_len = k;
  has_brace = 1;
  print(props);
}

void ts_ins_str(TsString *s) {
  // A slot of strings with nothing in it, which a match's group that took no
  // part is, and which node prints as what it reads back.
  if (!s) {
    emit_entry("undefined", 9);
    return;
  }
  if (ts_string_is_object(s)) {
    ins_string_object(s);
    return;
  }
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  char *buf = scratch_for(n * 6 + 3);
  size_t k = quote_into(buf, d, n);
  emit_entry(buf, k);
}

TsString *tsi_inspect_str(TsString *s) {
  if (ts_string_is_object(s)) {
    ins_string_object(s);
    return ts_ins_take();
  }
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  char *buf = scratch_for(n * 6 + 3);
  size_t k = quote_into(buf, d, n);
  // A string's bytes are freed as its length and a terminator, so the block
  // is exactly that and the quoting is done somewhere else first.
  char *bytes = tsi_bump_k(k + 1, TS_K_STR_DATA);
  memcpy(bytes, buf, k);
  bytes[k] = 0;
  return tsi_str_alloc(bytes, (int64_t)k);
}

// A property name, which is bare when it is an identifier and quoted when it
// is anything else, including a number.
// Text that belongs to the entry that follows rather than being one of its
// own. `[Object: null prototype]` sits in front of the object it describes and
// has to be measured and joined with it, exactly as a key is with its value.
void ts_ins_pre(TsString *s) {
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  if (!has_pending) {
    pending_off = arena_put(d, n);
    pending_len = n;
    has_pending = 1;
    return;
  }
  arena_reserve(pending_len + n);
  size_t off = arena.len;
  memcpy(arena.data + off, arena.data + pending_off, pending_len);
  memcpy(arena.data + off + pending_len, d, n);
  arena.len += pending_len + n;
  pending_off = off;
  pending_len += n;
}

// The prefix an object made without a prototype prints, decided by the table
// rather than by the type: nothing in a `Record`'s type says which it is, and
// `querystring.parse` is what answers one. The dict printer makes this call
// before it opens the frame, and a table that is an ordinary object writes
// nothing.
//
// It is part of the opening brace and not a prefix in front of it, which is
// what node makes it: the twenty-six characters count towards the width, so an
// object that fits on one line without the marker breaks with it.
// The same prefix where the layout says so rather than the table.
//
// A row of a `SELECT` is an object made without a prototype and its shape
// carries that, interned apart from the layout with the same fields, so there
// is nothing to ask at run time. It has to be the brace and not `ts_ins_pre`:
// the pending text a `pre` leaves is joined with the entry that follows it,
// and at the top level of a `console.log` there is no entry to join with, so
// the prefix was written for a row inside an array and dropped for one on its
// own.
void ts_ins_null_proto_layout(void) {
  brace_off = arena_put("[Object: null prototype] ", 25);
  brace_len = 25;
  has_brace = 1;
}

void ts_ins_null_proto(TsMap *m) {
  if (m && ts_map_is_null_proto(m)) ts_ins_null_proto_layout();
}

// The name node writes in front of an object's brace where the object has
// a class: `Blob { ... }`, `File { ... }`.
void ts_ins_brace(TsString *name) {
  const char *d = ts_str_flatten(name);
  brace_off = arena_put(d, (size_t)name->len);
  brace_len = (size_t)name->len;
  has_brace = 1;
}

void ts_ins_key(TsString *s) {
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  // The one name node brackets rather than quotes. Writing `__proto__: 1` in
  // an object literal sets the prototype instead of adding a property, so
  // what node prints is spelling that says the same object back. A table can
  // hold the name like any other, which is what `JSON.parse` makes reachable.
  if (n == 9 && memcmp(d, "__proto__", 9) == 0) {
    pending_off = arena_put("['__proto__']: ", 15);
    pending_len = 15;
    has_pending = 1;
    return;
  }
  int bare = n > 0;
  for (size_t i = 0; i < n && bare; i++) {
    char c = d[i];
    int ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_'
             || (i > 0 && c >= '0' && c <= '9');
    if (!ok) bare = 0;
  }
  if (bare) {
    arena_reserve(n + 2);
    pending_off = arena.len;
    memcpy(arena.data + arena.len, d, n);
    memcpy(arena.data + arena.len + n, ": ", 2);
    arena.len += n + 2;
    pending_len = n + 2;
  } else {
    char *buf = scratch_for(n * 6 + 5);
    size_t k = quote_into(buf, d, n);
    memcpy(buf + k, ": ", 2);
    pending_off = arena_put(buf, k + 2);
    pending_len = k + 2;
  }
  has_pending = 1;
}

// A property `showHidden` writes, which node brackets whatever its name.
void ts_ins_hidden_key(TsString *s) {
  const char *d = ts_str_flatten(s);
  const size_t n = (size_t)s->len;
  arena_reserve(n + 4);
  pending_off = arena.len;
  arena.data[arena.len] = '[';
  memcpy(arena.data + arena.len + 1, d, n);
  memcpy(arena.data + arena.len + 1 + n, "]: ", 3);
  arena.len += n + 4;
  pending_len = n + 4;
  has_pending = 1;
}

// A `Map` entry is `key => value`, and the key is rendered as a *value* rather
// than as a property name: node writes `Map(1) { 'a' => 1 }` with the string
// quoted, where an object's `{ a: 1 }` is bare. So the key goes in as an
// ordinary entry and this turns the last one into the half before the arrow.
void ts_ins_arrow(void) {
  if (ents_n == 0) return;
  Entry e = ents[--ents_n];
  arena_reserve(e.len + 4);
  size_t off = arena.len;
  memcpy(arena.data + off, arena.data + e.off, e.len);
  memcpy(arena.data + off + e.len, " => ", 4);
  arena.len += e.len + 4;
  pending_off = off;
  pending_len = e.len + 4;
  has_pending = 1;
}

// ------------------------------------------------------------- the frames

// How many composites are open around the value about to be printed, which is
// node's `recurseTimes` counted the other way: past `depth` a composite is its
// kind in brackets. Asked at run time so each type's printer is written once
// whatever depth it is reached at.
// node's `depth` option, which is 2 for `console.log` and something else
// only for one value at a time: a `console.table` cell and `%s` print at 0,
// and `showHidden` at 4. Set around that value and put back after it.
static _Thread_local int32_t depth_limit = 2;

int32_t ts_ins_limit(int32_t limit) {
  int32_t was = depth_limit;
  depth_limit = limit;
  return was;
}

int32_t ts_ins_deep(void) { return top + 1 > depth_limit; }

// node's `showHidden`, which `%o` turns on for the one value it prints.
static _Thread_local int32_t show_hidden;

int32_t ts_ins_show_hidden(int32_t on) {
  int32_t was = show_hidden;
  show_hidden = on;
  return was;
}

int32_t ts_ins_hidden(void) { return show_hidden; }

void ts_ins_begin(int32_t kind) {
  if (top + 1 >= (int)(sizeof stack / sizeof stack[0])) {
    trap("console.log nested deeper than the formatter allows");
  }
  top++;
  Frame *f = &stack[top];
  f->first = ents_n;
  f->kind = kind;
  f->base_off = 0;
  f->base_len = 0;
  f->more = 0;
  f->depth = 0;
  f->bare = 0;
  f->fresh = 0;
  f->key_off = pending_off;
  f->key_len = pending_len;
  f->has_key = has_pending;
  has_pending = 0;
  f->pre_off = brace_off;
  f->pre_len = has_brace ? brace_len : 0;
  has_brace = 0;
}

// `Map(2)` and `Set(3)`, which carry their size before the brace.
void ts_ins_base(TsString *name, double count) {
  Frame *f = &stack[top];
  const char *d = ts_str_flatten(name);
  size_t n = (size_t)name->len;
  char num[24];
  size_t k = (size_t)tsi_int_to_buf((int64_t)count, num);
  char *buf = scratch_for(n + k + 3);
  char *o = buf;
  o = tsi_copy_small(o, d, n);
  *o++ = '(';
  o = tsi_copy_small(o, num, k);
  *o++ = ')';
  f->base_len = (size_t)(o - buf);
  f->base_off = arena_put(buf, f->base_len);
}

// An error's stack, which node's `formatError` hands back as the base its
// properties follow.
void ts_ins_stack(TsString *text) {
  Frame *f = &stack[top];
  f->base_len = (size_t)text->len;
  f->base_off = arena_put(ts_str_flatten(text), f->base_len);
  f->bare = 1;
}

void ts_ins_more(int64_t n) { stack[top].more = n; }

void tsi_ins_fresh(void) { stack[top].fresh = 1; }

// A class's own `inspect` is called whatever depth it is reached at and
// formats its fields with the whole of `depth` again, so its printer moves the
// limit to start where it opens and puts it back after: node prints a
// `Response` three objects deep in full rather than as `[Response]`.
int32_t tsi_ins_restart_depth(void) {
  int32_t was = depth_limit;
  depth_limit = top + 1 + was;
  return was;
}

static int has_newline(size_t first, size_t n);

// `console.table` inspects each cell with `breakLength: Infinity` and
// `maxArrayLength: 3`, so a cell never becomes several lines. Both are node's
// own options for that call rather than a mode invented here.
static _Thread_local int flat_mode;

void ts_ins_flat(int32_t on) { flat_mode = on; }

// `assert`'s failures inspect with `compact: false` and `sorted: true`, which
// is a layout of its own and not the one `console.log` uses: every object and
// array goes on several lines whatever its width, arrays are never grouped
// into columns, and anything that is not an array has its entries in the order
// their rendered text sorts. Node's own `inspectValue` in
// `internal/assert/assertion_error.js` is where those two options come from,
// and the reason for them is the line diff underneath: a diff wants one field
// to a line, and two objects written in different orders are the same object.
static _Thread_local int expand_mode;

void ts_ins_expand(int32_t on) { expand_mode = on; }

// The comparison `Array.prototype.sort` makes with no argument, which is over
// the rendered text of each entry rather than over the key it came from. That
// is why `'10': 4` sorts before `'2': 5`.
//
// By bytes, which is what `ts_str_cmp` and so every string comparison in this
// runtime does. It is code point order, and JavaScript's is UTF-16 code unit
// order; the two differ only above the basic plane, and differing there is a
// property of this runtime's string ordering rather than of this sort.
static int ent_cmp(const void *a, const void *b) {
  const Entry *x = a, *y = b;
  size_t n = x->len < y->len ? x->len : y->len;
  int r = memcmp(arena.data + x->off, arena.data + y->off, n);
  if (r) return r < 0 ? -1 : 1;
  return x->len == y->len ? 0 : (x->len < y->len ? -1 : 1);
}

// node's `isBelowBreakLength`, including its `breakLength === Infinity` branch:
// with no limit the only thing that forces a break is an entry that already
// contains one.
static int below_break(size_t first, size_t n, size_t start) {
  if (flat_mode) return !has_newline(first, n);
  size_t total = n + start;
  if (total + n > INS_BREAK_LENGTH) return 0;
  for (size_t i = 0; i < n; i++) {
    total += ents[first + i].len;
    if (total > INS_BREAK_LENGTH) return 0;
  }
  return 1;
}

static int has_newline(size_t first, size_t n) {
  for (size_t i = 0; i < n; i++) {
    if (memchr(arena.data + ents[first + i].off, '\n', ents[first + i].len)) return 1;
  }
  return 0;
}

// node's `groupArrayElements`: an array of more than six short entries is laid
// out in columns, right-aligned when every entry is a number. The arithmetic is
// theirs, including the 2.5 character aspect ratio and the bias.
static int group_array(Frame *f, size_t indent) {
  size_t first = f->first;
  size_t n = ents_n - first;
  size_t output_length = n;
  if (f->more > 0 && output_length > 0) output_length--;
  if (output_length == 0) return 0;
  size_t total = 0, max_len = 0;
  const size_t sep_space = 2;
  int all_number = 1;
  for (size_t i = 0; i < output_length; i++) {
    size_t len = ents[first + i].len;
    total += len + sep_space;
    if (max_len < len) max_len = len;
    const char *t = arena.data + ents[first + i].off;
    for (size_t k = 0; k < len && all_number; k++) {
      char c = t[k];
      if (!((c >= '0' && c <= '9') || c == '-' || c == '+' || c == '.'
            || c == 'e' || c == 'N' || c == 'a' || c == 'I' || c == 'n'
            || c == 'f' || c == 'i' || c == 't' || c == 'y')) {
        all_number = 0;
      }
    }
  }
  size_t actual_max = max_len + sep_space;
  if (!(actual_max * 3 + indent < INS_BREAK_LENGTH
        && ((double)total / (double)actual_max > 5.0 || max_len <= 6))) {
    return 0;
  }
  double approx_height = 2.5;
  double average_bias = sqrt((double)actual_max - (double)total / (double)n);
  double biased_max = (double)actual_max - 3.0 - average_bias;
  if (biased_max < 1.0) biased_max = 1.0;
  double columns = sqrt(approx_height * biased_max * (double)output_length) / biased_max;
  double cap_break = (double)((INS_BREAK_LENGTH - indent) / actual_max);
  if (cap_break < columns) columns = cap_break;
  if (columns > 15.0) columns = 15.0;
  if ((double)(INS_COMPACT * 4) < columns) columns = (double)(INS_COMPACT * 4);
  long cols = lround(columns);
  if (cols <= 1) return 0;

  // The width of each column is the widest entry that lands in it.
  size_t *max_line = xgrow(NULL, (size_t)cols * sizeof(size_t));
  for (long i = 0; i < cols; i++) {
    size_t line_max = 0;
    for (size_t j = (size_t)i; j < output_length; j += (size_t)cols) {
      if (ents[first + j].len > line_max) line_max = ents[first + j].len;
    }
    max_line[i] = line_max + sep_space;
  }
  // The rows are built in scratch and then appended, because appending while
  // reading the arena could move what is being read.
  size_t need = total + n * (size_t)cols + 64;
  char *buf = scratch_for(need);
  size_t used = 0;
  size_t row_first = ents_n;
  size_t rows = 0;
  // Row boundaries, recorded as (offset,len) into `buf` before anything is
  // pushed, so `ents` is only touched once the text is final.
  size_t *row_off = xgrow(NULL, (output_length / (size_t)cols + 2) * sizeof(size_t));
  size_t *row_len = xgrow(NULL, (output_length / (size_t)cols + 2) * sizeof(size_t));
  for (size_t i = 0; i < output_length; i += (size_t)cols) {
    size_t line_start = used;
    size_t last = i + (size_t)cols < output_length ? i + (size_t)cols : output_length;
    for (size_t j = i; j < last; j++) {
      size_t order = max_line[j - i];
      size_t len = ents[first + j].len;
      const char *t = arena.data + ents[first + j].off;
      if (used + order + len + 8 > need) {
        need = need * 2 + order + len + 64;
        buf = scratch_for(need);
      }
      if (all_number) {
        // Numbers are padded on the left so their digits line up.
        for (size_t k = len + sep_space; k < order; k++) buf[used++] = ' ';
        memcpy(buf + used, t, len);
        used += len;
        if (j + 1 < last) {
          memcpy(buf + used, ", ", 2);
          used += 2;
        }
      } else {
        memcpy(buf + used, t, len);
        used += len;
        if (j + 1 < last) {
          memcpy(buf + used, ", ", 2);
          used += 2;
          for (size_t k = len + sep_space; k < order; k++) buf[used++] = ' ';
        }
      }
    }
    row_off[rows] = line_start;
    row_len[rows] = used - line_start;
    rows++;
  }
  free(max_line);
  // The trailing "... n more items" keeps its own row.
  size_t more_off = 0, more_len = 0;
  if (f->more > 0) {
    more_off = ents[first + output_length].off;
    more_len = ents[first + output_length].len;
  }
  ents_n = first;
  for (size_t i = 0; i < rows; i++) {
    ents_push(arena_put(buf + row_off[i], row_len[i]), row_len[i]);
  }
  if (f->more > 0) ents_push(more_off, more_len);
  free(row_off);
  free(row_len);
  (void)row_first;
  return 1;
}

// The indentation of the frame below this one, which node keeps in
// `ctx.indentationLvl`. Each open frame is two spaces.
static size_t indent_of(int level) { return (size_t)level * 2; }

// node's `reduceToSingleString`, with `compact` a number and colours off.
// Writes into scratch and answers its length.
static size_t render(Frame *f, size_t indent, char **out) {
  const char open = f->kind == INS_ARRAY ? '[' : '{';
  const char close = f->kind == INS_ARRAY ? ']' : '}';
  size_t first = f->first;
  size_t n = ents_n - first;

  if (n == 0) {
    char *buf = scratch_for(f->pre_len + f->base_len + 4);
    char *o = buf;
    if (f->bare) {
      memcpy(o, arena.data + f->base_off, f->base_len);
      *out = buf;
      return f->base_len;
    }
    if (f->base_len) {
      memcpy(o, arena.data + f->base_off, f->base_len);
      o += f->base_len;
      *o++ = ' ';
    }
    if (f->pre_len) {
      memcpy(o, arena.data + f->pre_off, f->pre_len);
      o += f->pre_len;
    }
    *o++ = open;
    *o++ = close;
    *out = buf;
    return (size_t)(o - buf);
  }

  int grouped = 0;
  if (!expand_mode && f->kind == INS_ARRAY && n > 6) {
    grouped = group_array(f, indent);
    n = ents_n - first;
  }
  // node sorts an array's *indexed* entries never and its string-keyed ones
  // always; nothing here gives an array a string key, so the kind answers it.
  // A map and a set are objects to this question, which is what puts
  // `Set(3) { 1, 2, 3 }` in order however the program filled it.
  if (expand_mode && f->kind != INS_ARRAY && n > 1) {
    qsort(ents + first, n, sizeof ents[0], ent_cmp);
  }

  size_t widest = 0;
  for (size_t i = 0; i < n; i++) widest += ents[first + i].len;

  // `ctx.currentDepth - recurseTimes < ctx.compact`, the rule that keeps
  // `{ a: { b: { c: 1 } } }` on one line and breaks a shallower object that is
  // merely wide. `compact: false` is not a number, so under it node never
  // reaches this at all and every frame takes the form below.
  if (!expand_mode && f->depth < INS_COMPACT && !grouped) {
    size_t start = f->fresh ? n + 1 + f->base_len + 10 : n + indent + 1 + f->pre_len + f->base_len + 10;
    // `isBelowBreakLength` refuses a base with a line break in it, which is
    // an error whose stack runs over several lines.
    int base_breaks = f->base_len && memchr(arena.data + f->base_off, '\n', f->base_len);
    if (below_break(first, n, start) && !has_newline(first, n) && !base_breaks) {
      char *buf = scratch_for(widest + n * 2 + f->pre_len + f->base_len + 8);
      char *o = buf;
      if (f->base_len) {
        memcpy(o, arena.data + f->base_off, f->base_len);
        o += f->base_len;
        *o++ = ' ';
      }
      if (f->pre_len) {
        memcpy(o, arena.data + f->pre_off, f->pre_len);
        o += f->pre_len;
      }
      *o++ = open;
      *o++ = ' ';
      for (size_t i = 0; i < n; i++) {
        if (i) {
          memcpy(o, ", ", 2);
          o += 2;
        }
        o = tsi_copy_small(o, arena.data + ents[first + i].off, ents[first + i].len);
      }
      *o++ = ' ';
      *o++ = close;
      *out = buf;
      return (size_t)(o - buf);
    }
  }

  // One entry a line, indented two past the brace.
  char *buf =
      scratch_for(widest + n * (indent + 6) + indent + f->pre_len + f->base_len + 8);
  char *o = buf;
  if (f->base_len) {
    memcpy(o, arena.data + f->base_off, f->base_len);
    o += f->base_len;
    *o++ = ' ';
  }
  if (f->pre_len) {
    memcpy(o, arena.data + f->pre_off, f->pre_len);
    o += f->pre_len;
  }
  *o++ = open;
  for (size_t i = 0; i < n; i++) {
    if (i) *o++ = ',';
    *o++ = '\n';
    memset(o, ' ', indent + 2);
    o += indent + 2;
    o = tsi_copy_small(o, arena.data + ents[first + i].off, ents[first + i].len);
  }
  *o++ = '\n';
  memset(o, ' ', indent);
  o += indent;
  *o++ = close;
  *out = buf;
  return (size_t)(o - buf);
}

void ts_ins_end(void) {
  Frame *f = &stack[top];
  if (f->more > 0) {
    char b[48];
    int k = snprintf(b, sizeof b, "... %lld more item%s", (long long)f->more,
                     f->more == 1 ? "" : "s");
    ents_push(arena_put(b, (size_t)k), (size_t)k);
  }
  // An error with nothing after its stack is a value rather than a level:
  // node returns it before it counts the depth an object's entries reach.
  int level = !(f->bare && ents_n == f->first);
  char *text = NULL;
  size_t len = render(f, indent_of(top), &text);
  // The rendered text is in scratch, so it is copied into the arena before the
  // frame's own entries are dropped.
  size_t off = arena_put(text, len);
  int child_depth = f->depth;
  ents_n = f->first;
  pending_off = f->key_off;
  pending_len = f->key_len;
  has_pending = f->has_key;
  top--;
  if (level && top >= 0 && stack[top].depth < child_depth + 1) {
    stack[top].depth = child_depth + 1;
  }
  if (top < 0) {
    // The top-level value: nothing to attach it to, so it is the answer.
    ents_n = 0;
    ents_push(off, len);
    return;
  }
  emit_arena_entry(off, len);
}

// One line of a stack's frames.
typedef struct {
  const char *at;
  size_t len;
} Line;

static const char FRAME[] = "\n    at";
#define FRAME_LEN (sizeof FRAME - 1)

static size_t find_from(const char *hay, size_t hl, const char *needle, size_t nl, size_t from) {
  for (size_t i = from; i + nl <= hl; i++) {
    if (memcmp(hay + i, needle, nl) == 0) return i;
  }
  return SIZE_MAX;
}

static size_t lines_of(const char *s, size_t n, Line **out) {
  size_t count = 1;
  for (size_t i = 0; i < n; i++) count += s[i] == '\n';
  Line *lines = malloc(count * sizeof *lines);
  if (!lines) trap("out of memory writing an error");
  size_t k = 0, start = 0;
  for (size_t i = 0; i <= n; i++) {
    if (i == n || s[i] == '\n') {
      lines[k].at = s + start;
      lines[k].len = i - start;
      k++;
      start = i + 1;
    }
  }
  *out = lines;
  return count;
}

static bool line_eq(Line a, Line b) { return a.len == b.len && memcmp(a.at, b.at, a.len) == 0; }

// node's `identicalSequenceRange`: the first run of more than three lines of
// `a` that `b` has in the same order, as its length and where in `a` it starts.
static size_t identical_range(const Line *a, size_t an, const Line *b, size_t bn, size_t *offset) {
  for (size_t i = 0; i + 3 < an; i++) {
    size_t pos = 0;
    while (pos < bn && !line_eq(a[i], b[pos])) pos++;
    if (pos == bn || bn - pos <= 3) continue;
    size_t len = 1, most = an - i < bn - pos ? an - i : bn - pos;
    while (most > len && line_eq(a[i + len], b[pos + len])) len++;
    if (len > 3) {
      *offset = i;
      return len;
    }
  }
  return 0;
}

// `Error.prototype.toString` over a name and a message.
static size_t error_text(char *out, const char *n, size_t nl, const char *m, size_t ml) {
  if (nl == 0) {
    memcpy(out, m, ml);
    return ml;
  }
  memcpy(out, n, nl);
  if (!ml) return nl;
  memcpy(out + nl, ": ", 2);
  memcpy(out + nl + 2, m, ml);
  return nl + 2 + ml;
}

// node's `getStackString` for a cause: the stack it carries, or what its
// `toString` answers where it carries none, in a buffer the caller frees.
// NULL where the cause is not an error.
static char *cause_stack(void *cause, size_t *len) {
  void *err = tsi_error_of(cause, tsi_unknown_ops);
  if (!err) return NULL;
  TsString *trace = tsi_error_stack_of(err);
  TsString *name = tsi_error_name_of(err), *message = tsi_error_message_of(err);
  const size_t nl = name ? (size_t)name->len : 5, ml = message ? (size_t)message->len : 0;
  const bool written = trace && trace->len;
  char *text = malloc((written ? (size_t)trace->len : nl + ml + 2) + 1);
  if (!text) trap("out of memory writing an error");
  if (written) {
    *len = (size_t)trace->len;
    memcpy(text, ts_str_flatten(trace), *len);
  } else {
    *len = error_text(text, name ? ts_str_flatten(name) : "Error", nl, message ? ts_str_flatten(message) : "", ml);
  }
  return text;
}

// node's `formatError` over an error's stack, which is the one the program
// wrote or, of an error nothing wrote one on, the `name: message` that is all
// of it here. `improveStack` names the class in front where it is not the
// error's name, `[E [Error]: m]`; a stack with no frames in it goes in
// brackets, `[TypeError: t]`; one with frames is written as it is, less the
// run of them its cause's stack repeats; and a line after the first is
// indented to where the value sits.
TsString *ts_error_inspect_header(TsString *name, TsString *message, TsString *constructor, TsString *trace,
                                  void *cause) {
  const char *n = ts_str_flatten(name), *m = ts_str_flatten(message), *c = ts_str_flatten(constructor);
  const size_t nl = (size_t)name->len, ml = (size_t)message->len, cl = (size_t)constructor->len;
  // An empty stack is no stack to `getStackString`, as one never written is.
  const bool written = trace && trace->len;
  const size_t room = written ? (size_t)trace->len : nl + ml + 2;
  char *text = malloc(room + 1);
  char *improved = malloc(cl + nl + 3 + room + 1);
  if (!text || !improved) trap("out of memory writing an error");
  size_t sl = room;
  if (written) memcpy(text, ts_str_flatten(trace), sl);
  else sl = error_text(text, n, nl, m, ml);

  size_t il = 0;
  const bool regular = nl >= 5 && memcmp(n + nl - 5, "Error", 5) == 0 && sl >= nl && memcmp(text, n, nl) == 0 &&
                       (sl == nl || text[nl] == ':' || text[nl] == '\n');
  bool contains = false;
  for (size_t i = 0; nl && i + nl <= cl && !contains; i++) contains = memcmp(c + i, n, nl) == 0;
  if (regular && !(cl == nl && memcmp(c, n, nl) == 0)) {
    memcpy(improved, c, cl);
    il = cl;
    if (!contains) {
      memcpy(improved + il, " [", 2);
      memcpy(improved + il + 2, n, nl);
      improved[il + 2 + nl] = ']';
      il += nl + 3;
    }
    memcpy(improved + il, text + nl, sl - nl);
    il += sl - nl;
  } else {
    memcpy(improved, text, sl);
    il = sl;
  }
  free(text);

  // The frames are looked for past the message, so a message with a line of
  // its own that reads like one is not taken for the first of them.
  size_t from = 0;
  if (ml) {
    size_t at = find_from(improved, il, m, ml, 0);
    if (at != SIZE_MAX && at != 0) from = at + ml;
  }
  const size_t frames_at = find_from(improved, il, FRAME, FRAME_LEN, from);

  char *out = malloc(il + 96);
  if (!out) trap("out of memory writing an error");
  size_t ol = 0;
  if (frames_at == SIZE_MAX) {
    out[ol++] = '[';
    memcpy(out + ol, improved, il);
    ol += il;
    out[ol++] = ']';
  } else {
    memcpy(out, improved, frames_at);
    ol = frames_at;
    Line *frames;
    const size_t count = lines_of(improved + frames_at + 1, il - frames_at - 1, &frames);
    size_t elided_at = count, elided = 0;
    size_t cause_len = 0;
    char *cause_text = cause ? cause_stack(cause, &cause_len) : NULL;
    const size_t cause_at = cause_text ? find_from(cause_text, cause_len, FRAME, FRAME_LEN, 0) : SIZE_MAX;
    if (cause_at != SIZE_MAX) {
      Line *theirs;
      const size_t their_count = lines_of(cause_text + cause_at + 1, cause_len - cause_at - 1, &theirs);
      size_t offset = 0;
      const size_t run = identical_range(frames, count, theirs, their_count, &offset);
      if (run > 0) {
        elided_at = offset + 1;
        elided = run - 2;
      }
      free(theirs);
    }
    for (size_t i = 0; i < count; i++) {
      if (i == elided_at) {
        ol += (size_t)snprintf(out + ol, 80, "\n    ... %zu lines matching cause stack trace ...", elided);
        i += elided - 1;
        continue;
      }
      out[ol++] = '\n';
      memcpy(out + ol, frames[i].at, frames[i].len);
      ol += frames[i].len;
    }
    free(cause_text);
    free(frames);
  }
  free(improved);

  const size_t indent = indent_of(top + 1);
  size_t breaks = 0;
  for (size_t i = 0; indent && i < ol; i++) breaks += out[i] == '\n';
  const size_t fl = ol + breaks * indent;
  char *bytes = tsi_bump_k(fl + 1, TS_K_STR_DATA);
  char *o = bytes;
  for (size_t i = 0; i < ol; i++) {
    *o++ = out[i];
    if (out[i] == '\n' && indent) {
      memset(o, ' ', indent);
      o += indent;
    }
  }
  bytes[fl] = 0;
  free(out);
  int64_t u16 = tsi_utf8_measure(bytes, fl);
  if (u16 < 0) u16 = (int64_t)fl;
  return tsi_str_known(bytes, (int64_t)fl, u16);
}

// The number node gives the next object it marks `<ref *n>`, counted from
// one within a value.
static _Thread_local int32_t refs_given;

double ts_ins_next_ref(void) { return ++refs_given; }

// The finished value, handed to whatever is printing it. Everything the walk
// allocated is released here by resetting the arena, so a program that logs in
// a loop settles at a fixed footprint.
TsString *ts_ins_take(void) {
  refs_given = 0;
  size_t n = ents_n ? ents[ents_n - 1].len : 0;
  const char *src = ents_n ? arena.data + ents[ents_n - 1].off : "";
  char *bytes = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(bytes, src, n);
  bytes[n] = 0;
  arena.len = 0;
  ents_n = 0;
  has_pending = 0;
  int64_t u16 = tsi_utf8_measure(bytes, n);
  if (u16 < 0) u16 = (int64_t)n;
  return tsi_str_known(bytes, (int64_t)n, u16);
}
