// `node:assert`: the message a failure carries, and the one comparison the
// compiler cannot emit.
//
// Nothing here compares two values of known types. That walk is emitted where
// the call is, in `src/build/lower/assert.rs`, because the two types are known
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

// Whether node prints the two values on one line.
//
// `assertion_error.js` asks three things: that both render on one line, that
// the two together are at most twelve characters, and that neither is an
// object. The last is the compiler's answer rather than this file's, because a
// rendering is text and says nothing about what it came from. The zero case is
// node's own exception to it: `0` and `-0` are `===` to each other, so the
// short form would read as a contradiction.
static int short_form(int32_t scalars, TsString *a, TsString *b) {
  if (!scalars) return 0;
  if (a->len + b->len > 12) return 0;
  if (memchr(ts_str_flatten(a), '\n', (size_t)a->len)) return 0;
  if (memchr(ts_str_flatten(b), '\n', (size_t)b->len)) return 0;
  int za = a->len == 1 && ts_str_flatten(a)[0] == '0';
  int zb = b->len == 1 && ts_str_flatten(b)[0] == '0';
  int na = a->len == 2 && memcmp(ts_str_flatten(a), "-0", 2) == 0;
  int nb = b->len == 2 && memcmp(ts_str_flatten(b), "-0", 2) == 0;
  if ((za && nb) || (na && zb)) return 0;
  return 1;
}

// What node writes under the headline for a comparison that failed.
//
// The short form is exact. The long one is node's own layout for two values
// that each render on one line; where either is longer than that node runs a
// line diff over the two renderings instead, which is the divergence
// `ROADMAP.md` names.
static void body(int32_t scalars, TsString *a, TsString *b) {
  if (short_form(scalars, a, b)) {
    put("\n\n");
    put_str(a);
    put(" !== ");
    put_str(b);
    put("\n");
    return;
  }
  put("\n+ actual - expected\n\n+ ");
  put_str(a);
  put("\n- ");
  put_str(b);
  put("\n");
}

[[noreturn]] void ts_assert_fail(TsString *message, TsString *fallback) {
  put_str(message ? message : fallback);
  raise();
}

[[noreturn]] void ts_assert_fail_cmp(int32_t op, int32_t scalars, TsString *actual,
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
      body(scalars, actual, expected);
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

TsString *ts_assert_regexp_text(void *rx) {
  TsString *src = ts_regexp_source(rx);
  TsString *flags = ts_regexp_flags(rx);
  TsBuf b = {NULL, 0, 0};
  tsi_buf_put(&b, "/", 1);
  if (src) tsi_buf_put(&b, ts_str_flatten(src), (size_t)src->len);
  tsi_buf_put(&b, "/", 1);
  if (flags) tsi_buf_put(&b, ts_str_flatten(flags), (size_t)flags->len);
  size_t n = b.len;
  char *bytes = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(bytes, b.data, n);
  bytes[n] = 0;
  free(b.data);
  ts_str_drop(src);
  ts_str_drop(flags);
  int64_t u16 = tsi_utf8_measure(bytes, n);
  if (u16 < 0) u16 = (int64_t)n;
  return tsi_str_known(bytes, (int64_t)n, u16);
}

int32_t ts_assert_num_is(double a, double b) {
  if (isnan(a) && isnan(b)) return 1;
  if (a == 0 && b == 0) return signbit(a) == signbit(b);
  return a == b;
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
      double x, y;
      memcpy(&x, a, sizeof x);
      memcpy(&y, b, sizeof y);
      return ts_assert_num_is(x, y);
    }
    case TSI_UNK_BOOL: return a == b;
    case TSI_UNK_ARR: {
      tsi_unknown_array_check(a);
      tsi_unknown_array_check(b);
      TsArray *x = a, *y = b;
      if (x->len != y->len) return 0;
      for (int64_t i = 0; i < x->len; i++) {
        void *ex, *ey;
        memcpy(&ex, x->data + i * 8, sizeof ex);
        memcpy(&ey, y->data + i * 8, sizeof ey);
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
        void *other;
        memcpy(&other, slot, sizeof other);
        if (!deep(val, other, strict, depth + 1)) return 0;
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
         "needs `Flag::UNKNOWN` in `src/rt/assert.rs`");
  }
  return deep(a, b, strict, 0);
}
