// What a compiled pattern needs from the runtime.
//
// The matching itself is emitted by the compiler and is not here: see
// `crates/ferrits/src/regex/emit.rs`. What is here is the two things a matcher cannot do
// for itself, decoding one character above ASCII and building the strings an
// operation over a whole subject answers with.

#include "rt.h"
#include "text.h"
#include "collections.h"
#include "regexp.h"

#include <stdint.h>
#include <string.h>

// The next position a match could begin at, or -1.
//
// A pattern whose alternatives all start on the same literal byte has nothing
// to try at a position not holding it, and a long subject is mostly such
// positions: the emitted matcher was attempting every one of them, which on a
// nine-kilobyte subject was thirty times node rather than ahead of it. `memchr`
// is the libc routine every fast engine leans on for exactly this and is
// vectorised on every target this builds for.
int64_t ts_re_skip(const char *at, int64_t len, int64_t pos, int32_t byte) {
  if (pos >= len) return -1;
  const char *hit = memchr(at + pos, byte, (size_t)(len - pos));
  return hit ? (int64_t)(hit - at) : -1;
}

// One code point and its width, packed so a matcher gets both from one call:
// the point in the high bits and the width in the low three.
//
// Only reached for a byte with its top bit set, which in a valid subject is
// the start of a two, three or four byte sequence. A subject that is not valid
// UTF-8 cannot reach here: every string in this runtime was built from one.
int64_t ts_re_cp(const char *at, int64_t len, int64_t pos) {
  const unsigned char *p = (const unsigned char *)at;
  int64_t left = len - pos;
  unsigned c = p[0];
  // Each continuation byte is read only once its length has been checked. The
  // subject is valid UTF-8 so every one of them is there, but the last
  // character sits at the end of the buffer and reading past it is a read past
  // the buffer, which is what the sanitiser found.
  if (c < 0xE0u) {
    if (left < 2) return ((int64_t)0xFFFD << 3) | 1;
    return ((int64_t)(((c & 0x1Fu) << 6) | (p[1] & 0x3Fu)) << 3) | 2;
  }
  if (c < 0xF0u) {
    if (left < 3) return ((int64_t)0xFFFD << 3) | 1;
    return ((int64_t)(((c & 0x0Fu) << 12) | ((unsigned)(p[1] & 0x3Fu) << 6)
                      | (p[2] & 0x3Fu))
            << 3)
           | 3;
  }
  if (left < 4) return ((int64_t)0xFFFD << 3) | 1;
  return ((int64_t)(((c & 0x07u) << 18) | ((unsigned)(p[1] & 0x3Fu) << 12)
                    | ((unsigned)(p[2] & 0x3Fu) << 6) | (p[3] & 0x3Fu))
          << 3)
         | 4;
}

// A result being built, in the allocator every other string's bytes come from.
//
// Not `TsBuf`: that grows through `realloc`, and a string's bytes are freed
// through the bump allocator when the string goes. Handing one heap's memory
// to the other is two heaps disagreeing about a block, which showed as an
// allocation count that went negative and would have been worse than that.
typedef struct {
  char *data;
  size_t len, cap;
} ReBuf;

static void re_put(ReBuf *b, const char *p, size_t n) {
  if (!n) return;
  if (b->len + n > b->cap) {
    size_t want = b->cap ? b->cap * 2 : 64;
    while (want < b->len + n) want *= 2;
    char *fresh = tsi_bump_k(want, TS_K_STR_DATA);
    if (b->len) memcpy(fresh, b->data, b->len);
    if (b->cap) tsi_bump_free(b->data, b->cap);
    b->data = fresh;
    b->cap = want;
  }
  memcpy(b->data + b->len, p, n);
  b->len += n;
}

// The buffer as a string.
//
// A flat string's bytes are exactly its length and a terminator, because that
// is the size its release gives back. The buffer grew in powers of two, so the
// last step is a copy into a block of the right size; without it the release
// handed the allocator a smaller block than it took and the difference was
// lost, forty-eight bytes at a time.
static TsString *re_take(ReBuf *b) {
  // A replacement meets what is either side of it, and either seam may be the
  // two halves of a pair.
  if (b->len) b->len = (size_t)tsi_wtf8_canon(b->data, (int64_t)b->len);
  char *exact = tsi_bump_k(b->len + 1, TS_K_STR_DATA);
  if (b->len) memcpy(exact, b->data, b->len);
  exact[b->len] = 0;
  if (b->cap) tsi_bump_free(b->data, b->cap);
  return tsi_str_alloc(exact, (int64_t)b->len);
}

// The matcher the compiler emitted for one pattern: where a match starting at
// or after `from` begins, or -1, with the byte offsets of the whole match and
// of every group written into `caps`.
typedef int64_t (*TsReFn)(const char *d, int64_t len, int64_t from, int64_t *caps);

// What fits without asking the caller for room. A pattern with more groups is
// refused where it is written and where it is built, so nothing here can
// overflow it.
#define TS_RE_MAX_CAPS 64

// One matcher, whichever engine holds it.
//
// A pattern written down is a function the compiler emitted; one that arrived
// as a string is an object the runtime parsed. Every operation below wants the
// same thing from either, so it asks through here rather than knowing which it
// has. `rx` is null for the emitted kind, and that is the whole of the
// difference.
static int64_t re_run(void *fn, TsRegExp *rx, TsString *s, const char *d, int64_t from,
                      int64_t *caps) {
  if (rx) return tsi_regexp_find(rx, d, s->len, from, s->u16len == s->len, caps);
  return ((TsReFn)fn)(d, s->len, from, caps);
}

// How many groups the matcher fills, which the emitted kind is told and the
// parsed kind knows.
static int32_t re_groups(TsRegExp *rx, int32_t declared) {
  return rx ? tsi_regexp_groups(rx) : declared;
}

int32_t ts_re_test(TsString *s, void *fn, TsRegExp *rx) {
  if (!s) return 0;
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  const char *d = ts_str_flatten(s);
  return re_run(fn, rx, s, d, 0, caps) >= 0;
}

// Where a match begins, as the UTF-16 index a program counts in, or -1.
double ts_re_search(TsString *s, void *fn, TsRegExp *rx) {
  if (!s) return -1;
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  const char *d = ts_str_flatten(s);
  int64_t at = re_run(fn, rx, s, d, 0, caps);
  if (at < 0) return -1;
  return (double)tsi_str_u16_at(s, at);
}

// The bytes of a match, for a caller stepping them itself. `caps` is the
// caller's, so the group offsets are readable after this returns.
int64_t ts_re_find(TsString *s, void *fn, TsRegExp *rx, int64_t from, int64_t *caps) {
  if (!s) return -1;
  const char *d = ts_str_flatten(s);
  if (from > s->len) return -1;
  return re_run(fn, rx, s, d, from, caps);
}

// Where the next attempt starts after a match, which is one character on when
// the match was empty. Without that a pattern that matches nothing would find
// the same nothing forever.
static int64_t after(const char *d, int64_t len, int64_t start, int64_t end) {
  if (end > start) return end;
  if (end >= len) return len + 1;
  int64_t w = ts_re_cp(d + end, len, end) & 7;
  unsigned char c = (unsigned char)d[end];
  return end + (c < 0x80 ? 1 : w);
}

// The group a name in a replacement refers to, or -1. `names` is one name
// per group from the whole match on, NUL-separated, an empty one for a group
// with no name.
static int named_group(const char *names, int32_t ngroups, const char *name, size_t len) {
  const char *p = names;
  for (int g = 0; g <= ngroups; g++) {
    size_t l = strlen(p);
    if (l == len && memcmp(p, name, len) == 0) return g;
    p += l + 1;
  }
  return -1;
}

// One replacement written into the buffer, expanding what the standard calls
// `GetSubstitution`: `$$` is a dollar, `$&` the whole match, `` $` `` and `$'`
// what comes before and after it, `$1` a group and `$<name>` a named one.
static void expand(ReBuf *out, const char *d, int64_t len, TsString *rep, const int64_t *caps,
                   int32_t ngroups, const char *names) {
  const char *r = ts_str_flatten(rep);
  int64_t n = rep->len;
  for (int64_t i = 0; i < n; i++) {
    if (r[i] != '$' || i + 1 >= n) {
      re_put(out, r + i, 1);
      continue;
    }
    char c = r[i + 1];
    if (c == '$') {
      re_put(out, "$", 1);
      i++;
    } else if (c == '&') {
      re_put(out, d + caps[0], (size_t)(caps[1] - caps[0]));
      i++;
    } else if (c == '`') {
      re_put(out, d, (size_t)caps[0]);
      i++;
    } else if (c == '\'') {
      re_put(out, d + caps[1], (size_t)(len - caps[1]));
      i++;
    } else if (c == '<' && names) {
      const char *close = memchr(r + i + 2, '>', (size_t)(n - i - 2));
      if (!close) {
        re_put(out, r + i, 1);
        continue;
      }
      int g = named_group(names, ngroups, r + i + 2, (size_t)(close - (r + i + 2)));
      if (g > 0 && caps[2 * g] >= 0) re_put(out, d + caps[2 * g], (size_t)(caps[2 * g + 1] - caps[2 * g]));
      i = close - r;
    } else if (c >= '0' && c <= '9') {
      int g = c - '0';
      int64_t used = 1;
      if (i + 2 < n && r[i + 2] >= '0' && r[i + 2] <= '9'
          && (g * 10 + (r[i + 2] - '0')) <= ngroups) {
        g = g * 10 + (r[i + 2] - '0');
        used = 2;
      }
      if (g < 1 || g > ngroups) {
        re_put(out, r + i, 1);
        continue;
      }
      int64_t gs = caps[2 * g], ge = caps[2 * g + 1];
      if (gs >= 0) re_put(out, d + gs, (size_t)(ge - gs));
      i += used;
    } else {
      re_put(out, r + i, 1);
    }
  }
}

TsString *ts_re_replace(TsString *s, void *fn, TsRegExp *rx, int32_t ngroups, TsString *rep,
                        int32_t global, TsString *namestr) {
  if (!s) return NULL;
  const char *d = ts_str_flatten(s);
  int64_t len = s->len;
  ngroups = re_groups(rx, ngroups);
  const char *names = rx ? tsi_regexp_names(rx) : namestr ? ts_str_flatten(namestr) : NULL;
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  ReBuf out = {0};
  int64_t at = 0;
  int any = 0;
  while (at <= len) {
    int64_t start = re_run(fn, rx, s, d, at, caps);
    if (start < 0) break;
    any = 1;
    re_put(&out, d + at, (size_t)(start - at));
    expand(&out, d, len, rep, caps, ngroups, names);
    at = after(d, len, start, caps[1]);
    if (!global) break;
    // An empty match keeps the character it stood before.
    if (caps[1] == start && at <= len && at > start) {
      re_put(&out, d + start, (size_t)(at - start));
    }
  }
  if (!any) {
    if (out.cap) tsi_bump_free(out.data, out.cap);
    ts_str_dup(s);
    return s;
  }
  if (at < len) re_put(&out, d + at, (size_t)(len - at));
  return re_take(&out);
}

TsArray *ts_re_split(TsString *s, void *fn, TsRegExp *rx) {
  TsArray *parts = ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (!s) return parts;
  const char *d = ts_str_flatten(s);
  int64_t len = s->len;
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  // Splitting the empty string on a pattern that matches it answers nothing,
  // which is the one case the loop below would get wrong.
  if (len == 0) {
    if (re_run(fn, rx, s, d, 0, caps) < 0) {
      TsString **slot = ts_array_push_slot(parts);
      *slot = tsi_str_sub(s, 0, 0);
    }
    return parts;
  }
  int64_t at = 0, from = 0;
  while (at <= len) {
    int64_t start = re_run(fn, rx, s, d, at, caps);
    if (start < 0 || start >= len) break;
    if (caps[1] == start) {
      // An empty match splits between characters rather than at one.
      at = after(d, len, start, caps[1]);
      if (start == from) continue;
      TsString **slot = ts_array_push_slot(parts);
      *slot = tsi_str_sub(s, from, start);
      from = start;
      continue;
    }
    TsString **slot = ts_array_push_slot(parts);
    *slot = tsi_str_sub(s, from, start);
    from = caps[1];
    at = caps[1];
  }
  TsString **slot = ts_array_push_slot(parts);
  *slot = tsi_str_sub(s, from, len);
  return parts;
}

// What `String.prototype.match` answers without `g`: the whole match and each
// group, or nothing.
TsArray *ts_re_match(TsString *s, void *fn, TsRegExp *rx, int32_t ngroups) {
  // A match that is not there is the program's `null`, which is a singleton
  // the emitted module owns rather than the null pointer: that one is
  // `undefined`, and a program can tell the two apart.
  if (!s) return tsi_null;
  const char *d = ts_str_flatten(s);
  ngroups = re_groups(rx, ngroups);
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  if (re_run(fn, rx, s, d, 0, caps) < 0) return tsi_null;
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (int g = 0; g <= ngroups; g++) {
    TsString **slot = ts_array_push_slot(out);
    int64_t a = caps[2 * g], b = caps[2 * g + 1];
    *slot = a < 0 ? NULL : tsi_str_sub(s, a, b);
  }
  return out;
}

// Every match, which is what `match` with `g` answers: the matched text alone,
// with no groups.
// What `exec` and a non-global `match` answer: the groups, and the two
// properties node hangs off the same object.
//
// The array is the *first field*, so every operation over one works on this
// unchanged: indexing, `length`, the element operations and the count are all
// at the offsets `TsArray` puts them at. What is past the end is the pair a
// plain array has no room for. That is what makes an array carrying properties
// representable here without arrays growing a property bag.
typedef struct {
  TsArray a;
  int64_t index;
  TsString *input;
  // Each group's name in group order, as NUL-separated text with an empty name
  // for a group that has none, so `.groups` can be built without the pattern.
  // Null when the pattern declared none, which is what makes `.groups`
  // `undefined` rather than an empty object, as node has it.
  //
  // A copy, because the result outlives the pattern: a program that calls
  // `exec` and never names the pattern again has released it by the time
  // `.groups` is read, and the names it parsed went with it.
  char *names;
  size_t names_len;
  // ES2022 `d` flag: UTF-16 start/end index pairs per capture group (or -1/-1
  // when unmatched), or NULL when `d` is unset.
  int64_t *indices;
  size_t indices_len;
} TsMatch;

extern const TsElemOps ts_elem_match;

static TsArray *build_match(TsString *s, const int64_t *caps, int32_t ngroups,
                            const char *names, int32_t has_indices) {
  TsMatch *m = tsi_bump_k(sizeof(TsMatch), TS_K_ARRAY_HDR);
  m->a.rc = 1;
  m->a.kind = (int32_t)(TS_OBJ_ARRAY | TS_ARRAY_MATCH);
  m->a.len = ngroups + 1;
  m->a.cap = ngroups + 1;
  m->a.elem_size = TS_PTR;
  m->a.eops = &ts_elem_str;
  m->a.data = tsi_payload_alloc((size_t)(m->a.cap * TS_PTR), 0);
  m->a.owner = NULL;
  m->names = NULL;
  m->names_len = 0;
  m->indices = NULL;
  m->indices_len = 0;
  if (has_indices) {
    size_t want = (size_t)(ngroups + 1) * 2 * sizeof(int64_t);
    m->indices = tsi_xalloc_k(want, TS_K_MISC);
    m->indices_len = want;
  }
  for (int32_t g = 0; g <= ngroups; g++) {
    int64_t x = caps[2 * g], y = caps[2 * g + 1];
    TsString *piece = x < 0 ? NULL : tsi_str_sub(s, x, y);
    ts_store_ptr(m->a.data + g * TS_PTR, piece);
    if (m->indices) {
      if (x < 0) {
        m->indices[2 * g] = -1;
        m->indices[2 * g + 1] = -1;
      } else {
        m->indices[2 * g] = tsi_str_u16_at(s, x);
        m->indices[2 * g + 1] = tsi_str_u16_at(s, y);
      }
    }
  }
  m->index = tsi_str_u16_at(s, caps[0]);
  ts_str_dup(s);
  m->input = s;
  if (names) {
    size_t want = 0;
    const char *q = names;
    for (int32_t g = 0; g <= ngroups; g++) {
      size_t l = strlen(q);
      want += l + 1;
      q += l + 1;
    }
    m->names = tsi_xalloc_k(want, TS_K_MISC);
    memcpy(m->names, names, want);
    m->names_len = want;
  }
  return &m->a;
}

// Whether a result is one `exec` built rather than the plain array of every
// match, which `match` answers with `g` and which carries none of the three
// properties: node reads each of them as `undefined` there.
int32_t ts_match_carries(TsArray *a) { return ((uint32_t)a->kind & TS_ARRAY_MATCH) != 0; }

// `.groups`: the named groups as a record, or `undefined` where the pattern
// declared none.
void *ts_match_groups(TsArray *a) {
  if (!ts_match_carries(a)) return NULL;
  TsMatch *m = (TsMatch *)(void *)a;
  if (!m->names) return NULL;
  TsMap *g = ts_map_new(1, &ts_elem_str, &ts_elem_str);
  // node's `groups` has no prototype, and prints as one that has none.
  tsi_map_null_proto(g);
  const char *p = m->names;
  for (int64_t i = 0; i < a->len; i++) {
    size_t n = strlen(p);
    if (n) {
      char *kb = tsi_bump_k(n + 1, TS_K_STR_DATA);
      memcpy(kb, p, n + 1);
      TsString *key = tsi_str_known(kb, (int64_t)n, tsi_utf8_measure(kb, n));
      TsString *val = ts_load_ptr(a->data + i * TS_PTR);
      if (val) ts_str_dup(val);
      uint64_t *slot = ts_map_insert(g, 0, key);
      *slot = tsi_ptr_word(val);
      ts_str_drop(key);
    }
    p += n + 1;
  }
  return g;
}

TsArray *ts_match_indices(TsArray *a) {
  if (!ts_match_carries(a)) return NULL;
  TsMatch *m = (TsMatch *)(void *)a;
  if (!m->indices) return NULL;
  int64_t n = a->len;
  TsArray *out = ts_array_new(TS_PTR, n, &ts_elem_array);
  for (int64_t g = 0; g < n; g++) {
    int64_t start = m->indices[2 * g];
    int64_t end = m->indices[2 * g + 1];
    if (start < 0) {
      ts_store_ptr(out->data + g * TS_PTR, NULL);
    } else {
      TsArray *pair = ts_array_new(8, 2, NULL);
      double *pd = (double *)(void *)pair->data;
      pd[0] = (double)start;
      pd[1] = (double)end;
      ts_store_ptr(out->data + g * TS_PTR, pair);
    }
  }
  return out;
}

TsArray *ts_re_exec(TsString *s, void *fn, TsRegExp *rx, int32_t ngroups,
                    TsString *namestr) {
  const char *names = namestr ? ts_str_flatten(namestr) : NULL;
  if (!s) return (TsArray *)(void *)tsi_null;
  const char *d = ts_str_flatten(s);
  int32_t has_indices = rx ? ts_regexp_has_indices(rx) : ((ngroups & (1 << 30)) != 0);
  ngroups = re_groups(rx, ngroups & 0x3FFFFFFF);
  if (rx) names = tsi_regexp_names(rx);
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  // A global pattern carries on from where it left off and moves the cursor,
  // which is what makes `while ((m = re.exec(s)))` walk every match.
  int64_t from = rx ? tsi_regexp_cursor(rx, s) : 0;
  if (from > s->len || re_run(fn, rx, s, d, from, caps) < 0) {
    if (rx) tsi_regexp_reset(rx);
    return (TsArray *)(void *)tsi_null;
  }
  if (rx) tsi_regexp_advance(rx, s, caps[0], caps[1]);

  return build_match(s, caps, ngroups, names, has_indices);
}

// Every match, as an iterator over the results. `matchAll` is the one operation
// that hands back the results rather than the strings, which is what makes a
// group readable per match.
TsIter *ts_re_match_iter(TsString *s, void *fn, TsRegExp *rx, int32_t ngroups,
                         TsString *namestr) {
  const char *names = namestr ? ts_str_flatten(namestr) : NULL;
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_match);
  if (s) {
    const char *d = ts_str_flatten(s);
    int64_t len = s->len;
    int32_t has_indices = rx ? ts_regexp_has_indices(rx) : ((ngroups & (1 << 30)) != 0);
    ngroups = re_groups(rx, ngroups & 0x3FFFFFFF);
    if (rx) names = tsi_regexp_names(rx);
    int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
    int64_t at = 0;
    while (at <= len) {
      int64_t start = re_run(fn, rx, s, d, at, caps);
      if (start < 0) break;
      TsArray *one = build_match(s, caps, ngroups, names, has_indices);
      ts_store_ptr(ts_array_push_slot(out), one);
      at = after(d, len, start, caps[1]);
    }
  }
  TsIter *it = ts_iter_new(out);
  ts_array_drop(out);
  return it;
}

// The index is where the match began, in the units a program counts in.
double ts_match_index(TsArray *a) {
  if (!ts_match_carries(a)) return tsi_opt_num_absent();
  return (double)((TsMatch *)(void *)a)->index;
}

// The subject, which the result goes on holding, so the caller gets a
// reference of its own rather than the one the object keeps.
TsString *ts_match_input(TsArray *a) {
  if (!ts_match_carries(a)) return NULL;
  TsString *in = ((TsMatch *)(void *)a)->input;
  ts_str_dup(in);
  return in;
}

TsArray *ts_re_match_all(TsString *s, void *fn, TsRegExp *rx);

// `match` over a pattern built at run time, which is `exec` without `g` and
// every match with it. Which one is the object's own flag, so it is asked
// here rather than where the call was compiled. A global match starts from
// the beginning and leaves `lastIndex` at zero, as node's does.
TsArray *ts_re_match_dyn(TsString *s, TsRegExp *rx) {
  if (!ts_regexp_global(rx)) return ts_re_exec(s, NULL, rx, 0, NULL);
  tsi_regexp_reset(rx);
  TsArray *out = ts_re_match_all(s, NULL, rx);
  tsi_regexp_reset(rx);
  return out;
}

// The array's own release, plus the subject and the two extra fields. A match
// released as an array, which is what one held as a `string[]` is, reaches the
// same blocks through `TS_ARRAY_MATCH`.
void ts_match_drop(TsArray *a);
TS_ELEM_OPS(ts_elem_match, TsArray, ts_array_dup, ts_match_drop);

void ts_match_drop(TsArray *a) {
  // `null`, which is what a failed match answers, is persistent like a literal.
  if (!a || tsi_rc_read(&a->rc) == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if ((a->kind & TS_KIND_MASK) != TS_OBJ_ARRAY)
    rc_fail("drop of a match with a corrupt kind, probably already freed", a);
#endif
  // And the other way round: a slot that may hold either answers this release
  // for an ordinary array too, `s.match(re) ?? ["none"]` being one.
  if (((uint32_t)a->kind & TS_ARRAY_MATCH) == 0) {
    ts_array_drop(a);
    return;
  }
  // Through the two halves of the encoding, as every release is: a match
  // handed to another thread carries a shared count, which a plain decrement
  // read as one already past its last reference.
  if (!tsi_rc_release(&a->rc)) return;
  for (int64_t i = 0; i < a->len; i++) ts_str_drop(ts_load_ptr(a->data + i * TS_PTR));
  tsi_match_free_blocks(a);
}

void tsi_match_free_blocks(TsArray *a) {
  TsMatch *m = (TsMatch *)(void *)a;
  tsi_array_payload_free(a);
  ts_str_drop(m->input);
  if (m->names) {
    tsi_stat_release(m->names_len);
    free(m->names);
  }
  if (m->indices) {
    tsi_stat_release(m->indices_len);
    free(m->indices);
  }
  tsi_bump_free(m, sizeof(TsMatch));
}

TsArray *ts_re_match_all(TsString *s, void *fn, TsRegExp *rx) {
  if (!s) return tsi_null;
  const char *d = ts_str_flatten(s);
  int64_t len = s->len;
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  int64_t at = 0;
  int any = 0;
  while (at <= len) {
    int64_t start = re_run(fn, rx, s, d, at, caps);
    if (start < 0) break;
    any = 1;
    TsString **slot = ts_array_push_slot(out);
    *slot = tsi_str_sub(s, caps[0], caps[1]);
    at = after(d, len, start, caps[1]);
  }
  if (!any) {
    ts_array_drop(out);
    return tsi_null;
  }
  return out;
}

// A replacement whose replacer is a function, which the standard calls with
// the match, then each group, then where the match was and the whole subject.
//
// The arity is a case per group count rather than anything variadic: the
// compiler gives the lambda the full parameter list from the pattern, so the
// two agree by construction, and a call through a pointer has to know its
// signature. Sixteen groups is where the cases stop, and a pattern with more is
// refused where it is written.
#define TS_RE_FN_MAX_GROUPS 16

static TsString *call_replacer(TsClosureRef c, int32_t n, TsString **g, double at,
                               TsString *s) {
  void *e = c.env;
  switch (n) {
    case 0: {
      TsString *(*f)(void *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], at, s, 3);
    }
    case 1: {
      TsString *(*f)(void *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], at, s, 4);
    }
    case 2: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], at, s, 5);
    }
    case 3: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], at, s, 6);
    }
    case 4: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], at, s, 7);
    }
    case 5: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], at, s, 8);
    }
    case 6: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], at, s, 9);
    }
    case 7: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], at, s, 10);
    }
    case 8: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], at, s, 11);
    }
    case 9: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], at, s, 12);
    }
    case 10: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], g[10], at, s, 13);
    }
    case 11: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], g[10], g[11], at, s, 14);
    }
    case 12: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], g[10], g[11], g[12], at, s, 15);
    }
    case 13: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], g[10], g[11], g[12], g[13], at, s, 16);
    }
    case 14: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], g[10], g[11], g[12], g[13], g[14], at, s, 17);
    }
    case 15: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15], at, s, 18);
    }
    default: {
      TsString *(*f)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t) = (TsString * (*)(void *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, TsString *, double, TsString *, int64_t))c.code;
      return f(e, g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15], g[16], at, s, 19);
    }
  }
}

// The replacer over a pattern built at run time. Its arguments past the match
// are `any`s whose meaning the pattern's group count decides as it runs: each
// group, then the offset, the subject and, where a group is named, the groups.
// The callback takes `nparams` of them, the match included, as words.
#define TS_RE_DYN_MAX_PARAMS 8

static TsString *call_dyn_replacer(TsClosureRef c, int32_t n, void **a) {
  void *e = c.env;
  typedef TsString *R;
  switch (n) {
    case 1: return ((R(*)(void *, void *, int64_t))c.code)(e, a[0], 1);
    case 2: return ((R(*)(void *, void *, void *, int64_t))c.code)(e, a[0], a[1], 2);
    case 3: return ((R(*)(void *, void *, void *, void *, int64_t))c.code)(e, a[0], a[1], a[2], 3);
    case 4:
      return ((R(*)(void *, void *, void *, void *, void *, int64_t))c.code)(e, a[0], a[1], a[2], a[3], 4);
    case 5:
      return ((R(*)(void *, void *, void *, void *, void *, void *, int64_t))c.code)(e, a[0], a[1], a[2], a[3],
                                                                                  a[4], 5);
    case 6:
      return ((R(*)(void *, void *, void *, void *, void *, void *, void *, int64_t))c.code)(
          e, a[0], a[1], a[2], a[3], a[4], a[5], 6);
    case 7:
      return ((R(*)(void *, void *, void *, void *, void *, void *, void *, void *, int64_t))c.code)(
          e, a[0], a[1], a[2], a[3], a[4], a[5], a[6], 7);
    default:
      return ((R(*)(void *, void *, void *, void *, void *, void *, void *, void *, void *, int64_t))c.code)(
          e, a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], 8);
  }
}

static void *dyn_group(TsString *s, const int64_t *caps, int32_t k) {
  int64_t a = caps[2 * k], b = caps[2 * k + 1];
  return a < 0 ? NULL : tsi_unknown(tsi_str_sub(s, a, b), TSI_UNK_STR);
}

TsString *ts_re_replace_dyn_fn(TsString *s, TsRegExp *rx, void *closure, int32_t nparams,
                               int32_t global) {
  if (!s || !closure) return s;
  if (nparams < 1) nparams = 1;
  if (nparams > TS_RE_DYN_MAX_PARAMS) nparams = TS_RE_DYN_MAX_PARAMS;
  TsClosureRef c = *(TsClosureRef *)closure;
  const char *d = ts_str_flatten(s);
  int64_t len = s->len;
  int32_t ngroups = tsi_regexp_groups(rx);
  const char *names = tsi_regexp_names(rx);
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  ReBuf out = {0};
  int64_t at = 0;
  int any = 0;
  while (at <= len) {
    int64_t start = re_run(NULL, rx, s, d, at, caps);
    if (start < 0) break;
    any = 1;
    re_put(&out, d + at, (size_t)(start - at));
    void *args[TS_RE_DYN_MAX_PARAMS] = {0};
    args[0] = tsi_str_sub(s, caps[0], caps[1]);
    for (int32_t i = 1; i < nparams; i++) {
      int32_t k = i;
      if (k <= ngroups) {
        args[i] = dyn_group(s, caps, k);
      } else if (k == ngroups + 1) {
        args[i] = tsi_unknown_num((double)tsi_str_u16_at(s, caps[0]));
      } else if (k == ngroups + 2) {
        ts_str_dup(s);
        args[i] = tsi_unknown(s, TSI_UNK_STR);
      } else if (k == ngroups + 3 && names) {
        TsMap *g = ts_map_new(1, &ts_elem_str, tsi_unknown_ops);
        tsi_map_null_proto(g);
        const char *p = names;
        for (int32_t gi = 0; gi <= ngroups; gi++) {
          size_t n = strlen(p);
          if (n && gi > 0) {
            char *kb = tsi_bump_k(n + 1, TS_K_STR_DATA);
            memcpy(kb, p, n + 1);
            TsString *key = tsi_str_known(kb, (int64_t)n, tsi_utf8_measure(kb, n));
            uint64_t *slot = ts_map_insert(g, 0, key);
            *slot = tsi_ptr_word(dyn_group(s, caps, gi));
            ts_str_drop(key);
          }
          p += n + 1;
        }
        args[i] = tsi_unknown(g, TSI_UNK_REC);
      }
    }
    TsString *rep = call_dyn_replacer(c, nparams, args);
    if (rep) {
      re_put(&out, ts_str_flatten(rep), (size_t)rep->len);
      ts_str_drop(rep);
    }
    ts_str_drop(args[0]);
    for (int32_t i = 1; i < nparams; i++) {
      if (args[i]) tsi_unknown_ops->drop(args[i]);
    }
    int64_t nxt = after(d, len, start, caps[1]);
    if (caps[1] == start && nxt <= len && nxt > start) {
      re_put(&out, d + start, (size_t)(nxt - start));
    }
    at = nxt;
    if (!global) break;
  }
  if (!any) {
    if (out.cap) tsi_bump_free(out.data, out.cap);
    ts_str_dup(s);
    return s;
  }
  if (at < len) re_put(&out, d + at, (size_t)(len - at));
  return re_take(&out);
}

TsString *ts_re_replace_fn(TsString *s, void *fn, TsRegExp *rx, int32_t ngroups, void *closure,
                           int32_t global) {
  if (!s || !closure) return s;
  TsClosureRef c = *(TsClosureRef *)closure;
  const char *d = ts_str_flatten(s);
  int64_t len = s->len;
  ngroups = re_groups(rx, ngroups);
  int64_t caps[2 + 2 * TS_RE_MAX_CAPS];
  ReBuf out = {0};
  int64_t at = 0;
  int any = 0;
  while (at <= len) {
    int64_t start = re_run(fn, rx, s, d, at, caps);
    if (start < 0) break;
    any = 1;
    re_put(&out, d + at, (size_t)(start - at));
    // The pieces the replacer is handed. A group that did not take part is
    // `undefined`, which is the null pointer here.
    TsString *g[TS_RE_FN_MAX_GROUPS + 2];
    g[0] = tsi_str_sub(s, caps[0], caps[1]);
    for (int k = 1; k <= ngroups && k <= TS_RE_FN_MAX_GROUPS + 1; k++) {
      int64_t a = caps[2 * k], b = caps[2 * k + 1];
      g[k] = a < 0 ? NULL : tsi_str_sub(s, a, b);
    }
    TsString *rep = call_replacer(c, ngroups, g, (double)tsi_str_u16_at(s, caps[0]), s);
    if (rep) {
      re_put(&out, ts_str_flatten(rep), (size_t)rep->len);
      ts_str_drop(rep);
    }
    for (int k = 0; k <= ngroups && k <= TS_RE_FN_MAX_GROUPS + 1; k++) ts_str_drop(g[k]);
    int64_t nxt = after(d, len, start, caps[1]);
    if (caps[1] == start && nxt <= len && nxt > start) {
      re_put(&out, d + start, (size_t)(nxt - start));
    }
    at = nxt;
    if (!global) break;
  }
  if (!any) {
    if (out.cap) tsi_bump_free(out.data, out.cap);
    ts_str_dup(s);
    return s;
  }
  if (at < len) re_put(&out, d + at, (size_t)(len - at));
  return re_take(&out);
}
