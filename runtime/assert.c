// `node:assert`: the message a failure carries, and the one comparison the
// compiler cannot emit.
//
// Nothing here compares two values of known types. That walk is emitted where
// the call is, in `crates/ferrits/src/build/lower/assert.rs`, because the two types are known
// there and a comparison written from them asks nothing at run time. What is
// left over is this file: the exact text node builds around a failure, and a
// pair of values that describe themselves, whose shape is not known until they
// are looked at.
#include "assert.h"

#include "buf.h"
#include "collections.h"
#include "except.h"
#include "regexp.h"
#include "rt.h"
#include "text.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

// The message is built once and thrown, so the buffer is scratch that keeps
// its capacity: a suite whose assertions fail does this a few times and a
// suite that passes never does. Same argument `json.c` and `inspect.c` make.
static TsBuf out;

static void put(const char *s) { tsi_buf_put(&out, s, strlen(s)); }

static void put_str(TsString *s) {
  if (!s) return;
  tsi_buf_put(&out, ts_str_flatten(s), (size_t)s->len);
}

[[noreturn]] static void raise(void) {
  tsi_buf_reserve(&out, 1);
  out.data[out.len] = 0;
  // `tsi_throw_named` copies, so the buffer goes back to being scratch as soon
  // as this returns into the unwinder.
  const char *text = out.data;
  tsi_buf_reset(&out);
  tsi_throw_named("AssertionError", text);
}

// Node's headline for each operator, which a custom message replaces.
static const char *headline(int32_t op) {
  switch (op) {
    case TS_ASSERT_STRICT_EQUAL: return "Expected values to be strictly equal:";
    case TS_ASSERT_DEEP_STRICT_EQUAL: return "Expected values to be strictly deep-equal:";
    case TS_ASSERT_PARTIAL_DEEP_STRICT_EQUAL:
      return "Expected values to be partially and strictly deep-equal:";
    default: return "";
  }
}

// ------------------------------------------------------------- the line diff
//
// node's `internal/assert/myers_diff.js`, which is what turns two inspected
// values into the block a failure prints. The values arrive here already
// rendered, by the walk the compiler emitted at the call site with
// `ts_ins_expand` on: `compact: false` and `sorted: true`, so every field is
// on a line of its own and two objects written in different orders render
// alike. Without that a diff has nothing to line up.
//
// What is not built is the coloured form node writes to a terminal, and with
// it the terminal's width; with no colours the width the caret below is
// measured against is node's own 80.

enum { DIFF_DELETE = -1, DIFF_NOP = 0, DIFF_INSERT = 1, DIFF_NONE = -2 };

// How many identical lines node prints before it starts collapsing them.
#define DIFF_NOP_KEEP 5
#define DIFF_MAX_TERMINAL 80

typedef struct {
  const char *p;
  size_t n;
} Line;

typedef struct {
  Line *v;
  size_t n, cap;
} Lines;

typedef struct {
  int op;
  Line value;
} Step;

// Scratch that keeps its capacity, the same argument the message buffer above
// makes: a suite that fails does this a few times and one that passes never
// does.
static Lines side_a, side_b;
static Step *steps;
static size_t steps_n, steps_cap;
static int32_t *diff_v;
static size_t diff_v_cap;
static int32_t *diff_trace;
static size_t diff_trace_cap;
// The diff block, built before the header because whether any lines were
// collapsed is written above it.
static TsBuf block;

static void *xgrow(void *p, size_t n) {
  void *q = realloc(p, n);
  if (!q) trap("out of memory building an assertion message");
  return q;
}

static void lines_push(Lines *l, const char *p, size_t n) {
  if (l->n == l->cap) {
    l->cap = l->cap ? l->cap * 2 : 32;
    l->v = xgrow(l->v, l->cap * sizeof *l->v);
  }
  l->v[l->n].p = p;
  l->v[l->n].n = n;
  l->n++;
}

// `String.prototype.split('\n')`: a trailing newline gives a final empty line
// and an empty string gives one empty line.
static void lines_of(Lines *l, TsString *s) {
  l->n = 0;
  const char *d = ts_str_flatten(s);
  size_t n = (size_t)s->len;
  size_t start = 0;
  for (size_t i = 0; i <= n; i++) {
    if (i == n || d[i] == '\n') {
      lines_push(l, d + start, i - start);
      start = i + 1;
    }
  }
}

static void steps_push(int op, Line value) {
  if (steps_n == steps_cap) {
    steps_cap = steps_cap ? steps_cap * 2 : 64;
    steps = xgrow(steps, steps_cap * sizeof *steps);
  }
  steps[steps_n].op = op;
  steps[steps_n].value = value;
  steps_n++;
}

// node's `areLinesEqual`. The comma disparity is what stops the last field of
// an object reading as changed when the only difference is the field that
// follows it: `a: 1,` and `a: 1` are one line written under two neighbours.
static int lines_equal(Line a, Line b, int commas) {
  if (a.n == b.n && (a.n == 0 || memcmp(a.p, b.p, a.n) == 0)) return 1;
  if (!commas) return 0;
  if (a.n + 1 == b.n && b.p[b.n - 1] == ',' && (a.n == 0 || memcmp(a.p, b.p, a.n) == 0))
    return 1;
  if (b.n + 1 == a.n && a.p[a.n - 1] == ',' && (b.n == 0 || memcmp(a.p, b.p, b.n) == 0))
    return 1;
  return 0;
}

static int ends_with_comma(Line l) { return l.n && l.p[l.n - 1] == ','; }

// The backtrack half of Myers, which walks the recorded frontiers backwards
// and answers the edit script in reverse. Reverse because that is the order it
// is discovered in, and the printer reads it from the end.
static void diff_backtrack(size_t levels, size_t width, size_t max, int commas) {
  // Signed throughout: the diagonal below the first is `prev_y == -1`, and
  // read as an unsigned quantity that is the largest number there is, so the
  // loop under it never ran and the leading run of identical lines was lost.
  long x = (long)side_a.n, y = (long)side_b.n;
  steps_n = 0;
  for (size_t l = levels; l-- > 0;) {
    long level = (long)l;
    const int32_t *v = diff_trace + (size_t)level * width;
    long diagonal = x - y;
    long prev_diagonal;
    if (diagonal == -level
        || (diagonal != level
            && v[diagonal - 1 + (long)max] < v[diagonal + 1 + (long)max])) {
      prev_diagonal = diagonal + 1;
    } else {
      prev_diagonal = diagonal - 1;
    }
    long prev_x = v[prev_diagonal + (long)max];
    long prev_y = prev_x - prev_diagonal;

    while (x > prev_x && y > prev_y) {
      // Where the two agreed only up to a comma, the line kept is whichever
      // has one: node takes the expected side when the actual has none, so
      // the block reads as one object rather than as two.
      Line keep = side_a.v[x - 1];
      if (commas && !ends_with_comma(keep)) keep = side_b.v[y - 1];
      steps_push(DIFF_NOP, keep);
      x--;
      y--;
    }
    if (level > 0) {
      if (x > prev_x) {
        steps_push(DIFF_INSERT, side_a.v[--x]);
      } else {
        steps_push(DIFF_DELETE, side_b.v[--y]);
      }
    }
  }
}

// node's `myersDiff`. The frontier of every level is kept so the backtrack can
// walk it, which is what makes memory rather than time the bound on this.
static void diff_lines(int commas) {
  size_t max = side_a.n + side_b.n;
  size_t width = 2 * max + 1;
  if (diff_v_cap < width) {
    diff_v_cap = width;
    diff_v = xgrow(diff_v, diff_v_cap * sizeof *diff_v);
  }
  memset(diff_v, 0, width * sizeof *diff_v);

  for (size_t level = 0; level <= max; level++) {
    size_t need = (level + 1) * width;
    if (diff_trace_cap < need) {
      diff_trace_cap = need * 2;
      diff_trace = xgrow(diff_trace, diff_trace_cap * sizeof *diff_trace);
    }
    memcpy(diff_trace + level * width, diff_v, width * sizeof *diff_v);

    for (long diagonal = -(long)level; diagonal <= (long)level; diagonal += 2) {
      long offset = diagonal + (long)max;
      // node reads `v[-1]` and `v[2 * max]` off the ends of its own array and
      // is handed `undefined`, whose comparison is false either way. Both
      // indices are outside this allocation, and both are reached only on the
      // outermost diagonal of the last level, where the test below is settled
      // by the diagonal itself and neither value is used. Two values with no
      // line in common at all is that level: `{}` against `{ a: 1 }` reaches
      // it, and read without this guard it is four bytes before the block.
      int32_t before = offset > 0 ? diff_v[offset - 1] : 0;
      int32_t after = (size_t)(offset + 1) < width ? diff_v[offset + 1] : 0;
      size_t x = (diagonal == -(long)level || (diagonal != (long)level && before < after))
                     ? (size_t)after
                     : (size_t)before + 1;
      size_t y = (size_t)((long)x - diagonal);
      while (x < side_a.n && y < side_b.n
             && lines_equal(side_a.v[x], side_b.v[y], commas)) {
        x++;
        y++;
      }
      diff_v[offset] = (int32_t)x;
      if (x >= side_a.n && y >= side_b.n) {
        diff_backtrack(level + 1, width, max, commas);
        return;
      }
    }
  }
}

static void block_line(const char *prefix, Line l) {
  tsi_buf_put(&block, prefix, strlen(prefix));
  tsi_buf_put(&block, l.p, l.n);
  tsi_buf_put(&block, "\n", 1);
}

// node's `printMyersDiff`: the script in forward order, with a run of
// identical lines longer than five collapsed to `...` and the one before the
// change kept either way. Answers whether anything was collapsed, which the
// caller says above the block.
static int build_block(void) {
  tsi_buf_reset(&block);
  int skipped = 0;
  size_t nop = 0;
  for (size_t i = steps_n; i-- > 0;) {
    int op = steps[i].op;
    int previous = i + 1 < steps_n ? steps[i + 1].op : DIFF_NONE;
    if (previous == DIFF_NOP && op != previous) {
      if (nop == DIFF_NOP_KEEP + 1) {
        block_line("  ", steps[i + 1].value);
      } else if (nop == DIFF_NOP_KEEP + 2) {
        block_line("  ", steps[i + 2].value);
        block_line("  ", steps[i + 1].value);
      } else if (nop >= DIFF_NOP_KEEP + 3) {
        tsi_buf_put(&block, "...\n", 4);
        block_line("  ", steps[i + 1].value);
        skipped = 1;
      }
      nop = 0;
    }
    if (op == DIFF_INSERT) {
      block_line("+ ", steps[i].value);
    } else if (op == DIFF_DELETE) {
      block_line("- ", steps[i].value);
    } else {
      if (nop < DIFF_NOP_KEEP) block_line("  ", steps[i].value);
      nop++;
    }
  }
  // `trimEnd`, which takes the newline the last line ended on.
  while (block.len && (block.data[block.len - 1] == '\n' || block.data[block.len - 1] == ' '
                       || block.data[block.len - 1] == '\t'
                       || block.data[block.len - 1] == '\r')) {
    block.len--;
  }
  return skipped;
}

// Whether node prints the two values on one line.
//
// `getSimpleDiff` measures the two renderings less the quotes a string
// rendering added, which is why `'abcdef'` against `'ghijkl'` is short and
// `123456789` against `987654321` is not. The zero case is node's own
// exception to it: `0` and `-0` are `===` to each other, so the short form
// would read as a contradiction.
static int short_form(int32_t kinds, Line a, Line b) {
  size_t len = a.n + b.n;
  if (kinds & TS_ASSERT_ACTUAL_STRING) len -= 2;
  if (kinds & TS_ASSERT_EXPECTED_STRING) len -= 2;
  if (len > 12) return 0;
  int za = a.n == 1 && a.p[0] == '0';
  int zb = b.n == 1 && b.p[0] == '0';
  int na = a.n == 2 && memcmp(a.p, "-0", 2) == 0;
  int nb = b.n == 2 && memcmp(b.p, "-0", 2) == 0;
  return !((za || na) && (zb || nb));
}

// node's `getStackedDiff`: the two on lines of their own, and under them a
// caret at the first character that differs. The caret is for two strings
// only, and not for a difference in the first three characters, which is the
// quote and two more and needs no pointing at.
static void stacked_form(int32_t kinds, Line a, Line b) {
  put("\n+ actual - expected\n\n");
  put("+ ");
  tsi_buf_put(&out, a.p, a.n);
  put("\n- ");
  tsi_buf_put(&out, b.p, b.n);
  put("\n");
  int strings = (kinds & TS_ASSERT_ACTUAL_STRING) && (kinds & TS_ASSERT_EXPECTED_STRING);
  if (!strings || a.n + b.n > DIFF_MAX_TERMINAL) return;
  // node walks the actual side, so a difference past its end is one the loop
  // never reaches and there is no caret for it.
  size_t at = a.n;
  for (size_t i = 0; i < a.n; i++) {
    if (i >= b.n || a.p[i] != b.p[i]) {
      at = i;
      break;
    }
  }
  if (at >= a.n || at < 3) return;
  tsi_buf_reserve(&out, at + 4);
  memset(out.data + out.len, ' ', at + 2);
  out.len += at + 2;
  put("^\n");
}

// What node writes under the headline for a comparison that failed, which is
// `createErrDiff` in three shapes: the two values on one line where both are
// short and at least one is not an object, the two stacked where they are
// longer than that, and a line diff where either takes more than a line.
static void body(int32_t kinds, TsString *a, TsString *b) {
  lines_of(&side_a, a);
  lines_of(&side_b, b);
  int primitive = (kinds & (TS_ASSERT_ACTUAL_PRIMITIVE | TS_ASSERT_EXPECTED_PRIMITIVE)) != 0;
  if (side_a.n == 1 && side_b.n == 1 && primitive) {
    if (short_form(kinds, side_a.v[0], side_b.v[0])) {
      put("\n\n");
      tsi_buf_put(&out, side_a.v[0].p, side_a.v[0].n);
      put(" !== ");
      tsi_buf_put(&out, side_b.v[0].p, side_b.v[0].n);
      put("\n");
      return;
    }
    stacked_form(kinds, side_a.v[0], side_b.v[0]);
    return;
  }
  // The comma disparity is asked of the actual side alone, which is what node
  // asks.
  diff_lines(!(kinds & TS_ASSERT_ACTUAL_PRIMITIVE));
  int skipped = build_block();
  put("\n+ actual - expected");
  if (skipped) put("\n... Skipped lines");
  put("\n\n");
  tsi_buf_put(&out, block.data, block.len);
  put("\n");
}

[[noreturn]] void ts_assert_fail(TsString *message, TsString *fallback) {
  put_str(message ? message : fallback);
  raise();
}

[[noreturn]] void ts_assert_fail_cmp(int32_t op, int32_t kinds, TsString *actual,
                                     TsString *expected, TsString *message) {
  // Two references that hold the same thing. Node tells this from an ordinary
  // `strictEqual` failure by comparing the values again; the renderings are
  // what says it here, two values that inspect alike being the two that walked
  // equal.
  if (op == TS_ASSERT_STRICT_EQUAL_OBJECT && !ts_str_eq(actual, expected)) {
    op = TS_ASSERT_STRICT_EQUAL;
  }
  switch (op) {
    case TS_ASSERT_EQUAL:
      if (message) { put_str(message); break; }
      put_str(actual);
      put(" == ");
      put_str(expected);
      break;
    case TS_ASSERT_NOT_EQUAL:
      if (message) { put_str(message); break; }
      put_str(actual);
      put(" != ");
      put_str(expected);
      break;
    case TS_ASSERT_NOT_STRICT_EQUAL:
      if (message) { put_str(message); break; }
      put("Expected \"actual\" to be strictly unequal to: ");
      put_str(actual);
      break;
    case TS_ASSERT_STRICT_EQUAL_OBJECT:
      if (message) { put_str(message); break; }
      put("Values have same structure but are not reference-equal:\n\n");
      put_str(actual);
      put("\n");
      break;
    case TS_ASSERT_DEEP_EQUAL:
      if (message) { put_str(message); break; }
      put("Expected values to be loosely deep-equal:\n\n");
      put_str(actual);
      put("\n\nshould loosely deep-equal\n\n");
      put_str(expected);
      break;
    case TS_ASSERT_NOT_DEEP_EQUAL:
      if (message) { put_str(message); break; }
      put("Expected \"actual\" not to be loosely deep-equal to:\n\n");
      put_str(actual);
      break;
    case TS_ASSERT_NOT_DEEP_STRICT_EQUAL:
      if (message) { put_str(message); break; }
      put("Expected \"actual\" not to be strictly deep-equal to:\n\n");
      put_str(actual);
      put("\n");
      break;
    // The three that keep their comparison under a custom message rather than
    // being replaced by it, which is what node 26 answers and what the
    // documentation does not say.
    default:
      if (message) put_str(message);
      else put(headline(op));
      body(kinds, actual, expected);
      break;
  }
  raise();
}

[[noreturn]] void ts_assert_if_error(TsString *shown) {
  put("ifError got unwanted exception: ");
  put_str(shown);
  raise();
}

[[noreturn]] void ts_assert_fail_match(int32_t negated, TsString *input, TsString *pattern,
                                       TsString *message) {
  if (message) {
    put_str(message);
    raise();
  }
  put(negated ? "The input was expected to not match the regular expression "
              : "The input did not match the regular expression ");
  put_str(pattern);
  put(". Input:\n\n");
  put_str(input);
  put("\n");
  raise();
}

[[noreturn]] void ts_assert_throws(int32_t kind, TsString *text, TsString *message) {
  if (message) {
    put_str(message);
    raise();
  }
  switch (kind) {
    case TS_ASSERT_MISSING_EXCEPTION: put("Missing expected exception."); break;
    case TS_ASSERT_MISSING_REJECTION: put("Missing expected rejection."); break;
    case TS_ASSERT_MESSAGE_UNMATCHED:
      put("The input did not match the regular expression. Input:\n\n'");
      put_str(text);
      put("'\n");
      break;
    case TS_ASSERT_UNWANTED_REJECTION:
      put("Got unwanted rejection.\nActual message: \"");
      put_str(text);
      put("\"");
      break;
    default:
      put("Got unwanted exception.\nActual message: \"");
      put_str(text);
      put("\"");
      break;
  }
  raise();
}

TsString *ts_assert_exc_message(void) {
  void *e = ts_current_exc();
  TsString *msg = e ? ts_assert_error_text(e) : NULL;
  return msg ? msg : ts_str_new_lit("");
}

TsString *ts_assert_exc_text(void) {
  void *e = ts_current_exc();
  return e ? ts_error_to_str(e) : ts_str_new_lit("");
}

TsString *ts_assert_error_text(void *e) {
  if (!e || !tsi_error_msg_off) {
    // A program that declared no `Error` has no layout to read through, and
    // nothing it threw can have been one.
    if (!e) return NULL;
  }
  TsString *m;
  memcpy(&m, (const char *)e + tsi_error_msg_off, sizeof m);
  if (!m) return NULL;
  ts_str_dup(m);
  return m;
}

int32_t ts_assert_bytes_eq(TsArray *a, TsArray *b) {
  if (!a || !b) return a == b;
  if (a->len != b->len || a->elem_size != b->elem_size) return 0;
  return memcmp(a->data, b->data, (size_t)(a->len * a->elem_size)) == 0;
}

// Two values that describe themselves.
//
// Recursive rather than an explicit stack, unlike `ts_json_unknown`: that one
// walks one value and has to reach whatever depth a document arrived at, and
// this one walks two in step and stops at the first place they differ, which
// for anything a test asserts on is the first level. The depth is bounded so a
// document deeper than a stack cannot take the process with it.
static int32_t deep(void *av, void *bv, int32_t strict, int depth) {
  if (depth > 512) {
    tsi_throw_named("RangeError", "Maximum call stack size exceeded");
  }
  uintptr_t ab = (uintptr_t)av;
  uintptr_t bb = (uintptr_t)bv;
  void *a = (void *)(ab & ~(uintptr_t)7);
  void *b = (void *)(bb & ~(uintptr_t)7);
  int sa = a ? tsi_unknown_slot[ab & 7] : TSI_UNK_NULL;
  int sb = b ? tsi_unknown_slot[bb & 7] : TSI_UNK_NULL;
  // `undefined` is the null pointer and `null` is a singleton whose tag is
  // zero, so the two read as one slot and the words tell them apart.
  if (sa == TSI_UNK_NULL || sb == TSI_UNK_NULL) {
    if (sa != sb) return 0;
    // Loosely, `null` and `undefined` are each other; strictly they are not.
    return strict ? av == bv : 1;
  }
  if (sa != sb) return 0;
  switch (sa) {
    case TSI_UNK_STR: return ts_str_eq(a, b);
    case TSI_UNK_NUM: {
      const double x = tsi_num_get(av);
      const double y = tsi_num_get(bv);
      return ts_num_same_value(x, y);
    }
    case TSI_UNK_BOOL: return a == b;
    case TSI_UNK_ARR: {
      tsi_unknown_array_check(a);
      tsi_unknown_array_check(b);
      TsArray *x = a, *y = b;
      if (x->len != y->len) return 0;
      for (int64_t i = 0; i < x->len; i++) {
        void *ex = ts_load_ptr(x->data + i * TS_PTR);
        void *ey = ts_load_ptr(y->data + i * TS_PTR);
        if (!deep(ex, ey, strict, depth + 1)) return 0;
      }
      return 1;
    }
    default: {
      tsi_unknown_record_check(a);
      tsi_unknown_record_check(b);
      // Own keys, both ways: a key one side has and the other has not makes
      // them unequal whatever the shared ones hold, and counting is not enough
      // because the two sets can be the same size and different.
      int64_t slots = tsi_map_slots(a);
      int64_t seen = 0;
      for (int64_t i = 0; i < slots; i++) {
        TsString *key = NULL;
        void *val = NULL;
        if (!tsi_map_at(a, i, &key, &val)) continue;
        seen++;
        // `ts_map_slot` neither adds an entry nor releases what is there,
        // which is the read this wants: a key the other side has not is what
        // makes the two unequal, and `undefined` under a key it does have is
        // not the same answer.
        uint64_t *slot = ts_map_slot(b, 0, key);
        if (!slot) return 0;
        if (!deep(val, tsi_word_ptr(*slot), strict, depth + 1)) return 0;
      }
      int64_t bslots = tsi_map_slots(b);
      int64_t bseen = 0;
      for (int64_t i = 0; i < bslots; i++) {
        TsString *key = NULL;
        void *val = NULL;
        if (tsi_map_at(b, i, &key, &val)) bseen++;
      }
      return seen == bseen;
    }
  }
}

int32_t ts_assert_deep_unknown(void *a, void *b, int32_t strict) {
  if (!tsi_unknown_ready()) {
    trap("the `unknown` encoding was never handed over: `ts_assert_deep_unknown` "
         "needs `Flag::UNKNOWN` in `crates/ferrits/src/rt/assert.rs`");
  }
  return deep(a, b, strict, 0);
}

// Whether a layout declares this name, by the table of its names the
// readers take: each one's length in two bytes of seven bits, then the name.
static int declared_name(TsString *names, TsString *key) {
  const unsigned char *at = (const unsigned char *)tsi_bytes(names);
  const unsigned char *stop = at + names->len;
  while (at < stop) {
    const int64_t n = (int64_t)at[0] << 7 | at[1];
    if (n == key->len && memcmp(at + 2, tsi_bytes(key), (size_t)n) == 0) return 1;
    at += 2 + n;
  }
  return 0;
}

// What two objects hold past the properties their layouts declare, which a
// value read out of a document keeps in a record beside its fields: own
// properties like the declared ones, so node compares them and this does.
// The record names the declared properties too, to say where they stand, and
// those are the fields' to compare. `mode` is 0 loosely, 1 strictly, and 2
// where the expected side need only be found in the actual one.
int32_t ts_assert_deep_rest(TsMap *actual, TsString *names, TsMap *expected, TsString *wanted, int32_t mode) {
  int64_t matched = 0;
  const int64_t slots = expected ? tsi_map_slots(expected) : 0;
  for (int64_t i = 0; i < slots; i++) {
    TsString *key = NULL;
    void *value = NULL;
    if (!tsi_map_at(expected, i, &key, &value) || declared_name(wanted, key)) continue;
    uint64_t *slot = actual && !declared_name(names, key) ? ts_map_slot(actual, 0, key) : NULL;
    if (!slot || !deep(tsi_word_ptr(*slot), value, mode != 0, 1)) return 0;
    matched++;
  }
  if (mode == 2) return 1;
  int64_t held = 0;
  const int64_t own = actual ? tsi_map_slots(actual) : 0;
  for (int64_t i = 0; i < own; i++) {
    TsString *key = NULL;
    void *value = NULL;
    if (tsi_map_at(actual, i, &key, &value) && !declared_name(names, key)) held++;
  }
  return held == matched;
}
