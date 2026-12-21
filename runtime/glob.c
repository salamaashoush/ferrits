// `fs.glob`, `fs.globSync`, `fsPromises.glob` and `path.matchesGlob`.
//
// Node's own, transcribed rather than reimplemented, for the reason `path.c`
// gives: the answers are full of cases nobody would arrive at twice the same
// way. What node runs is two programs, and both are here. The matcher is
// minimatch, with the options node's `createMatcher` gives it: braces are
// expanded first, each segment is parsed into the tree its extglobs make, and
// a segment that is not a plain string becomes a regular expression this
// runtime's own `RegExp` compiles. The walk is `lib/internal/fs/glob.js`: a
// stack of directories, each carrying which positions of which patterns have
// reached it, and a result where a position is the last.
//
// The matcher this replaced was a bitset over segments written from the
// description of a glob rather than from minimatch. It pruned as well and it
// agreed with node on the patterns it was tested with, but it answered a walk
// level by level where node answers depth first and last sibling first, it
// took `..` and a trailing `.` literally, it had no extglobs, and it read a
// backslash as an escape where node's options make one a separator. Each of
// those is an order or a set a program prints.
//
// **Every backslash in a pattern is a separator.** Node passes
// `windowsPathsNoEscape` on every platform, so minimatch rewrites `\` to `/`
// before anything else looks at the pattern. That is why nothing below
// handles an escape: by the time a pattern is parsed it cannot hold one.
//
// Nothing here is counted but what crosses to the program: a path, a
// `Dirent`, and the `RegExp` behind a segment. The rest is an arena the walk
// owns and frees in one go, for the reason `buf.h` gives for its own bytes.
#include "async.h"
#include "collections.h"
#include "except.h"
#include "fs.h"
#include "path.h"
#include "regexp.h"
#include "rt.h"
#include "text.h"
#include "url.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

// Node matches without regard to case where the filesystem usually does.
#if defined(__APPLE__)
#define GLOB_NOCASE 1
#else
#define GLOB_NOCASE 0
#endif

// ------------------------------------------------------------------ scratch

typedef struct Blk {
  struct Blk *next;
  size_t used, cap;
  // The caller's own memory, on its stack, and not this file's to free.
  int borrowed;
} Blk;

#define BLK_HEAD ((sizeof(Blk) + 15) & ~(size_t)15)

typedef struct {
  Blk *head;
} Arena;

// Each block twice the last, from a kilobyte: one compiled pattern is a few
// hundred bytes and is kept, and a walk of a large tree is megabytes.
static void *ar_alloc(Arena *a, size_t n) {
  n = (n + 15) & ~(size_t)15;
  Blk *b = a->head;
  if (!b || b->used + n > b->cap) {
    size_t cap = !b ? 1024 : b->cap < 32768 ? b->cap * 2 : 65536;
    if (cap < n) cap = n;
    b = malloc(BLK_HEAD + cap);
    if (!b) trap("out of memory in a glob");
    b->next = a->head;
    b->used = 0;
    b->cap = cap;
    b->borrowed = 0;
    a->head = b;
  }
  char *p = (char *)b + BLK_HEAD + b->used;
  b->used += n;
  return p;
}

// Start an arena in memory the caller has, which is what lets one path be
// split and matched without asking the allocator for anything.
static void ar_borrow(Arena *a, void *memory, size_t n) {
  Blk *b = memory;
  b->next = NULL;
  b->used = 0;
  b->cap = n - BLK_HEAD;
  b->borrowed = 1;
  a->head = b;
}

static void ar_free(Arena *a) {
  for (Blk *b = a->head; b;) {
    Blk *next = b->next;
    if (!b->borrowed) free(b);
    b = next;
  }
  a->head = NULL;
}

static char *ar_dup(Arena *a, const char *s, size_t n) {
  char *p = ar_alloc(a, n + 1);
  memcpy(p, s, n);
  p[n] = 0;
  return p;
}

static char *ar_str(Arena *a, const char *s) { return ar_dup(a, s, strlen(s)); }

// A string under construction. Growing copies into a fresh run of the arena,
// which is wasteful for one string and nothing against a walk.
typedef struct {
  Arena *a;
  char *p;
  size_t n, cap;
} Sb;

static void sb_init(Sb *b, Arena *a) {
  b->a = a;
  b->cap = 64;
  b->p = ar_alloc(a, b->cap);
  b->n = 0;
  b->p[0] = 0;
}

static void sb_put(Sb *b, const char *s, size_t n) {
  if (b->n + n + 1 > b->cap) {
    size_t cap = b->cap * 2;
    while (b->n + n + 1 > cap) cap *= 2;
    char *p = ar_alloc(b->a, cap);
    memcpy(p, b->p, b->n);
    b->p = p;
    b->cap = cap;
  }
  memcpy(b->p + b->n, s, n);
  b->n += n;
  b->p[b->n] = 0;
}

static void sb_puts(Sb *b, const char *s) { sb_put(b, s, strlen(s)); }
static void sb_ch(Sb *b, char c) { sb_put(b, &c, 1); }

typedef struct {
  const char **v;
  size_t n, cap;
} Sv;

static void sv_push(Arena *a, Sv *s, const char *x) {
  if (s->n == s->cap) {
    size_t cap = s->cap ? s->cap * 2 : 8;
    const char **v = ar_alloc(a, cap * sizeof *v);
    if (s->n) memcpy(v, s->v, s->n * sizeof *v);
    s->v = v;
    s->cap = cap;
  }
  s->v[s->n++] = x;
}

// What indexing past the end of an array answers in the source this was
// written from, where a comparison against it is simply false.
static const char *sv_at(const Sv *s, long i) {
  return i >= 0 && (size_t)i < s->n ? s->v[i] : NULL;
}

static int is(const char *s, const char *lit) { return s && !strcmp(s, lit); }

static void sv_remove(Sv *s, size_t at, size_t count) {
  memmove(s->v + at, s->v + at + count, (s->n - at - count) * sizeof *s->v);
  s->n -= count;
}

static long sv_index(const Sv *s, const char *lit, long from) {
  for (long i = from < 0 ? 0 : from; (size_t)i < s->n; i++) {
    if (!strcmp(s->v[i], lit)) return i;
  }
  return -1;
}

// How long a name is as node counts it, in UTF-16 code units.
static size_t u16_len(const char *s) {
  size_t n = 0;
  for (const unsigned char *p = (const unsigned char *)s; *p; p++) {
    if ((*p & 0xC0) != 0x80) n++;
    if (*p >= 0xF0) n++;
  }
  return n;
}

// The bytes of the character at `s`, never running past the terminator.
static size_t u8_step(const char *s) {
  unsigned char c = (unsigned char)*s;
  size_t want = c < 0x80 ? 1 : c < 0xE0 ? 2 : c < 0xF0 ? 3 : 4;
  size_t n = 1;
  while (n < want && ((unsigned char)s[n] & 0xC0) == 0x80) n++;
  return n;
}

static int ends_with(const char *s, const char *tail) {
  size_t n = strlen(s), t = strlen(tail);
  return n >= t && !memcmp(s + n - t, tail, t);
}

// `s.toLowerCase()`, which is the program's own and not `tolower`'s: the
// string class owns the mapping and a second table here would drift from it.
static const char *js_lower(Arena *a, const char *s) {
  int ascii = 1;
  for (const char *c = s; *c; c++) {
    if ((unsigned char)*c >= 0x80) ascii = 0;
  }
  if (ascii) {
    char *out = ar_str(a, s);
    for (char *c = out; *c; c++) {
      if (*c >= 'A' && *c <= 'Z') *c = (char)(*c - 'A' + 'a');
    }
    return out;
  }
  TsString *in = ts_str_new_lit(s);
  TsString *low = ts_str_lower(in);
  const char *out = ar_str(a, tsi_cstr(low));
  ts_str_drop(low);
  ts_str_drop(in);
  return out;
}

static const char *js_upper(Arena *a, const char *s) {
  TsString *in = ts_str_new_lit(s);
  TsString *up = ts_str_upper(in);
  const char *out = ar_str(a, tsi_cstr(up));
  ts_str_drop(up);
  ts_str_drop(in);
  return out;
}

// A table keyed on a string, which is every cache the walk keeps. Open
// addressing in the arena and nothing is ever removed: a walk only learns.
typedef struct {
  const char **keys;
  void **vals;
  size_t n, cap;
} Map;

static size_t str_hash(const char *s) {
  size_t h = 1469598103934665603ull & (size_t)-1;
  for (const unsigned char *c = (const unsigned char *)s; *c; c++) {
    h ^= *c;
    h *= (size_t)1099511628211ull;
  }
  return h;
}

// The slot for `key`, or NULL where it is absent and was not asked for. A new
// slot holds NULL and keeps the pointer it was given, which the caller owns.
static void **map_slot(Arena *a, Map *m, const char *key, int create) {
  if (m->cap) {
    for (size_t i = str_hash(key) & (m->cap - 1);; i = (i + 1) & (m->cap - 1)) {
      if (!m->keys[i]) break;
      if (!strcmp(m->keys[i], key)) return &m->vals[i];
    }
  }
  if (!create) return NULL;
  if ((m->n + 1) * 4 > m->cap * 3) {
    Map grown = {NULL, NULL, 0, m->cap ? m->cap * 2 : 16};
    grown.keys = ar_alloc(a, grown.cap * sizeof *grown.keys);
    grown.vals = ar_alloc(a, grown.cap * sizeof *grown.vals);
    memset(grown.keys, 0, grown.cap * sizeof *grown.keys);
    for (size_t i = 0; i < m->cap; i++) {
      if (!m->keys[i]) continue;
      size_t at = str_hash(m->keys[i]) & (grown.cap - 1);
      while (grown.keys[at]) at = (at + 1) & (grown.cap - 1);
      grown.keys[at] = m->keys[i];
      grown.vals[at] = m->vals[i];
    }
    grown.n = m->n;
    *m = grown;
  }
  size_t at = str_hash(key) & (m->cap - 1);
  while (m->keys[at]) at = (at + 1) & (m->cap - 1);
  m->keys[at] = key;
  m->vals[at] = NULL;
  m->n++;
  return &m->vals[at];
}

// A set of strings: answers whether the string was new.
static int set_add(Arena *a, Map *m, const char *key) {
  size_t before = m->n;
  map_slot(a, m, key, 1);
  return m->n != before;
}

static int set_has(Map *m, const char *key) { return map_slot(NULL, m, key, 0) != NULL; }

// ---------------------------------------------------------- brace expansion
//
// `brace-expansion`, which minimatch runs before anything else: `{a,b}` is
// the patterns it stands for, `{1..3}` and `{a..e}` are sequences, and a
// brace with neither a comma nor a sequence in it is a literal.
//
// The library hides an escaped brace behind a marker while it works and puts
// it back afterwards. No pattern reaching here has an escape in it, so the
// two markers left are the ones it writes itself: a leading `{}` is literal,
// and so is the close of a set that turned out not to be one. They are bytes
// no UTF-8 string contains.
#define ESC_OPEN ((char)0xF8)
#define ESC_CLOSE ((char)0xF9)

#define EXPANSION_MAX 100000
#define EXPANSION_MAX_LENGTH 4000000

typedef struct {
  int ok;
  size_t start, end;
} Bal;

static long index_from(const char *s, size_t len, char c, long from) {
  if (from < 0) from = 0;
  if ((size_t)from >= len) return -1;
  const char *at = memchr(s + from, c, len - (size_t)from);
  return at ? (long)(at - s) : -1;
}

// `balanced("{", "}", str)`: the first pair that closes, which is not the
// first open brace where one before it never does.
static Bal balanced(Arena *a, const char *s) {
  Bal r = {0, 0, 0};
  size_t len = strlen(s);
  long ai = index_from(s, len, '{', 0);
  long bi = index_from(s, len, '}', ai + 1);
  long i = ai;
  if (ai < 0 || bi <= 0) return r;
  long *begs = ar_alloc(a, (len + 1) * sizeof *begs);
  size_t nb = 0;
  long left = (long)len, right = -1;
  while (i >= 0 && !r.ok) {
    if (i == ai) {
      begs[nb++] = i;
      ai = index_from(s, len, '{', i + 1);
    } else if (nb == 1) {
      r.ok = 1;
      r.start = (size_t)begs[--nb];
      r.end = (size_t)bi;
    } else {
      if (nb > 0) {
        long beg = begs[--nb];
        if (beg < left) {
          left = beg;
          right = bi;
        }
      }
      bi = index_from(s, len, '}', i + 1);
    }
    i = ai < bi && ai >= 0 ? ai : bi;
  }
  if (nb && right >= 0) {
    r.ok = 1;
    r.start = (size_t)left;
    r.end = (size_t)right;
  }
  return r;
}

static int digit(char c) { return c >= '0' && c <= '9'; }
static int letter(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }

// `-?\d+` at `s`, answering what follows it or NULL.
static const char *skip_int(const char *s) {
  if (*s == '-') s++;
  if (!digit(*s)) return NULL;
  while (digit(*s)) s++;
  return s;
}

// /^-?\d+\.\.-?\d+(?:\.\.-?\d+)?$/
static int numeric_sequence(const char *s) {
  s = skip_int(s);
  if (!s || s[0] != '.' || s[1] != '.') return 0;
  s = skip_int(s + 2);
  if (!s) return 0;
  if (!*s) return 1;
  if (s[0] != '.' || s[1] != '.') return 0;
  s = skip_int(s + 2);
  return s && !*s;
}

// /^[a-zA-Z]\.\.[a-zA-Z](?:\.\.-?\d+)?$/
static int alpha_sequence(const char *s) {
  if (!letter(s[0]) || s[1] != '.' || s[2] != '.' || !letter(s[3])) return 0;
  s += 4;
  if (!*s) return 1;
  if (s[0] != '.' || s[1] != '.') return 0;
  s = skip_int(s + 2);
  return s && !*s;
}

static int line_end(const char *s) {
  const unsigned char *u = (const unsigned char *)s;
  return *s == '\n' || *s == '\r' || (u[0] == 0xE2 && u[1] == 0x80 && (u[2] == 0xA8 || u[2] == 0xA9));
}

// /,(?!,).*\}/ somewhere in `s`: a comma that another does not follow, and a
// close brace later on its line.
static int comma_then_close(const char *s) {
  for (const char *c = s; *c; c++) {
    if (c[0] != ',' || c[1] == ',') continue;
    for (const char *d = c + 1; *d && !line_end(d); d++) {
      if (*d == '}') return 1;
    }
  }
  return 0;
}

// /\{(?:(?!\{).)*\}/: whether there is a brace pair to expand at all.
static int has_braces(const char *s) {
  for (const char *c = s; *c; c++) {
    if (*c != '{') continue;
    for (const char *d = c + 1; *d && *d != '{' && !line_end(d); d++) {
      if (*d == '}') return 1;
    }
  }
  return 0;
}

static Sv split_on(Arena *a, const char *s, char sep) {
  Sv out = {NULL, 0, 0};
  const char *from = s;
  for (const char *c = s;; c++) {
    if (*c == sep || !*c) {
      sv_push(a, &out, ar_dup(a, from, (size_t)(c - from)));
      if (!*c) break;
      from = c + 1;
    }
  }
  return out;
}

static char *cat3(Arena *a, const char *x, const char *y, const char *z) {
  Sb b;
  sb_init(&b, a);
  sb_puts(&b, x);
  sb_puts(&b, y);
  sb_puts(&b, z);
  return b.p;
}

static Sv combine(Arena *a, const Sv *acc, const char *pre, const Sv *values, long max,
                  long max_len, int drop_empties) {
  Sv out = {NULL, 0, 0};
  long length = 0;
  for (size_t x = 0; x < acc->n; x++) {
    for (size_t v = 0; v < values->n; v++) {
      if ((long)out.n >= max) return out;
      char *expansion = cat3(a, acc->v[x], pre, values->v[v]);
      if (drop_empties && !*expansion) continue;
      long n = (long)strlen(expansion);
      if (length + n > max_len) return out;
      sv_push(a, &out, expansion);
      length += n;
    }
  }
  return out;
}

// `numeric`: an integer where the text is one, and a character code otherwise.
static long long seq_number(const char *s) {
  const char *end = skip_int(s);
  if (end && !*end) return strtoll(s, NULL, 10);
  return (long long)(unsigned char)s[0];
}

// /^-?0\d/
static int is_padded(const char *s) {
  if (*s == '-') s++;
  return s[0] == '0' && digit(s[1]);
}

static Sv expand_sequence(Arena *a, const char *body, int alpha, long max, long max_len) {
  Sv out = {NULL, 0, 0};
  const char *second = strstr(body, "..");
  if (!second) return out;
  const char *n0 = ar_dup(a, body, (size_t)(second - body));
  const char *rest = second + 2;
  const char *third = strstr(rest, "..");
  const char *n1 = third ? ar_dup(a, rest, (size_t)(third - rest)) : rest;
  const char *n2 = third ? third + 2 : NULL;
  long long x = seq_number(n0);
  long long y = seq_number(n1);
  size_t width = strlen(n0) > strlen(n1) ? strlen(n0) : strlen(n1);
  long long incr = 1;
  if (n2) {
    incr = seq_number(n2);
    if (incr < 0) incr = -incr;
    if (incr < 1) incr = 1;
  }
  int reverse = y < x;
  if (reverse) incr = -incr;
  int pad = is_padded(n0) || is_padded(n1) || (n2 && is_padded(n2));
  long length = 0;
  for (long long i = x; (reverse ? i >= y : i <= y) && (long)out.n < max; i += incr) {
    char text[64];
    if (alpha) {
      // A backslash in the run is dropped, as it is by the library.
      text[0] = i == '\\' ? 0 : (char)i;
      text[1] = 0;
    } else {
      snprintf(text, sizeof text, "%lld", i);
      size_t have = strlen(text);
      if (pad && have < width && width < sizeof text) {
        size_t need = width - have;
        size_t sign = i < 0 ? 1 : 0;
        memmove(text + sign + need, text + sign, have - sign + 1);
        memset(text + sign, '0', need);
      }
    }
    long n = (long)strlen(text);
    if (length + n > max_len) break;
    sv_push(a, &out, ar_str(a, text));
    length += n;
  }
  return out;
}

static Sv parse_comma_parts(Arena *a, const char *s) {
  Sv parts = {NULL, 0, 0};
  if (!*s) {
    sv_push(a, &parts, "");
    return parts;
  }
  Bal m = balanced(a, s);
  if (!m.ok) return split_on(a, s, ',');
  const char *pre = ar_dup(a, s, m.start);
  const char *body = ar_dup(a, s + m.start + 1, m.end - m.start - 1);
  const char *post = s + m.end + 1;
  Sv p = split_on(a, pre, ',');
  Sb last;
  sb_init(&last, a);
  sb_puts(&last, p.v[p.n - 1]);
  sb_ch(&last, '{');
  sb_puts(&last, body);
  sb_ch(&last, '}');
  Sv post_parts = parse_comma_parts(a, post);
  size_t taken = 0;
  if (*post) {
    sb_puts(&last, post_parts.v[0]);
    taken = 1;
  }
  p.v[p.n - 1] = last.p;
  for (size_t i = 0; i < p.n; i++) sv_push(a, &parts, p.v[i]);
  if (*post) {
    for (size_t i = taken; i < post_parts.n; i++) sv_push(a, &parts, post_parts.v[i]);
  }
  return parts;
}

static Sv expand_(Arena *a, const char *str, long max, long max_len, int is_top) {
  Sv one = {NULL, 0, 0};
  sv_push(a, &one, "");
  Sv acc = one;
  int drop_empties = 0;
  int first_group = 1;
  for (;;) {
    Bal m = balanced(a, str);
    if (!m.ok) return combine(a, &acc, str, &one, max, max_len, drop_empties);
    const char *pre = ar_dup(a, str, m.start);
    const char *body = ar_dup(a, str + m.start + 1, m.end - m.start - 1);
    const char *post = str + m.end + 1;
    // `${` is a shell's own substitution and is left alone.
    if (m.start > 0 && pre[m.start - 1] == '$') {
      Sb whole;
      sb_init(&whole, a);
      sb_puts(&whole, pre);
      sb_ch(&whole, '{');
      sb_puts(&whole, body);
      sb_ch(&whole, '}');
      acc = combine(a, &acc, whole.p, &one, max, max_len, drop_empties && !*post);
      first_group = 0;
      if (!*post) break;
      str = post;
      continue;
    }
    int numeric = numeric_sequence(body);
    int alpha = alpha_sequence(body);
    int sequence = numeric || alpha;
    int options = strchr(body, ',') != NULL;
    if (!sequence && !options) {
      Sb whole;
      sb_init(&whole, a);
      sb_puts(&whole, pre);
      sb_ch(&whole, '{');
      sb_puts(&whole, body);
      // `{a},b}` is `a}` and `b`: the close that ended nothing is a literal
      // and the pair is looked for again.
      if (comma_then_close(post)) {
        sb_ch(&whole, ESC_CLOSE);
        sb_puts(&whole, post);
        str = whole.p;
        is_top = 1;
        continue;
      }
      sb_ch(&whole, '}');
      sb_puts(&whole, post);
      return combine(a, &acc, whole.p, &one, max, max_len, drop_empties);
    }
    if (first_group) {
      drop_empties = is_top && !sequence;
      first_group = 0;
    }
    Sv values = {NULL, 0, 0};
    if (sequence) {
      values = expand_sequence(a, body, alpha, max, max_len);
    } else {
      Sv n = parse_comma_parts(a, body);
      if (n.n == 1) {
        // `{a}` on its own is a literal, and what is inside it may still be
        // a set: `{{a,b}}` is `{a}` and `{b}`.
        Sv inner = expand_(a, n.v[0], max, max_len, 0);
        Sv braced = {NULL, 0, 0};
        for (size_t i = 0; i < inner.n; i++) sv_push(a, &braced, cat3(a, "{", inner.v[i], "}"));
        n = braced;
        if (n.n == 1) {
          acc = combine(a, &acc, cat3(a, pre, n.v[0], ""), &one, max, max_len,
                        drop_empties && !*post);
          if (!*post) break;
          str = post;
          continue;
        }
      }
      int drops = drop_empties && !*post && !*pre;
      for (size_t d = 0; drops && d < acc.n; d++) {
        if (*acc.v[d]) drops = 0;
      }
      long values_len = 0;
      int full = 0;
      for (size_t j = 0; j < n.n && !full; j++) {
        Sv expanded = expand_(a, n.v[j], max, max_len, 0);
        for (size_t k = 0; k < expanded.n; k++) {
          const char *v = expanded.v[k];
          if (drops && !*v) continue;
          long vn = (long)strlen(v);
          if ((long)values.n >= max || values_len + vn > max_len) {
            full = 1;
            break;
          }
          sv_push(a, &values, v);
          values_len += vn;
        }
      }
    }
    acc = combine(a, &acc, pre, &values, max, max_len, drop_empties && !*post);
    if (!*post) break;
    str = post;
  }
  return acc;
}

// The patterns one pattern stands for, each once and in the order written.
static Sv brace_expand(Arena *a, const char *pattern) {
  Sv out = {NULL, 0, 0};
  if (!has_braces(pattern)) {
    sv_push(a, &out, pattern);
    return out;
  }
  const char *str = pattern;
  if (str[0] == '{' && str[1] == '}') {
    char *lead = ar_str(a, str);
    lead[0] = ESC_OPEN;
    lead[1] = ESC_CLOSE;
    str = lead;
  }
  Sv all = expand_(a, str, EXPANSION_MAX, EXPANSION_MAX_LENGTH, 1);
  Map seen = {NULL, NULL, 0, 0};
  for (size_t i = 0; i < all.n; i++) {
    char *s = ar_str(a, all.v[i]);
    for (char *c = s; *c; c++) {
      if (*c == ESC_OPEN) *c = '{';
      else if (*c == ESC_CLOSE) *c = '}';
    }
    if (set_add(a, &seen, s)) sv_push(a, &out, s);
  }
  return out;
}

// ------------------------------------------------------------ one segment
//
// What compiling a pattern carries with it: where its pieces live, and the
// first thing that went wrong, which is thrown once the pieces are let go.
typedef struct {
  Arena *a;
  const char *err;
  // Whether a segment with no magic in it still matches without regard to
  // case. Node asks that of an `exclude` pattern, which is compared as text
  // and never looked up, and not of a pattern it walks with.
  int nocase_literals;
} Mk;

// `[:alpha:]` and its siblings, as the classes minimatch writes for them.
// The third field is whether the regular expression needs its `u` flag, and
// the fourth whether the class is the complement of what is written.
static const struct {
  const char *name;
  const char *source;
  int unicode;
  int negated;
} POSIX_CLASSES[] = {
    {"[:alnum:]", "\\p{L}\\p{Nl}\\p{Nd}", 1, 0},
    {"[:alpha:]", "\\p{L}\\p{Nl}", 1, 0},
    {"[:ascii:]", "\\x00-\\x7f", 0, 0},
    {"[:blank:]", "\\p{Zs}\\t", 1, 0},
    {"[:cntrl:]", "\\p{Cc}", 1, 0},
    {"[:digit:]", "\\p{Nd}", 1, 0},
    {"[:graph:]", "\\p{Z}\\p{C}", 1, 1},
    {"[:lower:]", "\\p{Ll}", 1, 0},
    {"[:print:]", "\\p{C}", 1, 0},
    {"[:punct:]", "\\p{P}", 1, 0},
    {"[:space:]", "\\p{Z}\\t\\r\\n\\v\\f", 1, 0},
    {"[:upper:]", "\\p{Lu}", 1, 0},
    {"[:word:]", "\\p{L}\\p{Nl}\\p{Nd}\\p{Pc}", 1, 0},
    {"[:xdigit:]", "A-Fa-f0-9", 0, 0},
};

// What a regular expression reads as whitespace, which is one of the things
// minimatch escapes in a literal.
static int js_space(const char *s) {
  const unsigned char *u = (const unsigned char *)s;
  if (u[0] == ' ' || (u[0] >= '\t' && u[0] <= '\r')) return 1;
  if (u[0] == 0xC2) return u[1] == 0xA0;
  if (u[0] == 0xE1) return u[1] == 0x9A && u[2] == 0x80;
  if (u[0] == 0xE2 && u[1] == 0x80) {
    return (u[2] >= 0x80 && u[2] <= 0x8A) || u[2] == 0xA8 || u[2] == 0xA9 || u[2] == 0xAF;
  }
  if (u[0] == 0xE2) return u[1] == 0x81 && u[2] == 0x9F;
  if (u[0] == 0xE3) return u[1] == 0x80 && u[2] == 0x80;
  if (u[0] == 0xEF) return u[1] == 0xBB && u[2] == 0xBF;
  return 0;
}

// One character as a regular expression matches it literally.
static void put_escaped(Sb *b, const char *c, size_t n) {
  if (strchr("-[]{}()*+?.,\\^$|#", *c) || js_space(c)) sb_ch(b, '\\');
  sb_put(b, c, n);
}

// The same for the inside of a class, where fewer characters mean anything.
static void put_class_char(Sb *b, const char *c, size_t n) {
  if (*c == '[' || *c == ']' || *c == '\\' || *c == '-') sb_ch(b, '\\');
  sb_put(b, c, n);
}

static unsigned code_point(const char *s) {
  const unsigned char *u = (const unsigned char *)s;
  if (u[0] < 0x80) return u[0];
  if (u[0] < 0xE0) return ((u[0] & 0x1Fu) << 6) | (u[1] & 0x3Fu);
  if (u[0] < 0xF0) return ((u[0] & 0x0Fu) << 12) | ((u[1] & 0x3Fu) << 6) | (u[2] & 0x3Fu);
  return ((u[0] & 0x07u) << 18) | ((u[1] & 0x3Fu) << 12) | ((u[2] & 0x3Fu) << 6) | (u[3] & 0x3Fu);
}

typedef struct {
  const char *src;
  int uflag;
  size_t consumed;
  int magic;
} Class;

// `[...]` at `pos`, as minimatch's `parseClass` reads it. Nothing consumed
// means the bracket never closed and is a literal.
static Class parse_class(Mk *k, const char *glob, size_t pos) {
  size_t len = strlen(glob);
  Sb ranges, negs;
  sb_init(&ranges, k->a);
  sb_init(&negs, k->a);
  size_t nranges = 0, nnegs = 0;
  // The first range on its own, which a class of exactly one character is.
  const char *single = NULL;
  size_t i = pos + 1;
  int saw_start = 0, uflag = 0, negate = 0;
  size_t end_pos = pos;
  const char *range_start = NULL;
  size_t range_start_n = 0;
  while (i < len) {
    const char *c = glob + i;
    size_t cn = u8_step(c);
    if ((*c == '!' || *c == '^') && i == pos + 1) {
      negate = 1;
      i++;
      continue;
    }
    if (*c == ']' && saw_start) {
      end_pos = i + 1;
      break;
    }
    saw_start = 1;
    if (*c == '[') {
      int named = 0;
      for (size_t p = 0; p < sizeof POSIX_CLASSES / sizeof POSIX_CLASSES[0] && !named; p++) {
        size_t n = strlen(POSIX_CLASSES[p].name);
        if (strncmp(c, POSIX_CLASSES[p].name, n) != 0) continue;
        // A range cannot end in a class, and minimatch answers a pattern
        // that matches nothing for one that tries.
        if (range_start) return (Class){"$.", 0, len - pos, 1};
        i += n;
        if (POSIX_CLASSES[p].negated) {
          sb_puts(&negs, POSIX_CLASSES[p].source);
          nnegs++;
        } else {
          sb_puts(&ranges, POSIX_CLASSES[p].source);
          nranges++;
          single = NULL;
        }
        uflag = uflag || POSIX_CLASSES[p].unicode;
        named = 1;
      }
      if (named) continue;
    }
    if (range_start) {
      unsigned lo = code_point(range_start), hi = code_point(c);
      if (hi > lo) {
        put_class_char(&ranges, range_start, range_start_n);
        sb_ch(&ranges, '-');
        put_class_char(&ranges, c, cn);
        nranges++;
        single = NULL;
      } else if (hi == lo) {
        put_class_char(&ranges, c, cn);
        single = nranges++ == 0 ? c : NULL;
      }
      range_start = NULL;
      i += cn;
      continue;
    }
    if (!strncmp(c + cn, "-]", 2)) {
      put_class_char(&ranges, c, cn);
      sb_puts(&ranges, "\\-");
      nranges++;
      single = NULL;
      i += cn + 1;
      continue;
    }
    if (c[cn] == '-') {
      range_start = c;
      range_start_n = cn;
      i += cn + 1;
      continue;
    }
    put_class_char(&ranges, c, cn);
    single = nranges++ == 0 ? c : NULL;
    i += cn;
  }
  if (end_pos < i) return (Class){"", 0, 0, 0};
  if (!nranges && !nnegs) return (Class){"$.", 0, len - pos, 1};
  // `[a]` is `a`: one character that is not negated is not magic at all.
  // Minimatch asks that of a single UTF-16 unit, so a character outside the
  // basic plane stays a class.
  if (!nnegs && nranges == 1 && single && !negate && code_point(single) < 0x10000) {
    Sb one;
    sb_init(&one, k->a);
    put_escaped(&one, single, u8_step(single));
    return (Class){one.p, 0, end_pos - pos, 0};
  }
  Sb out;
  sb_init(&out, k->a);
  if (nranges && nnegs) sb_ch(&out, '(');
  if (nranges) {
    sb_puts(&out, negate ? "[^" : "[");
    sb_puts(&out, ranges.p);
    sb_ch(&out, ']');
  }
  if (nranges && nnegs) sb_ch(&out, '|');
  if (nnegs) {
    sb_puts(&out, negate ? "[" : "[^");
    sb_puts(&out, negs.p);
    sb_ch(&out, ']');
  }
  if (nranges && nnegs) sb_ch(&out, ')');
  return (Class){out.p, uflag, end_pos - pos, 1};
}

// minimatch's `unescape`, which it runs over the regular expression it wrote
// to recover the text a segment with no magic stands for.
static const char *unescape_source(Arena *a, const char *s) {
  Sb one;
  sb_init(&one, a);
  size_t len = strlen(s);
  for (size_t i = 0; i < len;) {
    size_t cn = u8_step(s + i);
    // /((?!\\).|^)\[([^/\\])\]/g to "$1$2"
    if (s[i] != '\\' && !line_end(s + i)) {
      const char *open = s + i + cn;
      if (open[0] == '[' && open[1] && open[1] != '/' && open[1] != '\\') {
        size_t xn = u8_step(open + 1);
        if (open[1 + xn] == ']') {
          sb_put(&one, s + i, cn);
          sb_put(&one, open + 1, xn);
          i += cn + 2 + xn;
          continue;
        }
      }
    }
    if (i == 0 && s[0] == '[' && s[1] && s[1] != '/' && s[1] != '\\') {
      size_t xn = u8_step(s + 1);
      if (s[1 + xn] == ']') {
        sb_put(&one, s + 1, xn);
        i += 2 + xn;
        continue;
      }
    }
    sb_put(&one, s + i, cn);
    i += cn;
  }
  // /\\([^/])/g to "$1"
  Sb two;
  sb_init(&two, a);
  for (size_t i = 0; i < one.n;) {
    if (one.p[i] == '\\' && i + 1 < one.n && one.p[i + 1] != '/') i++;
    size_t cn = u8_step(one.p + i);
    sb_put(&two, one.p + i, cn);
    i += cn;
  }
  return two.p;
}

// ---------------------------------------------------------------- the tree
//
// minimatch's `AST`: a segment as the sequence of plain runs and extglobs it
// is, each extglob the alternatives it holds. `!(a|b)c` cannot be written as
// a regular expression one piece at a time, because what a negation may match
// depends on what follows it, so the tree is what gets rewritten before the
// expression is: nested extglobs that mean the same as one are folded
// together, and the tail after a negation is copied into it.
typedef struct Ast Ast;

typedef struct {
  // An extglob or a sequence where set, and otherwise the text in `str`.
  Ast *ast;
  const char *str;
} Node;

struct Ast {
  // Zero for a sequence, or which of `! ? + * @` the extglob is.
  char type;
  Ast *root, *parent;
  // Where in its parent this was when it was made. Never moved afterwards,
  // which is minimatch's own: folding shifts the parts and leaves the index.
  size_t parent_index;
  // -1 until something has said.
  int has_magic;
  int uflag;
  int empty_ext;
  Node *parts;
  size_t n, cap;
  // On the root: the negations still to be given their tails.
  int filled_negs;
  Ast **negs;
  size_t nnegs, negcap;
  const char *text;
};

static int is_ext(char c) { return c && strchr("!?+*@", c) != NULL; }

static Ast *ast_new(Mk *k, char type, Ast *parent) {
  Ast *t = ar_alloc(k->a, sizeof *t);
  memset(t, 0, sizeof *t);
  t->type = type;
  t->has_magic = type ? 1 : -1;
  t->parent = parent;
  t->root = parent ? parent->root : t;
  t->parent_index = parent ? parent->n : 0;
  Ast *root = t->root;
  if (type == '!' && !root->filled_negs) {
    if (root->nnegs == root->negcap) {
      size_t cap = root->negcap ? root->negcap * 2 : 4;
      Ast **v = ar_alloc(k->a, cap * sizeof *v);
      if (root->nnegs) memcpy(v, root->negs, root->nnegs * sizeof *v);
      root->negs = v;
      root->negcap = cap;
    }
    root->negs[root->nnegs++] = t;
  }
  return t;
}

static void ast_push(Mk *k, Ast *t, Node node) {
  if (t->n == t->cap) {
    size_t cap = t->cap ? t->cap * 2 : 4;
    Node *v = ar_alloc(k->a, cap * sizeof *v);
    if (t->n) memcpy(v, t->parts, t->n * sizeof *v);
    t->parts = v;
    t->cap = cap;
  }
  t->parts[t->n++] = node;
}

static void ast_push_str(Mk *k, Ast *t, const char *s) {
  if (*s) ast_push(k, t, (Node){NULL, s});
}

static void ast_push_ast(Mk *k, Ast *t, Ast *c) { ast_push(k, t, (Node){c, NULL}); }

// The pattern the tree stands for, remembered once asked.
static const char *ast_text(Mk *k, Ast *t) {
  if (t->text) return t->text;
  Sb b;
  sb_init(&b, k->a);
  if (t->type) {
    sb_ch(&b, t->type);
    sb_ch(&b, '(');
  }
  for (size_t i = 0; i < t->n; i++) {
    if (t->type && i) sb_ch(&b, '|');
    sb_puts(&b, t->parts[i].ast ? ast_text(k, t->parts[i].ast) : t->parts[i].str);
  }
  if (t->type) sb_ch(&b, ')');
  t->text = b.p;
  return t->text;
}

static int ast_is_start(const Ast *t) {
  if (t->root == t) return 1;
  if (!ast_is_start(t->parent)) return 0;
  if (t->parent_index == 0) return 1;
  const Ast *p = t->parent;
  for (size_t i = 0; i < t->parent_index; i++) {
    if (i >= p->n || !p->parts[i].ast || p->parts[i].ast->type != '!') return 0;
  }
  return 1;
}

static int ast_is_end(const Ast *t) {
  if (t->root == t) return 1;
  if (t->parent->type == '!') return 1;
  if (!ast_is_end(t->parent)) return 0;
  if (!t->type) return 1;
  return t->parent_index + 1 == t->parent->n;
}

// Which extglobs fold into which. `ADOPT` is the plain table, `ADOPT_SPACE`
// the one that leaves an empty alternative behind, and `ADOPT_ANY` what the
// parser asks while deciding how deep it may still nest.
enum { ADOPT, ADOPT_SPACE, ADOPT_ANY };

static int can_adopt_type(char parent, char c, int which) {
  const char *set = NULL;
  switch (which) {
    case ADOPT:
      set = parent == '!' ? "@" : parent == '?' ? "?@" : parent == '@' ? "@"
          : parent == '*' ? "*+?@" : parent == '+' ? "+@" : NULL;
      break;
    case ADOPT_SPACE:
      set = parent == '!' ? "?" : parent == '@' ? "?" : parent == '+' ? "?*" : NULL;
      break;
    default:
      set = parent == '!' ? "?@" : parent == '?' ? "?@" : parent == '@' ? "?@"
          : parent == '*' ? "*+?@" : parent == '+' ? "+@?*" : NULL;
      break;
  }
  return set && c && strchr(set, c) != NULL;
}

// What an extglob holding one extglob becomes, or zero where it stays two.
static char usurp_type(char parent, char c) {
  switch (parent) {
    case '!': return c == '!' ? '@' : 0;
    case '?': return c == '*' || c == '+' ? '*' : 0;
    case '@': return is_ext(c) ? c : 0;
    case '+': return c == '?' || c == '*' ? '*' : 0;
    default: return 0;
  }
}

// Where `[` opened and whether its first character negated it, which is what
// decides when a `]` closes a class the parser is walking past.
typedef struct {
  int in;
  int neg;
  size_t start;
} Bracket;

static int in_bracket(Bracket *b, char c, size_t i) {
  if (b->in) {
    if (i == b->start + 1) {
      if (c == '^' || c == '!') b->neg = 1;
    } else if (c == ']' && !(i == b->start + 2 && b->neg)) {
      b->in = 0;
    }
    return 1;
  }
  if (c == '[') {
    b->in = 1;
    b->start = i;
    b->neg = 0;
    return 1;
  }
  return 0;
}

#define MAX_EXTGLOB_RECURSION 2

static size_t ast_parse(Mk *k, const char *str, size_t len, Ast *ast, size_t pos, int depth) {
  Bracket br = {0, 0, 0};
  Sb acc;
  sb_init(&acc, k->a);
  if (!ast->type) {
    size_t i = pos;
    while (i < len) {
      char c = str[i++];
      if (in_bracket(&br, c, i)) {
        sb_ch(&acc, c);
        continue;
      }
      if (is_ext(c) && str[i] == '(' && depth <= MAX_EXTGLOB_RECURSION) {
        ast_push_str(k, ast, acc.p);
        sb_init(&acc, k->a);
        Ast *ext = ast_new(k, c, ast);
        i = ast_parse(k, str, len, ext, i, depth + 1);
        ast_push_ast(k, ast, ext);
        continue;
      }
      sb_ch(&acc, c);
    }
    ast_push_str(k, ast, acc.p);
    return i;
  }
  size_t i = pos + 1;
  Ast *part = ast_new(k, 0, ast);
  Ast **alts = NULL;
  size_t nalts = 0, altcap = 0;
  while (i < len) {
    char c = str[i++];
    if (in_bracket(&br, c, i)) {
      sb_ch(&acc, c);
      continue;
    }
    int adopts = can_adopt_type(ast->type, c, ADOPT_ANY);
    if (is_ext(c) && str[i] == '(' && (depth <= MAX_EXTGLOB_RECURSION || adopts)) {
      ast_push_str(k, part, acc.p);
      sb_init(&acc, k->a);
      Ast *ext = ast_new(k, c, part);
      ast_push_ast(k, part, ext);
      i = ast_parse(k, str, len, ext, i, depth + (adopts ? 0 : 1));
      continue;
    }
    if (c == '|') {
      ast_push_str(k, part, acc.p);
      sb_init(&acc, k->a);
      if (nalts == altcap) {
        size_t cap = altcap ? altcap * 2 : 4;
        Ast **v = ar_alloc(k->a, cap * sizeof *v);
        if (nalts) memcpy(v, alts, nalts * sizeof *v);
        alts = v;
        altcap = cap;
      }
      alts[nalts++] = part;
      part = ast_new(k, 0, ast);
      continue;
    }
    if (c == ')') {
      if (!acc.n && ast->n == 0) ast->empty_ext = 1;
      ast_push_str(k, part, acc.p);
      for (size_t x = 0; x < nalts; x++) ast_push_ast(k, ast, alts[x]);
      ast_push_ast(k, ast, part);
      return i;
    }
    sb_ch(&acc, c);
  }
  // It never closed, so it was never an extglob: the text from its sigil on.
  ast->type = 0;
  ast->has_magic = -1;
  ast->n = 0;
  ast_push(k, ast, (Node){NULL, ar_str(k->a, str + pos - 1)});
  return i;
}

static Ast *ast_clone(Mk *k, const Ast *t, Ast *parent);

static void ast_copy_in(Mk *k, Ast *into, Node part) {
  if (part.ast) ast_push_ast(k, into, ast_clone(k, part.ast, into));
  else ast_push_str(k, into, part.str);
}

static Ast *ast_clone(Mk *k, const Ast *t, Ast *parent) {
  Ast *c = ast_new(k, t->type, parent);
  for (size_t i = 0; i < t->n; i++) ast_copy_in(k, c, t->parts[i]);
  return c;
}

// The one extglob a sequence holds and nothing else, or NULL.
static Ast *only_ext(const Ast *child) {
  if (!child || child->type || child->n != 1) return NULL;
  Ast *gc = child->parts[0].ast;
  return gc && gc->type ? gc : NULL;
}

static void ast_adopt(Ast *t, Mk *k, Ast *child, size_t index) {
  Ast *gc = child->parts[0].ast;
  size_t n = t->n - 1 + gc->n;
  Node *v = ar_alloc(k->a, (n ? n : 1) * sizeof *v);
  memcpy(v, t->parts, index * sizeof *v);
  if (gc->n) memcpy(v + index, gc->parts, gc->n * sizeof *v);
  memcpy(v + index + gc->n, t->parts + index + 1, (t->n - index - 1) * sizeof *v);
  t->parts = v;
  t->n = n;
  t->cap = n ? n : 1;
  for (size_t i = 0; i < gc->n; i++) {
    if (gc->parts[i].ast) gc->parts[i].ast->parent = t;
  }
  t->text = NULL;
}

static void ast_flatten(Mk *k, Ast *t) {
  if (!is_ext(t->type)) {
    for (size_t i = 0; i < t->n; i++) {
      if (t->parts[i].ast) ast_flatten(k, t->parts[i].ast);
    }
  } else {
    int iterations = 0;
    int done;
    do {
      done = 1;
      for (size_t i = 0; i < t->n; i++) {
        Ast *c = t->parts[i].ast;
        if (!c) continue;
        ast_flatten(k, c);
        Ast *gc = only_ext(c);
        if (gc && can_adopt_type(t->type, gc->type, ADOPT)) {
          done = 0;
          ast_adopt(t, k, c, i);
        } else if (gc && can_adopt_type(t->type, gc->type, ADOPT_SPACE)) {
          done = 0;
          Ast *blank = ast_new(k, 0, gc);
          ast_push(k, blank, (Node){NULL, ""});
          ast_push_ast(k, gc, blank);
          ast_adopt(t, k, c, i);
        } else if (gc && t->n == 1 && usurp_type(t->type, gc->type)) {
          done = 0;
          char became = usurp_type(t->type, gc->type);
          t->parts = gc->parts;
          t->n = gc->n;
          t->cap = gc->cap;
          for (size_t x = 0; x < t->n; x++) {
            if (t->parts[x].ast) t->parts[x].ast->parent = t;
          }
          t->type = became;
          t->text = NULL;
          t->empty_ext = 0;
        }
      }
    } while (!done && ++iterations < 10);
  }
  t->text = NULL;
}

// Copy what follows each negation into it. `!(a)b` has to refuse `ab` and
// take `xb`, which the negation can only do knowing the `b`.
static void ast_fill_negs(Mk *k, Ast *root) {
  if (root->filled_negs) return;
  ast_text(k, root);
  root->filled_negs = 1;
  while (root->nnegs) {
    Ast *n = root->negs[--root->nnegs];
    if (n->type != '!') continue;
    Ast *p = n;
    for (Ast *pp = p->parent; pp; p = pp, pp = p->parent) {
      for (size_t i = p->parent_index + 1; !pp->type && i < pp->n; i++) {
        for (size_t x = 0; x < n->n; x++) {
          if (!n->parts[x].ast) {
            k->err = "string part in extglob AST??";
            return;
          }
          ast_copy_in(k, n->parts[x].ast, pp->parts[i]);
        }
      }
    }
  }
}

// The regular expression minimatch writes, as its pieces.
#define RE_QMARK "[^/]"
#define RE_STAR RE_QMARK "*?"
#define RE_STAR_NO_EMPTY RE_QMARK "+?"
#define RE_START_NO_TRAVERSAL "(?!(?:^|/)\\.\\.?(?:$|/))"
#define RE_START_NO_DOT "(?!\\.)"

typedef struct {
  const char *re;
  const char *body;
  int magic;
  int uflag;
} Src;

static int all_stars(const char *s) {
  if (!*s) return 0;
  for (; *s; s++) {
    if (*s != '*') return 0;
  }
  return 1;
}

static Src parse_glob(Mk *k, const char *glob, int has_magic, int no_empty) {
  Sb re;
  sb_init(&re, k->a);
  int magic = has_magic > 0;
  int uflag = 0;
  int in_star = 0;
  size_t len = strlen(glob);
  for (size_t i = 0; i < len;) {
    const char *c = glob + i;
    size_t cn = u8_step(c);
    if (*c == '*') {
      if (!in_star) {
        in_star = 1;
        sb_puts(&re, no_empty && all_stars(glob) ? RE_STAR_NO_EMPTY : RE_STAR);
        magic = 1;
      }
      i++;
      continue;
    }
    in_star = 0;
    if (*c == '[') {
      Class cls = parse_class(k, glob, i);
      if (cls.consumed) {
        sb_puts(&re, cls.src);
        uflag = uflag || cls.uflag;
        magic = magic || cls.magic;
        i += cls.consumed;
        continue;
      }
    }
    if (*c == '?') {
      sb_puts(&re, RE_QMARK);
      magic = 1;
      i++;
      continue;
    }
    put_escaped(&re, c, cn);
    i += cn;
  }
  return (Src){re.p, unescape_source(k->a, glob), magic, uflag};
}

static Src ast_source(Mk *k, Ast *t, int allow_dot);

static const char *parts_source(Mk *k, Ast *t, int dot) {
  Sv each = {NULL, 0, 0};
  for (size_t i = 0; i < t->n; i++) {
    if (!t->parts[i].ast) {
      k->err = "string type in extglob ast??";
      return "";
    }
    Src s = ast_source(k, t->parts[i].ast, dot);
    t->uflag = t->uflag || s.uflag;
    sv_push(k->a, &each, s.re);
  }
  int whole = ast_is_start(t) && ast_is_end(t);
  Sb out;
  sb_init(&out, k->a);
  int first = 1;
  for (size_t i = 0; i < each.n; i++) {
    if (whole && !*each.v[i]) continue;
    if (!first) sb_ch(&out, '|');
    sb_puts(&out, each.v[i]);
    first = 0;
  }
  return out.p;
}

static int starts(const char *s, const char *lead) { return !strncmp(s, lead, strlen(lead)); }
static int opens_pattern(char c) { return c == '[' || c == '.'; }

// `allow_dot` is -1 where the caller did not say, which is not the same as
// saying no: the two differ in whether a leading dot is guarded against.
static Src ast_source(Mk *k, Ast *t, int allow_dot) {
  int dot = allow_dot > 0;
  if (t->root == t) {
    ast_flatten(k, t);
    ast_fill_negs(k, t);
  }
  if (!is_ext(t->type)) {
    int no_empty = ast_is_start(t) && ast_is_end(t);
    for (size_t i = 0; i < t->n; i++) {
      if (t->parts[i].ast) no_empty = 0;
    }
    Sb src;
    sb_init(&src, k->a);
    for (size_t i = 0; i < t->n; i++) {
      Src s = t->parts[i].ast ? ast_source(k, t->parts[i].ast, allow_dot)
                              : parse_glob(k, t->parts[i].str, t->has_magic, no_empty);
      t->has_magic = t->has_magic > 0 || s.magic;
      t->uflag = t->uflag || s.uflag;
      sb_puts(&src, s.re);
    }
    const char *lead = "";
    if (ast_is_start(t) && t->n > 0 && !t->parts[0].ast) {
      const char *first = t->parts[0].str;
      int just_dots = t->n == 1 && (!strcmp(first, ".") || !strcmp(first, ".."));
      if (!just_dots) {
        int no_traversal = (dot && opens_pattern(src.p[0]))
                           || (starts(src.p, "\\.") && opens_pattern(src.p[2]))
                           || (starts(src.p, "\\.\\.") && opens_pattern(src.p[4]));
        int no_dot = !dot && allow_dot <= 0 && opens_pattern(src.p[0]);
        lead = no_traversal ? RE_START_NO_TRAVERSAL : no_dot ? RE_START_NO_DOT : "";
      }
    }
    const char *tail = "";
    if (ast_is_end(t) && t->root->filled_negs && t->parent && t->parent->type == '!') {
      tail = "(?:$|\\/)";
    }
    t->has_magic = t->has_magic > 0;
    return (Src){cat3(k->a, lead, src.p, tail), unescape_source(k->a, src.p), t->has_magic,
                 t->uflag};
  }
  int repeated = t->type == '*' || t->type == '+';
  const char *body = parts_source(k, t, dot);
  if (ast_is_start(t) && ast_is_end(t) && !*body && t->type != '!') {
    // An extglob with nothing in it, standing alone, is its own text.
    const char *s = ast_text(k, t);
    t->n = 0;
    ast_push(k, t, (Node){NULL, s});
    t->type = 0;
    t->has_magic = -1;
    return (Src){s, unescape_source(k->a, s), 0, 0};
  }
  const char *body_dot = !repeated || allow_dot > 0 || dot ? "" : parts_source(k, t, 1);
  if (!strcmp(body_dot, body)) body_dot = "";
  if (*body_dot) {
    Sb both;
    sb_init(&both, k->a);
    sb_puts(&both, "(?:");
    sb_puts(&both, body);
    sb_puts(&both, ")(?:");
    sb_puts(&both, body_dot);
    sb_puts(&both, ")*?");
    body = both.p;
  }
  Sb out;
  sb_init(&out, k->a);
  if (t->type == '!' && t->empty_ext) {
    sb_puts(&out, ast_is_start(t) && !dot ? RE_START_NO_DOT : "");
    sb_puts(&out, RE_STAR_NO_EMPTY);
  } else {
    sb_puts(&out, t->type == '!' ? "(?:(?!(?:" : "(?:");
    sb_puts(&out, body);
    if (t->type == '!') {
      // `!()` has to match something, where `!(x)` may match nothing.
      sb_puts(&out, "))");
      sb_puts(&out, ast_is_start(t) && !dot && allow_dot <= 0 ? RE_START_NO_DOT : "");
      sb_puts(&out, RE_STAR ")");
    } else if (t->type == '@') {
      sb_puts(&out, ")");
    } else if (t->type == '?') {
      sb_puts(&out, ")?");
    } else if (t->type == '+' && *body_dot) {
      sb_puts(&out, ")");
    } else if (t->type == '*' && *body_dot) {
      sb_puts(&out, ")?");
    } else {
      sb_ch(&out, ')');
      sb_ch(&out, t->type);
    }
  }
  t->has_magic = t->has_magic > 0;
  return (Src){out.p, unescape_source(k->a, body), t->has_magic, t->uflag};
}

// ----------------------------------------------------------- the matcher
//
// One segment of a pattern once parsed: a string to compare, `**`, or a test.
// minimatch answers the commonest shapes without its regular expression,
// `*`, `*.ext`, `??`, `*.*` and `.*`, and so does this: a walk asks about
// every name in a tree and `*.ts` should not cost an engine.
enum { P_STR, P_GLOBSTAR, P_RE };
enum { FAST_NONE, FAST_STAR, FAST_STAR_EXT, FAST_QMARKS, FAST_STAR_DOT_STAR, FAST_DOT_STAR };

typedef struct {
  uint8_t kind;
  uint8_t fast;
  const char *str;
  // The text after the wildcards, for the two tests that end with one, and
  // how many code units the whole of a run of `?` was.
  const char *ext;
  size_t qlen;
  TsRegExp *re;
  int64_t *caps;
} Part;

typedef struct {
  Part *parts;
  size_t n;
  Sv glob;
} PatSet;

typedef struct {
  int empty;
  PatSet *set;
  size_t nset;
} Mm;

// Every `RegExp` a compiled pattern made, which are the only counted things
// it holds and so the only things freeing the arena does not release.
typedef struct {
  TsRegExp **v;
  size_t n, cap;
} ReList;

static const char *MAGIC_BREAK = "+@!?*[(";

static int no_magic_tail(const char *s) { return !s[strcspn(s, MAGIC_BREAK)]; }

static Part mm_parse(Mk *k, ReList *res, const char *seg) {
  Part p;
  memset(&p, 0, sizeof p);
  if (!strcmp(seg, "**")) {
    p.kind = P_GLOBSTAR;
    return p;
  }
  if (!*seg) {
    p.kind = P_STR;
    p.str = "";
    return p;
  }
  size_t stars = strspn(seg, "*");
  size_t qmarks = strspn(seg, "?");
  if (stars && !seg[stars]) {
    p.fast = FAST_STAR;
  } else if (stars && no_magic_tail(seg + stars)) {
    p.fast = FAST_STAR_EXT;
    p.ext = seg + stars;
  } else if (qmarks && no_magic_tail(seg + qmarks)) {
    p.fast = FAST_QMARKS;
    p.ext = seg + qmarks;
    p.qlen = u16_len(seg);
  } else if (stars && seg[stars] == '.' && seg[stars + 1] == '*'
             && !seg[stars + 1 + strspn(seg + stars + 1, "*")]) {
    p.fast = FAST_STAR_DOT_STAR;
  } else if (seg[0] == '.' && seg[1] == '*' && !seg[1 + strspn(seg + 1, "*")]) {
    p.fast = FAST_DOT_STAR;
  }
  if (GLOB_NOCASE && p.ext) p.ext = js_lower(k->a, p.ext);

  Ast *t = ast_new(k, 0, NULL);
  ast_parse(k, seg, strlen(seg), t, 0, 0);
  const char *glob = ast_text(k, t);
  Src s = ast_source(k, t, -1);
  int magic = s.magic || t->has_magic > 0;
  if (!magic && GLOB_NOCASE && k->nocase_literals) {
    magic = strcmp(js_upper(k->a, glob), js_lower(k->a, glob)) != 0;
  }
  if (!magic) {
    p.kind = P_STR;
    p.fast = FAST_NONE;
    p.str = s.body;
    return p;
  }
  p.kind = P_RE;
  p.str = seg;
  if (p.fast || k->err) return p;

  char flags[3] = {0, 0, 0};
  size_t nf = 0;
  if (GLOB_NOCASE) flags[nf++] = 'i';
  if (s.uflag) flags[nf++] = 'u';
  char *source = cat3(k->a, "^", s.re, "$");
  TsString *src_str = ts_str_new_lit(source);
  TsString *flag_str = ts_str_new_lit(flags);
  TsRegExp *re = tsi_regexp_try(src_str, flag_str);
  ts_str_drop(src_str);
  ts_str_drop(flag_str);
  if (!re) {
    const char *why = tsi_regexp_error();
    Sb msg;
    sb_init(&msg, k->a);
    sb_puts(&msg, "Invalid regular expression: /");
    sb_puts(&msg, source);
    sb_ch(&msg, '/');
    sb_puts(&msg, flags);
    sb_puts(&msg, ": ");
    sb_puts(&msg, why ? why : "invalid");
    k->err = msg.p;
    return p;
  }
  if (res->n == res->cap) {
    size_t cap = res->cap ? res->cap * 2 : 4;
    TsRegExp **v = ar_alloc(k->a, cap * sizeof *v);
    if (res->n) memcpy(v, res->v, res->n * sizeof *v);
    res->v = v;
    res->cap = cap;
  }
  res->v[res->n++] = re;
  p.re = re;
  p.caps = ar_alloc(k->a, ((size_t)tsi_regexp_groups(re) + 1) * 2 * sizeof *p.caps);
  return p;
}

// One name against one segment that is a test.
static int part_test(const Part *p, const char *f) {
  int ok = 1;
  switch (p->fast) {
    case FAST_STAR:
      return *f && *f != '.';
    case FAST_QMARKS:
      if (u16_len(f) != p->qlen) return 0;
      [[fallthrough]];
    case FAST_STAR_EXT:
      if (*f == '.') return 0;
      if (!*p->ext) return 1;
      if (GLOB_NOCASE) {
        Arena scratch = {NULL};
        ok = ends_with(js_lower(&scratch, f), p->ext);
        ar_free(&scratch);
        return ok;
      }
      return ends_with(f, p->ext);
    case FAST_STAR_DOT_STAR:
      return *f != '.' && strchr(f, '.') != NULL;
    case FAST_DOT_STAR:
      return *f == '.' && strcmp(f, ".") != 0 && strcmp(f, "..") != 0;
    default:
      break;
  }
  if (!p->re) return 0;
  int ascii = 1;
  size_t n = 0;
  for (; f[n]; n++) {
    if ((unsigned char)f[n] >= 0x80) ascii = 0;
  }
  return tsi_regexp_find(p->re, f, (int64_t)n, 0, ascii, p->caps) >= 0;
}

// `p.split(/\/+/)`.
static Sv slash_split(Arena *a, const char *s) {
  Sv out = {NULL, 0, 0};
  const char *from = s;
  for (const char *c = s;; c++) {
    if (*c && *c != '/') continue;
    sv_push(a, &out, ar_dup(a, from, (size_t)(c - from)));
    if (!*c) break;
    while (c[1] == '/') c++;
    from = c + 1;
  }
  return out;
}

typedef struct {
  Sv *v;
  size_t n, cap;
} GlobParts;

static void gp_push(Arena *a, GlobParts *g, Sv parts) {
  if (g->n == g->cap) {
    size_t cap = g->cap ? g->cap * 2 : 4;
    Sv *v = ar_alloc(a, cap * sizeof *v);
    if (g->n) memcpy(v, g->v, g->n * sizeof *v);
    g->v = v;
    g->cap = cap;
  }
  g->v[g->n++] = parts;
}

static int plain_part(const char *p) {
  return p && *p && strcmp(p, ".") != 0 && strcmp(p, "..") != 0;
}

// `.` and empty segments in the middle mean nothing, and neither does a
// trailing one after a lone `.`. Answers whether anything went.
static int drop_empties(Sv *parts) {
  int did = 0;
  for (long i = 1; i < (long)parts->n - 1; i++) {
    const char *p = parts->v[i];
    if (i == 1 && !*p && !*parts->v[0]) continue;
    if (!strcmp(p, ".") || !*p) {
      did = 1;
      sv_remove(parts, (size_t)i, 1);
      i--;
    }
  }
  if (parts->n == 2 && !strcmp(parts->v[0], ".")
      && (!strcmp(parts->v[1], ".") || !*parts->v[1])) {
    did = 1;
    parts->n--;
  }
  return did;
}

// minimatch's first phase at its second optimisation level, one pattern at a
// time: `**/**` is `**`, `<p>/..` is nothing, and `**/../<p>/<p>` becomes two
// patterns, because a `**` followed by `..` restarts the walk each time it is
// met and the pair of patterns does not.
static void first_phase(Arena *a, GlobParts *g) {
  int did;
  do {
    did = 0;
    for (size_t at = 0; at < g->n; at++) {
      long gs = -1;
      while ((gs = sv_index(&g->v[at], "**", gs + 1)) != -1) {
        Sv *parts = &g->v[at];
        long gss = gs;
        while (is(sv_at(parts, gss + 1), "**")) gss++;
        if (gss > gs) sv_remove(parts, (size_t)gs + 1, (size_t)(gss - gs));
        const char *next = sv_at(parts, gs + 1);
        const char *p = sv_at(parts, gs + 2);
        const char *p2 = sv_at(parts, gs + 3);
        if (!is(next, "..")) continue;
        if (!plain_part(p) || !plain_part(p2)) continue;
        did = 1;
        sv_remove(parts, (size_t)gs, 1);
        Sv other = {NULL, 0, 0};
        for (size_t i = 0; i < parts->n; i++) sv_push(a, &other, parts->v[i]);
        other.v[gs] = "**";
        gp_push(a, g, other);
        gs--;
      }
      Sv *parts = &g->v[at];
      if (drop_empties(parts)) did = 1;
      long dd = 0;
      while ((dd = sv_index(parts, "..", dd + 1)) != -1) {
        const char *p = sv_at(parts, dd - 1);
        if (!plain_part(p) || !strcmp(p, "**")) continue;
        did = 1;
        int need_dot = dd == 1 && is(sv_at(parts, dd + 1), "**");
        if (need_dot) {
          parts->v[dd - 1] = ".";
          sv_remove(parts, (size_t)dd, 1);
        } else {
          sv_remove(parts, (size_t)dd - 1, 2);
        }
        if (parts->n == 0) sv_push(a, parts, "");
        dd -= 2;
      }
    }
  } while (did);
}

// Whether two patterns are one, where a `*` in either stands for a plain
// segment in the other and a `**` for nothing at all. Answers the merged
// pattern through `out`.
static int parts_match(Arena *a, const Sv *x, const Sv *y, Sv *out) {
  size_t xi = 0, yi = 0;
  char which = 0;
  Sv result = {NULL, 0, 0};
  while (xi < x->n && yi < y->n) {
    const char *p = x->v[xi];
    const char *q = y->v[yi];
    if (!strcmp(p, q)) {
      sv_push(a, &result, which == 'b' ? q : p);
      xi++;
      yi++;
    } else if (!strcmp(p, "**") && is(sv_at(x, (long)xi + 1), q)) {
      sv_push(a, &result, p);
      xi++;
    } else if (!strcmp(q, "**") && is(sv_at(y, (long)yi + 1), p)) {
      sv_push(a, &result, q);
      yi++;
    } else if (!strcmp(p, "*") && *q && *q != '.' && strcmp(q, "**") != 0) {
      if (which == 'b') return 0;
      which = 'a';
      sv_push(a, &result, p);
      xi++;
      yi++;
    } else if (!strcmp(q, "*") && *p && *p != '.' && strcmp(p, "**") != 0) {
      if (which == 'a') return 0;
      which = 'b';
      sv_push(a, &result, q);
      xi++;
      yi++;
    } else {
      return 0;
    }
  }
  if (x->n != y->n) return 0;
  *out = result;
  return 1;
}

// The second phase: of two patterns one of which says everything the other
// does, the wider is kept, in the later one's place.
static void second_phase(Arena *a, GlobParts *g) {
  for (size_t i = 0; i + 1 < g->n; i++) {
    for (size_t j = i + 1; j < g->n; j++) {
      Sv merged;
      if (!parts_match(a, &g->v[i], &g->v[j], &merged)) continue;
      g->v[i].n = 0;
      g->v[j] = merged;
      break;
    }
  }
  size_t kept = 0;
  for (size_t i = 0; i < g->n; i++) {
    if (g->v[i].n) g->v[kept++] = g->v[i];
  }
  g->n = kept;
}

// A pattern as node's `createMatcher` compiles it.
static Mm *mm_new(Mk *k, ReList *res, const char *pattern) {
  Mm *m = ar_alloc(k->a, sizeof *m);
  memset(m, 0, sizeof *m);
  char *text = ar_str(k->a, pattern);
  for (char *c = text; *c; c++) {
    if (*c == '\\') *c = '/';
  }
  if (!*text) {
    m->empty = 1;
    return m;
  }
  Sv globs = brace_expand(k->a, text);
  GlobParts g = {NULL, 0, 0};
  for (size_t i = 0; i < globs.n; i++) gp_push(k->a, &g, slash_split(k->a, globs.v[i]));
  first_phase(k->a, &g);
  second_phase(k->a, &g);
  m->set = ar_alloc(k->a, (g.n ? g.n : 1) * sizeof *m->set);
  m->nset = g.n;
  for (size_t i = 0; i < g.n; i++) {
    PatSet *s = &m->set[i];
    s->glob = g.v[i];
    s->n = g.v[i].n;
    s->parts = ar_alloc(k->a, (s->n ? s->n : 1) * sizeof *s->parts);
    for (size_t j = 0; j < s->n; j++) s->parts[j] = mm_parse(k, res, g.v[i].v[j]);
  }
  return m;
}

// What a path's own `.` and `..` reduce to before it is matched, which is
// minimatch's `levelTwoFileOptimize`.
static size_t file_optimize(const char **parts, size_t n) {
  int did;
  do {
    did = 0;
    Sv view = {parts, n, n};
    if (drop_empties(&view)) did = 1;
    long dd = 0;
    while ((dd = sv_index(&view, "..", dd + 1)) != -1) {
      const char *p = sv_at(&view, dd - 1);
      if (!plain_part(p) || !strcmp(p, "**")) continue;
      did = 1;
      sv_remove(&view, (size_t)dd - 1, 2);
      dd -= 2;
    }
    n = view.n;
  } while (did);
  if (n == 0) {
    parts[0] = "";
    n = 1;
  }
  return n;
}

// A run of segments against a run of pattern parts with no `**` among them.
static int match_run(const char **file, size_t fl, const Part *pat, size_t pl) {
  size_t fi = 0, pi = 0;
  for (; fi < fl && pi < pl; fi++, pi++) {
    const Part *p = &pat[pi];
    if (p->kind == P_GLOBSTAR) return 0;
    if (p->kind == P_STR ? strcmp(file[fi], p->str) != 0 : !part_test(p, file[fi])) return 0;
  }
  if (fi == fl && pi == pl) return 1;
  if (fi == fl) return 0;
  // The pattern ran out first, which is still a match where all that is left
  // of the path is the empty segment a trailing slash leaves.
  return fi == fl - 1 && !*file[fi];
}

static int dotted(const char *f) { return *f == '.'; }

typedef struct {
  const Part *parts;
  size_t n;
  long after;
} Section;

#define MAX_GLOBSTAR_RECURSION 200

// The sections between the `**`s, each tried at every place it could start.
// Answers -1 for "no, and nothing further along can either".
static int match_sections(const char **file, size_t fl, const Section *secs, size_t nsecs,
                          size_t fi, size_t at, int depth, int saw_tail) {
  if (at >= nsecs) {
    for (size_t i = fi; i < fl; i++) {
      saw_tail = 1;
      if (dotted(file[i])) return 0;
    }
    return saw_tail;
  }
  const Section *s = &secs[at];
  while ((long)fi <= s->after) {
    size_t end = fi + s->n < fl ? fi + s->n : fl;
    if (match_run(file + fi, end - fi, s->parts, s->n) && depth < MAX_GLOBSTAR_RECURSION) {
      int sub = match_sections(file, fl, secs, nsecs, fi + s->n, at + 1, depth + 1, saw_tail);
      if (sub != 0) return sub;
    }
    if (fi >= fl || dotted(file[fi])) return 0;
    fi++;
  }
  return -1;
}

static int match_globstar(Arena *a, const char **file, size_t fl, const PatSet *pat) {
  size_t first = 0, last = 0;
  for (size_t i = 0; i < pat->n; i++) {
    if (pat->parts[i].kind == P_GLOBSTAR) last = i;
  }
  while (pat->parts[first].kind != P_GLOBSTAR) first++;
  const Part *head = pat->parts;
  size_t head_n = first;
  const Part *body = pat->parts + first + 1;
  size_t body_n = last > first ? last - first - 1 : 0;
  const Part *tail = pat->parts + last + 1;
  size_t tail_n = pat->n - last - 1;

  size_t fi = 0;
  if (head_n) {
    if (!match_run(file, head_n < fl ? head_n : fl, head, head_n)) return 0;
    fi += head_n;
  }
  size_t tail_match = 0;
  if (tail_n) {
    if (tail_n + fi > fl) return 0;
    size_t tail_start = fl - tail_n;
    if (match_run(file + tail_start, fl - tail_start, tail, tail_n)) {
      tail_match = tail_n;
    } else {
      if (*file[fl - 1] || fi + tail_n == fl) return 0;
      tail_start--;
      if (!match_run(file + tail_start, fl - tail_start, tail, tail_n)) return 0;
      tail_match = tail_n + 1;
    }
  }
  if (!body_n) {
    int saw_some = tail_match != 0;
    for (size_t i = fi; i + tail_match < fl; i++) {
      saw_some = 1;
      if (dotted(file[i])) return 0;
    }
    return saw_some;
  }
  Section *secs = ar_alloc(a, (body_n + 1) * sizeof *secs);
  long *sums = ar_alloc(a, (body_n + 2) * sizeof *sums);
  size_t nsecs = 1, nsums = 1;
  long plain = 0;
  secs[0] = (Section){body, 0, 0};
  sums[0] = 0;
  for (size_t i = 0; i < body_n; i++) {
    if (body[i].kind == P_GLOBSTAR) {
      sums[nsums++] = plain;
      secs[nsecs++] = (Section){body + i + 1, 0, 0};
    } else {
      secs[nsecs - 1].n++;
      plain++;
    }
  }
  long file_length = (long)fl - (long)tail_match;
  for (size_t i = 0; i < nsecs; i++) {
    secs[i].after = file_length - (sums[nsecs - 1 - i] + (long)secs[i].n);
  }
  return match_sections(file, fl, secs, nsecs, fi, 0, 0, tail_match != 0) > 0;
}

// `matcher.match(path)`: whether the whole path is one the pattern names.
static int mm_match(const Mm *m, const char *path) {
  if (m->empty) return !*path;
  _Alignas(16) char room[2048];
  Arena scratch = {NULL};
  ar_borrow(&scratch, room, sizeof room);
  Sv ff = slash_split(&scratch, path);
  int hit = 0;
  for (size_t i = 0; i < m->nset && !hit; i++) {
    const PatSet *pat = &m->set[i];
    ff.n = file_optimize(ff.v, ff.n);
    int globstar = 0;
    for (size_t j = 0; j < pat->n; j++) {
      if (pat->parts[j].kind == P_GLOBSTAR) globstar = 1;
    }
    hit = globstar ? match_globstar(&scratch, ff.v, ff.n, pat)
                   : match_run(ff.v, ff.n, pat->parts, pat->n);
  }
  ar_free(&scratch);
  return hit;
}

static void res_drop(ReList *res) {
  for (size_t i = 0; i < res->n; i++) ts_regexp_drop(res->v[i]);
  res->n = 0;
}

// A pattern `path.matchesGlob` has compiled, kept for the next call.
//
// Node keeps the last 250 matchers for the same reason: a program asks about
// many paths under few patterns, and compiling one is the expensive half, a
// regular expression where a segment has a class or an extglob in it. Over
// two thousand paths at `-O1`, `src/*/mod*/file[0-9].{ts,js}` was 6.0
// microseconds a call compiled each time and 0.18 kept, against node's 0.56.
//
// Per thread, because a `RegExp` is its thread's: it is counted without a
// lock and keeps scratch of its own. Sixteen, and the least recently used
// goes, so what a thread holds at its end is bounded.
#define MATCH_CACHE 16

typedef struct {
  char *pattern;
  size_t hash;
  Arena arena;
  ReList res;
  Mm *m;
  uint64_t used;
} Compiled;

static _Thread_local Compiled match_cache[MATCH_CACHE];
static _Thread_local uint64_t match_clock;

// `path.matchesGlob`, which is the matcher asked about one path.
int32_t ts_path_matches_glob(TsString *path, TsString *pattern) {
  const char *text = tsi_cstr(pattern);
  size_t hash = str_hash(text);
  Compiled *slot = NULL;
  Compiled *oldest = &match_cache[0];
  for (size_t i = 0; i < MATCH_CACHE && !slot; i++) {
    Compiled *c = &match_cache[i];
    if (c->pattern && c->hash == hash && !strcmp(c->pattern, text)) slot = c;
    else if (c->used < oldest->used) oldest = c;
  }
  if (!slot) {
    Arena arena = {NULL};
    Mk k = {&arena, NULL, 0};
    ReList res = {NULL, 0, 0};
    Mm *m = mm_new(&k, &res, text);
    if (k.err) {
      char err[512];
      snprintf(err, sizeof err, "%s", k.err);
      res_drop(&res);
      ar_free(&arena);
      tsi_throw_named("SyntaxError", err);
    }
    size_t n = strlen(text) + 1;
    char *kept = malloc(n);
    if (!kept) trap("out of memory keeping a pattern");
    memcpy(kept, text, n);
    slot = oldest;
    if (slot->pattern) {
      res_drop(&slot->res);
      ar_free(&slot->arena);
      free(slot->pattern);
    }
    *slot = (Compiled){kept, hash, arena, res, m, 0};
  }
  slot->used = ++match_clock;
  return mm_match(slot->m, tsi_cstr(path));
}

// ----------------------------------------------------------------- the walk
//
// `lib/internal/fs/glob.js`. A stack of directories, each with the patterns
// that have reached it and, per pattern, the set of positions it is at: a set
// because `**` may take any number of segments, so `a/**/b` is at two
// positions at once inside `a`. A directory is read only where some position
// could still go through it, and a position that is a plain string is not
// read at all: it is one `lstat` of that name.
//
// The order is the stack's. The children of one directory are queued in
// `readdir`'s order, which is sorted, and taken off the end, so the last
// sibling is walked first and each one all the way down before the next.
//
// **What is cached is what node caches, held the way node holds it.** A
// `Dirent` node has made once is the object it hands out every time after,
// and it renames one in place where a pattern names an entry by a spelling
// that is not its own (`..` is the case). A program holding the first sees
// the rename, so an entry here is one record and at most one counted object.

typedef struct {
  const char *name;
  const char *parent;
  int mode;
  TsDirent *obj;
} Ent;

// What node's stat cache holds under a path: an entry, the knowledge that
// there is none, or the promise of either. The asynchronous walk stores
// promises and the synchronous lookups inside it will not read one, which is
// node's own rule and decides which object a later reader is handed.
typedef struct {
  int promise;
  Ent *ent;
} StatSlot;

typedef struct {
  Ent **v;
  size_t n;
} Kids;

typedef struct {
  long *v;
  size_t n, cap;
} IntSet;

// One alternative of one pattern, as written. `key` is the segments joined
// again and `keyoff` where each begins in it, so the text node keys its
// "already walked from here" set on is a suffix and costs nothing to make.
typedef struct {
  const Part *parts;
  size_t n;
  const char *key;
  size_t *keyoff;
} PatBase;

typedef struct {
  const PatBase *b;
  IntSet indexes;
  IntSet symlinks;
} Pattern;

typedef struct {
  const char *path;
  Pattern **pats;
  size_t n, cap;
} Item;

// How the walk is being run. Synchronously it reads the tree itself and
// never stops; as a generator or as the task behind `fs.glob` it hands each
// read to the pool and gives up a turn wherever node's own would.
enum { M_SYNC, M_AGEN, M_TASK };
// Why the walk came back: it finished, it has a result, it owes a turn, or
// it is waiting on a read.
enum { W_DONE, W_YIELD, W_TICK, W_IO };
enum { IO_LSTAT, IO_READDIR };

typedef struct Walk {
  Arena a;
  int mode;
  int types;
  // One for whoever runs the walk and one for a read in flight, which has to
  // outlive a generator dropped under it.
  int refs;
  int dead;
  int built;

  // What the call was handed, kept until the patterns are compiled. For the
  // generator that is its first step and not the call: node builds its
  // matchers inside the generator's body, so a pattern it cannot compile
  // rejects the first `next()` rather than throwing where `glob` was called.
  void *in_pattern;
  int in_many;
  int in_cwd_url;
  TsString *in_cwd;
  TsArray *in_exclude;
  void *exclude_fn;

  const char *root;
  Mm **excl;
  size_t nexcl;
  ReList res;
  Pattern **patterns;
  size_t npatterns;

  Map seen;
  Map stats;
  Map dirs;
  Map results;
  Sv order;
  Ent **order_ents;
  size_t order_ents_n, order_ents_cap;
  Map sub_index;
  Item *subs;
  size_t nsubs, subcap;
  Item *queue;
  size_t qn, qcap;
  Ent **objs;
  size_t nobjs, objcap;

  // Where the walk is, which is every local of node's generator: a body
  // that stops in the middle of nested loops keeps them here.
  int pc, ipc, r, tk, otk;
  size_t yi;
  Item item;
  size_t pi;
  Pattern *pat;
  const char *path;
  const char *fullpath;
  const char *tmp;
  const char *first;
  const char *parent;
  Ent *stat, *stat2;
  int is_dir, is_last;
  Kids *kids;
  Kids one_kids;
  Ent *one[1];
  size_t ci, ii;
  Ent *entry;
  const char *entry_path;
  const char *entry_full;
  int entry_is_dir;
  IntSet sub, nsym;
  long index;
  const Part *cur;
  int next_matches, from_symlink;

  int io_op;
  const char *io_path;
  int io_exists, io_mode;
  TsDirEntry *io_names;
  size_t io_n;
  int *io_modes;

  const char *out_path;
  Ent *out_ent;

  TsPromise *wait;
  TsPromise *tick;
  TsArray *all;
  // The string lent to the `exclude` function, held here across the call so
  // a throw out of it does not leak one.
  TsString *arg;
} Walk;

static int iset_has(const IntSet *s, long x) {
  for (size_t i = 0; i < s->n; i++) {
    if (s->v[i] == x) return 1;
  }
  return 0;
}

static void iset_add(Walk *w, IntSet *s, long x) {
  if (iset_has(s, x)) return;
  if (s->n == s->cap) {
    size_t cap = s->cap ? s->cap * 2 : 4;
    long *v = ar_alloc(&w->a, cap * sizeof *v);
    if (s->n) memcpy(v, s->v, s->n * sizeof *v);
    s->v = v;
    s->cap = cap;
  }
  s->v[s->n++] = x;
}

static Pattern *pat_child(Walk *w, const Pattern *p, IntSet indexes, IntSet symlinks) {
  Pattern *c = ar_alloc(&w->a, sizeof *c);
  c->b = p->b;
  c->indexes = indexes;
  c->symlinks = symlinks;
  return c;
}

static Pattern *pat_at_index(Walk *w, const Pattern *p, long index) {
  IntSet one = {NULL, 0, 0};
  iset_add(w, &one, index);
  return pat_child(w, p, one, (IntSet){NULL, 0, 0});
}

static const Part *pat_at(const Pattern *p, long index) {
  return index >= 0 && (size_t)index < p->b->n ? &p->b->parts[index] : NULL;
}

static int pat_test(const Pattern *p, long index, const char *name) {
  const Part *part = pat_at(p, index);
  if (!part) return 0;
  if (part->kind == P_GLOBSTAR) return 1;
  if (part->kind == P_STR) return !strcmp(part->str, name);
  return part_test(part, name);
}

static const char *pat_key(const Pattern *p, long index) {
  size_t at = index < 0 ? 0 : (size_t)index > p->b->n ? p->b->n : (size_t)index;
  return p->b->key + p->b->keyoff[at];
}

static int pat_is_last(const Pattern *p, int is_directory) {
  long last = (long)p->b->n - 1;
  if (iset_has(&p->indexes, last)) return 1;
  const Part *end = pat_at(p, last);
  const Part *before = pat_at(p, last - 1);
  return end && end->kind == P_STR && !*end->str && is_directory
         && iset_has(&p->indexes, last - 1) && before && before->kind == P_GLOBSTAR;
}

static const char *w_resolve(Walk *w, const char *path) {
  char buf[TS_PATH_MAX];
  size_t n = tsi_path_resolve2(buf, w->root, strlen(w->root), path, strlen(path));
  return ar_dup(&w->a, buf, n);
}

static const char *w_join(Walk *w, const char *x, const char *y) {
  char buf[TS_PATH_MAX];
  size_t n = tsi_path_join2(buf, x, strlen(x), y, strlen(y));
  return ar_dup(&w->a, buf, n);
}

// `join(dir, name)` for a name a directory listed, which is most of the
// joins a walk makes and needs no normalising: the directory is already what
// `join` answered and the name is one segment. A name that is `.` or `..`
// came from a pattern rather than a directory and goes the long way.
static const char *w_join_name(Walk *w, const char *dir, const char *name) {
  if (!*name || (name[0] == '.' && (!name[1] || (name[1] == '.' && !name[2])))) {
    return w_join(w, dir, name);
  }
  size_t dn = strlen(dir), nn = strlen(name);
  if (dn == 1 && dir[0] == '.') return ar_dup(&w->a, name, nn);
  size_t slash = dir[dn - 1] != '/';
  char *out = ar_alloc(&w->a, dn + slash + nn + 1);
  memcpy(out, dir, dn);
  if (slash) out[dn] = '/';
  memcpy(out + dn + slash, name, nn + 1);
  return out;
}

static int is_excluded(Walk *w, const char *value) {
  for (size_t i = 0; i < w->nexcl; i++) {
    if (mm_match(w->excl[i], value)) return 1;
  }
  return 0;
}

static Ent *ent_new(Walk *w, const char *name, const char *parent, int mode) {
  Ent *e = ar_alloc(&w->a, sizeof *e);
  e->name = name;
  e->parent = parent;
  e->mode = mode;
  e->obj = NULL;
  return e;
}

// node's `DirentFromStats(basename(path), stat, dirname(path))`.
static Ent *ent_for_path(Walk *w, const char *path, int mode) {
  size_t len = strlen(path), bn, dn;
  const char *base = tsi_path_basename(path, len, &bn);
  const char *dir = tsi_path_dirname(path, len, &dn);
  return ent_new(w, ar_dup(&w->a, base, bn), ar_dup(&w->a, dir, dn), mode);
}

static TsDirent *ent_obj(Walk *w, Ent *e) {
  if (e->obj) return e->obj;
  e->obj = tsi_dirent_new(e->name, e->parent, e->mode);
  if (w->nobjs == w->objcap) {
    size_t cap = w->objcap ? w->objcap * 2 : 16;
    Ent **v = ar_alloc(&w->a, cap * sizeof *v);
    if (w->nobjs) memcpy(v, w->objs, w->nobjs * sizeof *v);
    w->objs = v;
    w->objcap = cap;
  }
  w->objs[w->nobjs++] = e;
  return e->obj;
}

static void ent_rename(Ent *e, const char *name) {
  e->name = name;
  if (e->obj) tsi_dirent_rename(e->obj, name);
}

static StatSlot *stat_put(Walk *w, const char *path, int promise, Ent *ent) {
  void **v = map_slot(NULL, &w->stats, path, 0);
  if (!v) {
    v = map_slot(&w->a, &w->stats, ar_str(&w->a, path), 1);
    *v = ar_alloc(&w->a, sizeof(StatSlot));
  }
  StatSlot *s = *v;
  s->promise = promise;
  s->ent = ent;
  return s;
}

// `cache.statSync(path)`: what is known, unless what is known is a promise.
static Ent *stat_sync(Walk *w, const char *path) {
  void **v = map_slot(NULL, &w->stats, path, 0);
  if (v) {
    StatSlot *s = *v;
    if (s->ent && !s->promise) return s->ent;
  }
  struct stat st;
  Ent *e = lstat(path, &st) == 0 ? ent_for_path(w, path, (int)(st.st_mode & S_IFMT)) : NULL;
  stat_put(w, path, 0, e);
  return e;
}

// `cache.stat(path)` where it needs no read: an entry, or a promise whatever
// it settled with.
static int stat_cached(Walk *w, const char *path, Ent **out) {
  void **v = map_slot(NULL, &w->stats, path, 0);
  if (!v) return 0;
  StatSlot *s = *v;
  if (!s->promise && !s->ent) return 0;
  *out = s->ent;
  return 1;
}

// One directory's names and kinds, in plain memory: a pool thread runs this.
static void read_names(const char *path, TsDirEntry **names, size_t *n, int **modes) {
  int err = 0;
  *n = 0;
  *modes = NULL;
  *names = tsi_dir_entries(path, n, &err);
  if (!*names) {
    *n = 0;
    return;
  }
  *modes = malloc((*n ? *n : 1) * sizeof **modes);
  if (!*modes) {
    tsi_entries_free(*names, *n);
    *names = NULL;
    *n = 0;
    return;
  }
  for (size_t i = 0; i < *n; i++) {
    (*modes)[i] = tsi_entry_mode(path, (*names)[i].name, (*names)[i].type);
  }
}

static Kids *dirs_cached(Walk *w, const char *path) {
  void **v = map_slot(NULL, &w->dirs, path, 0);
  return v ? *v : NULL;
}

// What a read answered, as entries the walk keeps. A directory that could
// not be read has none, which is what node makes of the failure.
static Kids *dirs_put(Walk *w, const char *path) {
  Kids *k = ar_alloc(&w->a, sizeof *k);
  k->n = w->io_names ? w->io_n : 0;
  k->v = ar_alloc(&w->a, (k->n ? k->n : 1) * sizeof *k->v);
  for (size_t i = 0; i < k->n; i++) {
    const char *name = ar_dup(&w->a, w->io_names[i].name, (size_t)w->io_names[i].len);
    k->v[i] = ent_new(w, name, path, w->io_modes[i]);
  }
  if (w->io_names) tsi_entries_free(w->io_names, w->io_n);
  free(w->io_modes);
  w->io_names = NULL;
  w->io_modes = NULL;
  *map_slot(&w->a, &w->dirs, path, 1) = k;
  return k;
}

static Map *seen_set(Walk *w, const char *path, int create) {
  void **v = map_slot(NULL, &w->seen, path, 0);
  if (v) return *v;
  if (!create) return NULL;
  Map *set = ar_alloc(&w->a, sizeof *set);
  memset(set, 0, sizeof *set);
  *map_slot(&w->a, &w->seen, ar_str(&w->a, path), 1) = set;
  return set;
}

// `cache.add(path, pattern)`: record every position, and answer whether any
// of them had been here before.
static int seen_add(Walk *w, const char *path, const Pattern *p) {
  Map *set = seen_set(w, path, 1);
  size_t before = set->n;
  for (size_t i = 0; i < p->indexes.n; i++) set_add(&w->a, set, pat_key(p, p->indexes.v[i]));
  return set->n != before + p->indexes.n;
}

static int seen_has(Walk *w, const char *path, const Pattern *p, long index) {
  Map *set = seen_set(w, path, 0);
  return set && set_has(set, pat_key(p, index));
}

// Whether a matched path is excluded by any `exclude` pattern.
static int result_excluded(Walk *w, const char *value) {
  if (!w->nexcl) return 0;
  char full[TS_PATH_MAX];
  tsi_path_resolve2(full, w->root, strlen(w->root), value, strlen(value));
  return is_excluded(w, full);
}

// Record a new matched path (and, for async `withFileTypes`, its cached entry).
static void result_record(Walk *w, const char *value, Ent *ent) {
  const char *kept = ar_str(&w->a, value);
  set_add(&w->a, &w->results, kept);
  sv_push(&w->a, &w->order, kept);
  if (w->mode != M_SYNC && w->types) {
    if (w->order_ents_n == w->order_ents_cap) {
      size_t cap = w->order_ents_cap ? w->order_ents_cap * 2 : 8;
      Ent **v = ar_alloc(&w->a, cap * sizeof *v);
      if (w->order_ents_n) memcpy(v, w->order_ents, w->order_ents_n * sizeof *v);
      w->order_ents = v;
      w->order_ents_cap = cap;
    }
    w->order_ents[w->order_ents_n++] = ent;
  }
}

// The program's own `exclude`, asked about a name or about the entry.
static int call_exclude(Walk *w, Ent *e, const char *name) {
  TsClosureRef *c = w->exclude_fn;
  bool (*fn)(void *, void *, int64_t) = (bool (*)(void *, void *, int64_t))c->code;
  if (w->types) return fn(c->env, ent_obj(w, e), 1);
  w->arg = ts_str_new_lit(name);
  bool out = fn(c->env, w->arg, 1);
  ts_str_drop(w->arg);
  w->arg = NULL;
  return out;
}

static Item *sub_find(Walk *w, const char *path) {
  void **v = map_slot(NULL, &w->sub_index, path, 0);
  return v ? &w->subs[(size_t)(uintptr_t)*v - 1] : NULL;
}

static void item_push(Walk *w, Item *it, Pattern *p) {
  if (it->n == it->cap) {
    size_t cap = it->cap ? it->cap * 2 : 2;
    Pattern **v = ar_alloc(&w->a, cap * sizeof *v);
    if (it->n) memcpy(v, it->pats, it->n * sizeof *v);
    it->pats = v;
    it->cap = cap;
  }
  it->pats[it->n++] = p;
}

static void sub_push(Walk *w, const char *path, Pattern *p) {
  Item *it = sub_find(w, path);
  if (!it) {
    if (w->nsubs == w->subcap) {
      size_t cap = w->subcap ? w->subcap * 2 : 8;
      Item *v = ar_alloc(&w->a, cap * sizeof *v);
      if (w->nsubs) memcpy(v, w->subs, w->nsubs * sizeof *v);
      w->subs = v;
      w->subcap = cap;
    }
    const char *kept = ar_str(&w->a, path);
    it = &w->subs[w->nsubs++];
    *it = (Item){kept, NULL, 0, 0};
    *map_slot(&w->a, &w->sub_index, kept, 1) = (void *)(uintptr_t)w->nsubs;
  }
  item_push(w, it, p);
}

static void queue_push(Walk *w, Item it) {
  if (w->qn == w->qcap) {
    size_t cap = w->qcap ? w->qcap * 2 : 16;
    Item *v = ar_alloc(&w->a, cap * sizeof *v);
    if (w->qn) memcpy(v, w->queue, w->qn * sizeof *v);
    w->queue = v;
    w->qcap = cap;
  }
  w->queue[w->qn++] = it;
}

// `#addSubpattern`: queue a directory for a pattern, unless something
// excludes it.
//
// The entry the `exclude` function is asked about under `withFileTypes` is
// looked up by the path as the walk spells it, which is relative to `cwd`,
// and so found relative to wherever the process is. That is node's, and it
// means the function is not asked here at all for a `cwd` that is not the
// process's own; it is still asked under `**`, by the loop that reads the
// directory.
static void add_subpattern(Walk *w, const char *path, Pattern *p) {
  if (is_excluded(w, path)) return;
  if (w->nexcl) {
    char full[TS_PATH_MAX + 1];
    size_t n = tsi_path_resolve2(full, w->root, strlen(w->root), path, strlen(path));
    full[n] = '/';
    full[n + 1] = 0;
    if (is_excluded(w, full)) {
      full[n] = 0;
      Ent *st = stat_sync(w, full);
      if (!st) tsi_throw_named("TypeError", "Cannot read properties of null (reading 'isDirectory')");
      if (S_ISDIR((mode_t)st->mode)) return;
    }
  }
  if (w->exclude_fn) {
    if (w->types) {
      Ent *st = stat_sync(w, path);
      if (st && call_exclude(w, st, NULL)) return;
    } else if (call_exclude(w, NULL, path)) {
      return;
    }
  }
  sub_push(w, path, p);
}

// `#isDirectory`. A link counts as one for as long as some position here did
// not arrive through a `**` that already passed a link, which is how `**`
// comes to leave links alone while a pattern that names one walks into it.
static int is_directory(const Ent *stat, const Pattern *p) {
  if (!stat) return 0;
  if (S_ISDIR((mode_t)stat->mode)) return 1;
  if (!S_ISLNK((mode_t)stat->mode)) return 0;
  for (size_t i = 0; i < p->indexes.n; i++) {
    if (!iset_has(&p->symlinks, p->indexes.v[i])) return 1;
  }
  return 0;
}

// The body below is node's `#iterateSubpatterns` with its three kinds of
// stopping point written out, because C has no generator to write it as.
// Each macro names the state to come back to, and coming back is a jump into
// the middle of the function: nothing a later line needs may live in a local
// declared after the `switch`, which is why everything is on the walk.
#define SUSPEND(label, what) \
  do {                       \
    w->ipc = (label);        \
    return (what);           \
    case (label):;           \
  } while (0)

// The turns an `await` takes where there was nothing to wait for. Node's
// walk awaits values it already has, and a program awaiting beside the loop
// sees each of those as a turn it got to run in.
#define TICK(label, count)                                               \
  do {                                                                   \
    if (w->mode != M_SYNC) {                                             \
      for (w->tk = (count); w->tk > 0; w->tk--) SUSPEND(label, W_TICK);  \
    }                                                                    \
  } while (0)

// `await this.#cache.stat(path)`, or `statSync` for the synchronous walk.
#define AWAIT_STAT(label, dst, pth)                                                \
  do {                                                                             \
    w->io_path = (pth);                                                            \
    if (w->mode == M_SYNC) {                                                       \
      (dst) = stat_sync(w, w->io_path);                                            \
    } else if (stat_cached(w, w->io_path, &(dst))) {                               \
      TICK(label, 1);                                                              \
    } else {                                                                       \
      w->io_op = IO_LSTAT;                                                         \
      SUSPEND((label) + 1, W_IO);                                                  \
      (dst) = w->io_exists ? ent_for_path(w, w->io_path, w->io_mode) : NULL;       \
      stat_put(w, w->io_path, 1, (dst));                                           \
    }                                                                              \
  } while (0)

// `await this.#cache.readdir(path)`. Three turns where it is cached: the
// method is `async` and answers the promise it kept, and a promise returned
// from an `async` function costs two before the `await` costs its one.
#define AWAIT_READDIR(label, pth)                             \
  do {                                                        \
    w->io_path = (pth);                                       \
    w->kids = dirs_cached(w, w->io_path);                     \
    if (w->kids) {                                            \
      TICK(label, 3);                                         \
    } else if (w->mode == M_SYNC) {                           \
      read_names(w->io_path, &w->io_names, &w->io_n, &w->io_modes); \
      w->kids = dirs_put(w, w->io_path);                      \
    } else {                                                  \
      w->io_op = IO_READDIR;                                  \
      SUSPEND((label) + 1, W_IO);                             \
      w->kids = dirs_put(w, w->io_path);                      \
    }                                                         \
  } while (0)

// A result. Node 27's `Glob.prototype.glob()` walks the entire tree first,
// collecting every match into `results`, and only yields them after the walk
// completes (passing each through `Glob.prototype.glob()` and
// `fsPromises.glob()`'s `yield*`). The entry is asked for only for a new,
// non-excluded async `withFileTypes` match.
#define EMIT(pth, e)                                                               \
  do {                                                                             \
    w->out_path = (pth);                                                           \
    if (!set_has(&w->results, w->out_path) && !result_excluded(w, w->out_path)) { \
      result_record(w, w->out_path, (w->mode != M_SYNC && w->types) ? (e) : NULL); \
    }                                                                              \
  } while (0)

static int is_dot(const Part *p) { return p->kind == P_STR && !strcmp(p->str, "."); }

// The entry's path as the walk spells it, made the first time something asks:
// most names in a tree are neither a result nor a directory to go into.
static const char *entry_path(Walk *w) {
  if (!w->entry_path) w->entry_path = w_join_name(w, w->path, w->entry->name);
  return w->entry_path;
}

static int iter_run(Walk *w) {
  Pattern *pat = w->pat;
  const PatBase *b = pat->b;
  const Part *p0 = &b->parts[0];
  const Part *plast = &b->parts[b->n - 1];
  long last = (long)b->n - 1;
  switch (w->ipc) {
    case 0:
      if (seen_add(w, w->path, pat)) return W_DONE;
      w->fullpath = w_resolve(w, w->path);
      AWAIT_STAT(10, w->stat, w->fullpath);
      w->is_dir = is_directory(w->stat, pat);
      TICK(14, 1);
      w->is_last = pat_is_last(pat, w->is_dir);
      if (is_excluded(w, w->fullpath)) return W_DONE;
      if (iset_has(&pat->indexes, 0) && p0->kind == P_STR) {
        // A pattern that starts at the root, above the directory, or at it.
        const char *from = !*p0->str ? "/" : !strcmp(p0->str, "..") ? "../" : is_dot(p0) ? "." : NULL;
        if (from) {
          add_subpattern(w, from, pat_at_index(w, pat, 1));
          return W_DONE;
        }
      }
      if (w->is_last && plast->kind == P_STR) {
        w->tmp = w_join(w, w->fullpath, plast->str);
        AWAIT_STAT(20, w->stat2, w->tmp);
        if (w->stat2 && (*plast->str || w->is_dir)) {
          EMIT(w_join(w, w->path, plast->str), w->stat2);
        }
        if (pat->indexes.n == 1 && iset_has(&pat->indexes, last)) return W_DONE;
      } else if (w->is_last && plast->kind == P_GLOBSTAR
                 && (strcmp(w->path, ".") != 0 || is_dot(p0) || (last == 0 && w->stat))) {
        EMIT(w->path, w->stat);
      }
      if (!w->is_dir) return W_DONE;
      // `#isCyclic` and `#nextRealpaths`, awaited each, which only following
      // links gives anything to do.
      TICK(32, 2);

      w->first = NULL;
      if (pat->indexes.n == 1) {
        const Part *only = pat_at(pat, pat->indexes.v[0]);
        if (only && only->kind == P_STR) w->first = only->str;
      }
      if (w->first) {
        w->tmp = w_join(w, w->fullpath, w->first);
        AWAIT_STAT(36, w->stat2, w->tmp);
        if (!w->stat2) return W_DONE;
        ent_rename(w->stat2, w->first);
        w->one[0] = w->stat2;
        w->one_kids = (Kids){w->one, 1};
        w->kids = &w->one_kids;
      } else {
        AWAIT_READDIR(40, w->fullpath);
      }

      for (w->ci = 0; w->ci < w->kids->n; w->ci++) {
        w->entry = w->kids->v[w->ci];
        w->entry_path = NULL;
        w->entry_full = w_join_name(w, w->fullpath, w->entry->name);
        stat_put(w, w->entry_full, 0, w->entry);
        w->entry_is_dir = S_ISDIR((mode_t)w->entry->mode);
        w->sub = (IntSet){NULL, 0, 0};
        w->nsym = (IntSet){NULL, 0, 0};
        for (w->ii = 0; w->ii < pat->indexes.n; w->ii++) {
          w->index = pat->indexes.v[w->ii];
          w->cur = pat_at(pat, w->index);
          if (w->cur && w->cur->kind == P_GLOBSTAR) {
            w->next_matches = pat_test(pat, w->index + 1, w->entry->name);
            if (w->entry->name[0] == '.') {
              // `**` enters a dotted name only where what follows it names one.
              long after = w->index + 1;
              while (pat_at(pat, after) && pat_at(pat, after)->kind == P_GLOBSTAR) after++;
              if (!pat_test(pat, after, w->entry->name)) continue;
            }
            if (w->exclude_fn && call_exclude(w, w->entry, w->entry->name)) continue;
            w->from_symlink = iset_has(&pat->symlinks, w->index);
            if (!w->from_symlink && w->entry_is_dir) {
              iset_add(w, &w->sub, w->index);
            } else if (!w->from_symlink && w->index == last) {
              EMIT(entry_path(w), w->entry);
            }
            if (w->next_matches && w->index + 1 == last && !w->is_last) {
              EMIT(entry_path(w), w->entry);
            } else if (w->next_matches && w->entry_is_dir) {
              iset_add(w, &w->sub, w->index + 2);
            }
            if ((w->next_matches || is_dot(p0)) && w->entry_is_dir && !w->from_symlink) {
              iset_add(w, &w->sub, w->index + 1);
            }
            if (S_ISLNK((mode_t)w->entry->mode)) iset_add(w, &w->nsym, w->index);
            if (w->entry_is_dir && pat_at(pat, w->index + 1)
                && pat_at(pat, w->index + 1)->kind == P_STR
                && !strcmp(pat_at(pat, w->index + 1)->str, "..")) {
              // `**/..`: this directory and the one above it both go round
              // again, or are the answer where `..` ends the pattern.
              w->parent = w_join(w, w->path, "..");
              if (w->index + 1 < last) {
                if (!sub_find(w, w->path) && !seen_has(w, w->path, pat, w->index + 2)) {
                  sub_push(w, w->path, pat_at_index(w, pat, w->index + 2));
                }
                if (!sub_find(w, w->parent) && !seen_has(w, w->parent, pat, w->index + 2)) {
                  sub_push(w, w->parent, pat_at_index(w, pat, w->index + 2));
                }
              } else {
                if (!seen_has(w, w->path, pat, w->index + 1)) {
                  seen_add(w, w->path, pat_at_index(w, pat, w->index + 1));
                  EMIT(w->path, stat_sync(w, w->fullpath));
                }
                if (!seen_has(w, w->path, pat, w->index + 1)
                    || !seen_has(w, w->parent, pat, w->index + 1)) {
                  seen_add(w, w->parent, pat_at_index(w, pat, w->index + 1));
                  EMIT(w->parent, stat_sync(w, w_join(w, w->root, w->parent)));
                }
              }
            }
          }
          if (w->cur && w->cur->kind == P_STR) {
            if (pat_test(pat, w->index, w->entry->name) && w->index != last) {
              iset_add(w, &w->sub, w->index + 1);
            } else if (is_dot(w->cur) && pat_test(pat, w->index + 1, w->entry->name)) {
              if (w->index + 1 == last) {
                EMIT(entry_path(w), w->entry);
              } else {
                iset_add(w, &w->sub, w->index + 2);
              }
            }
          }
          if (w->cur && w->cur->kind == P_RE && pat_test(pat, w->index, w->entry->name)) {
            if (w->index == last) {
              EMIT(entry_path(w), w->entry);
            } else if (w->entry_is_dir) {
              iset_add(w, &w->sub, w->index + 1);
            }
          }
        }
        if (w->sub.n > 0) add_subpattern(w, entry_path(w), pat_child(w, pat, w->sub, w->nsym));
      }
      break;
    default:
      break;
  }
  return W_DONE;
}

// A result as the value the program is handed: the path, or the entry, which
// is the one object however many times it is answered. Zero where node would
// have answered `null` for an entry that is no longer there.
static void *walk_value(Walk *w) {
  if (!w->types) return ts_str_new_lit(w->out_path);
  if (!w->out_ent) return NULL;
  TsDirent *d = ent_obj(w, w->out_ent);
  ts_dirent_dup(d);
  return d;
}

// node's `glob()`, the generator over the stack, and above it the one
// `fsPromises.glob` is. Node 27 collects all matches during the walk and then
// yields each collected result through `Glob.prototype.glob()` and
// `fsPromises.glob()`'s `yield*` (2 ticks here + 1 in the consumer's
// `for await` = 3 turns between consecutive entries).
static int walk_run(Walk *w) {
  switch (w->pc) {
    case 0:
      queue_push(w, (Item){".", w->patterns, w->npatterns, w->npatterns});
      while (w->qn > 0) {
        w->item = w->queue[--w->qn];
        for (w->pi = 0; w->pi < w->item.n; w->pi++) {
          w->pat = w->item.pats[w->pi];
          w->path = w->item.path;
          w->ipc = 0;
          for (;;) {
            case 1:
              w->r = iter_run(w);
              if (w->r == W_DONE) break;
              w->pc = 1;
              return w->r;
          }
          if (w->mode != M_SYNC) {
            w->pc = 3;
            return W_TICK;
            case 3:;
          }
        }
        for (size_t i = 0; i < w->nsubs; i++) queue_push(w, w->subs[i]);
        w->nsubs = 0;
        w->sub_index = (Map){NULL, NULL, 0, 0};
      }
      if (w->mode == M_SYNC) break;
      if (w->mode == M_TASK) {
        for (w->yi = 0; w->yi < w->order.n; w->yi++) {
          w->out_path = w->order.v[w->yi];
          w->out_ent = w->types ? w->order_ents[w->yi] : NULL;
          void *v = walk_value(w);
          if (v) ts_store_ptr(ts_array_push_slot(w->all), v);
        }
      } else {
        for (w->yi = 0; w->yi < w->order.n; w->yi++) {
          w->out_path = w->order.v[w->yi];
          w->out_ent = w->types ? w->order_ents[w->yi] : NULL;
          for (w->otk = 2; w->otk > 0; w->otk--) {
            w->pc = 2;
            return W_TICK;
            case 2:;
          }
          w->pc = 5;
          return W_YIELD;
          case 5:;
        }
      }
      w->pc = 4;
      return W_TICK;
      case 4:;
      break;
    default:
      break;
  }
  return W_DONE;
}

static void walk_free(Walk *w) {
  for (size_t i = 0; i < w->nobjs; i++) ts_dirent_drop(w->objs[i]->obj);
  res_drop(&w->res);
  if (w->io_names) tsi_entries_free(w->io_names, w->io_n);
  free(w->io_modes);
  if (w->wait) ts_promise_drop(w->wait);
  if (w->tick) ts_promise_drop(w->tick);
  if (w->all) ts_array_drop(w->all);
  if (w->arg) ts_str_drop(w->arg);
  if (w->in_many) ts_array_drop(w->in_pattern);
  else ts_str_drop(w->in_pattern);
  if (w->in_cwd) ts_str_drop(w->in_cwd);
  if (w->in_exclude) ts_array_drop(w->in_exclude);
  if (w->exclude_fn) ts_elem_closure.drop(w->exclude_fn);
  ar_free(&w->a);
  free(w);
}

// What dropping a generator or finishing a task does to its walk: a read
// still on a pool thread keeps the memory until it has answered.
static void walk_release(void *frame) {
  Walk *w = frame;
  w->dead = 1;
  if (--w->refs == 0) walk_free(w);
}

// What the compiler says about a call beside its arguments, which
// `crates/ferrits/src/build/lower/fs.rs` names the same way. Nothing checks
// the two against each other, so they change together.
#define GLOB_MANY 1
#define GLOB_TYPES 2
#define GLOB_CWD_URL 4

// An option that was `undefined` or `null` is one that was not written.
static void *given(void *v) { return v == tsi_null ? NULL : v; }

static Walk *walk_new(int mode, void *pattern, TsString *cwd, TsArray *exclude,
                      void *exclude_fn, int64_t flags) {
  Walk *w = calloc(1, sizeof *w);
  if (!w) trap("out of memory starting a glob");
  w->mode = mode;
  w->types = (flags & GLOB_TYPES) != 0;
  w->refs = 1;
  w->in_pattern = pattern;
  w->in_many = (flags & GLOB_MANY) != 0;
  if (w->in_many) ts_array_dup(pattern);
  else ts_str_dup(pattern);
  w->in_cwd = given(cwd);
  w->in_cwd_url = (flags & GLOB_CWD_URL) != 0;
  if (w->in_cwd) ts_str_dup(w->in_cwd);
  w->in_exclude = given(exclude);
  if (w->in_exclude) ts_array_dup(w->in_exclude);
  w->exclude_fn = given(exclude_fn);
  if (w->exclude_fn) ts_elem_closure.dup(w->exclude_fn);
  return w;
}

// node's `Glob` constructor: the `exclude` patterns first, each resolved
// against `cwd` so that what it is compared with can be a whole path, and
// then the patterns to walk with. Answers what could not be compiled.
static const char *walk_build(Walk *w) {
  Mk k = {&w->a, NULL, 1};
  w->built = 1;
  w->root = ".";
  if (w->in_cwd && w->in_cwd_url) {
    // `toPathIfFileURL`, which throws node's own error for a URL that is not
    // a file's. Here rather than at the call, so the generator rejects with
    // it where node's does.
    TsString *path = ts_file_url_to_path(w->in_cwd);
    w->root = ar_str(&w->a, tsi_cstr(path));
    ts_str_drop(path);
  } else if (w->in_cwd) {
    w->root = ar_str(&w->a, tsi_cstr(w->in_cwd));
  }
  if (w->in_exclude) {
    size_t n = (size_t)w->in_exclude->len;
    w->excl = ar_alloc(&w->a, (n ? n : 1) * sizeof *w->excl);
    for (size_t i = 0; i < n && !k.err; i++) {
      TsString *one = ts_load_ptr(w->in_exclude->data + (int64_t)i * TS_PTR);
      w->excl[w->nexcl++] = mm_new(&k, &w->res, w_resolve(w, tsi_cstr(one)));
    }
  }
  k.nocase_literals = 0;
  size_t count = w->in_many ? (size_t)((TsArray *)w->in_pattern)->len : 1;
  for (size_t i = 0; i < count && !k.err; i++) {
    TsString *one = w->in_many
                        ? ts_load_ptr(((TsArray *)w->in_pattern)->data + (int64_t)i * TS_PTR)
                        : w->in_pattern;
    Mm *m = mm_new(&k, &w->res, tsi_cstr(one));
    for (size_t s = 0; s < m->nset && !k.err; s++) {
      const PatSet *set = &m->set[s];
      PatBase *b = ar_alloc(&w->a, sizeof *b);
      b->parts = set->parts;
      b->n = set->n;
      b->keyoff = ar_alloc(&w->a, (set->n + 1) * sizeof *b->keyoff);
      Sb key;
      sb_init(&key, &w->a);
      for (size_t j = 0; j < set->n; j++) {
        if (j) sb_ch(&key, '/');
        b->keyoff[j] = key.n;
        sb_puts(&key, set->glob.v[j]);
      }
      b->keyoff[set->n] = key.n;
      b->key = key.p;
      Pattern *p = ar_alloc(&w->a, sizeof *p);
      memset(p, 0, sizeof *p);
      p->b = b;
      iset_add(w, &p->indexes, 0);
      if (w->npatterns % 8 == 0) {
        Pattern **v = ar_alloc(&w->a, (w->npatterns + 8) * sizeof *v);
        if (w->npatterns) memcpy(v, w->patterns, w->npatterns * sizeof *v);
        w->patterns = v;
      }
      w->patterns[w->npatterns++] = p;
    }
  }
  return k.err;
}

typedef struct {
  Walk *w;
  const char *err;
} Build;

static void build_body(void *p) {
  Build *b = p;
  b->err = walk_build(b->w);
}

// Build the walk where the call is, for the two forms whose patterns node
// compiles before it answers. Whatever that throws, a `cwd` that is not a
// file's URL or a pattern that will not compile, leaves with the walk let go.
static void build_now(Walk *w) {
  Build b = {w, NULL};
  if (tsi_guarded(build_body, &b)) {
    walk_free(w);
    ts_throw(tsi_exc, tsi_exc_ops);
  }
  if (!b.err) return;
  char msg[512];
  snprintf(msg, sizeof msg, "%s", b.err);
  walk_free(w);
  tsi_throw_named("SyntaxError", msg);
}

// -------------------------------------------------------------- globSync

// `ArrayFrom(results, ...)`: every result in the order it was found, and
// under `withFileTypes` the entry at `cwd` joined with it, looked up again.
static TsArray *sync_results(Walk *w) {
  TsArray *out = ts_array_new(TS_PTR, 0, w->types ? &ts_elem_dirent : &ts_elem_str);
  for (size_t i = 0; i < w->order.n; i++) {
    const char *path = w->order.v[i];
    if (!w->types) {
      ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit(path));
      continue;
    }
    Ent *e = stat_sync(w, path[0] == '/' ? path : w_join(w, w->root, path));
    // Node's array holds `null` for an entry that went away during the walk,
    // which an array of `Dirent` here cannot.
    if (!e) continue;
    TsDirent *d = ent_obj(w, e);
    ts_dirent_dup(d);
    ts_store_ptr(ts_array_push_slot(out), d);
  }
  return out;
}

typedef struct {
  Walk *w;
  TsArray *out;
} SyncRun;

static void sync_body(void *p) {
  SyncRun *run = p;
  while (walk_run(run->w) != W_DONE) {}
  run->out = sync_results(run->w);
}

// Whether the walk returned or the program's `exclude` threw out of it.
static void sync_cleanup(void *p) { walk_free(((SyncRun *)p)->w); }

TsArray *ts_glob(void *pattern, TsString *cwd, TsArray *exclude, void *exclude_fn,
                 int64_t flags) {
  Walk *w = walk_new(M_SYNC, pattern, cwd, exclude, exclude_fn, flags);
  build_now(w);
  SyncRun run = {w, NULL};
  tsi_protected(sync_body, sync_cleanup, &run);
  return run.out;
}

// ------------------------------------------------- the asynchronous forms
//
// The walk on the loop thread and its reads on the pool, which is node's own
// split and the rule `pool.h` states: what the pool thread touches is a path
// and plain memory, and every entry is made from it back on the loop thread.
// Matching, the caches and the program's `exclude` never leave the loop.

typedef struct {
  TsWork w;
  Walk *walk;
  TsPromise *promise;
  int op;
  char *path;
  int exists, mode;
  TsDirEntry *names;
  size_t n;
  int *modes;
} GlobIo;

static void io_run(TsWork *work) {
  GlobIo *io = tsi_work_record(GlobIo, work);
  if (io->op == IO_LSTAT) {
    struct stat st;
    io->exists = lstat(io->path, &st) == 0;
    io->mode = io->exists ? (int)(st.st_mode & S_IFMT) : 0;
    return;
  }
  read_names(io->path, &io->names, &io->n, &io->modes);
}

static void io_done(TsWork *work) {
  GlobIo *io = tsi_work_record(GlobIo, work);
  Walk *w = io->walk;
  if (w->dead) {
    if (io->names) tsi_entries_free(io->names, io->n);
    free(io->modes);
  } else {
    w->io_exists = io->exists;
    w->io_mode = io->mode;
    w->io_names = io->names;
    w->io_n = io->n;
    w->io_modes = io->modes;
  }
  tsi_promise_settle_void(io->promise);
  ts_promise_drop(io->promise);
  free(io->path);
  free(io);
  if (--w->refs == 0) walk_free(w);
}

// Hand the read the walk stopped for to the pool, and leave the promise it
// will settle where the walk waits.
static void io_start(Walk *w) {
  GlobIo *io = calloc(1, sizeof *io);
  size_t n = strlen(w->io_path) + 1;
  char *path = io ? malloc(n) : NULL;
  if (!path) trap("out of memory starting a file operation");
  memcpy(path, w->io_path, n);
  io->walk = w;
  io->op = w->io_op;
  io->path = path;
  io->promise = tsi_promise_for_void();
  ts_promise_dup(io->promise);
  w->wait = io->promise;
  w->refs++;
  io->w.run = io_run;
  io->w.done = io_done;
  if (!tsi_loop_submit(&io->w)) {
    io_run(&io->w);
    io_done(&io->w);
  }
}

// Run the walk until it has to stop, as the body of whichever it is: a
// generator's step ends at a result, and either kind parks on a read or on
// the turn an `await` of nothing costs. `ts_await_ready` is asked first for
// the reason an emitted `await` asks it: a turn nothing else could have run
// in is not worth the trip through the scheduler.
static void drive(Walk *w) {
  // Resumed at a `yield` by `return()` or `throw(e)`, which a loop left early
  // and a consumer's error are: the walk stops where it stood rather than
  // finding a result nobody will read.
  if (w->mode == M_AGEN) {
    if (ts_agen_take_close()) return;
    if (ts_agen_throwing()) ts_agen_throw_pending();
  }
  if (!w->built) {
    const char *err = walk_build(w);
    if (err) tsi_throw_named("SyntaxError", err);
  }
  for (;;) {
    if (w->wait) {
      int32_t failed = 0;
      ts_await_value_or(w->wait, &failed);
      ts_promise_drop(w->wait);
      w->wait = NULL;
      if (failed) ts_throw(tsi_exc, tsi_exc_ops);
    }
    int why = walk_run(w);
    if (why == W_DONE) {
      if (w->mode == M_TASK) {
        uint64_t bits = 0;
        memcpy(&bits, &w->all, sizeof w->all);
        w->all = NULL;
        ts_task_resolve(bits);
      }
      return;
    }
    if (why == W_YIELD) {
      void *v = walk_value(w);
      if (!v) continue;
      uint64_t bits = 0;
      memcpy(&bits, &v, sizeof v);
      ts_agen_yield(bits);
      return;
    }
    if (why == W_TICK) {
      if (!w->tick) w->tick = ts_promise_resolved_owned(0, NULL);
      w->wait = w->tick;
      ts_promise_dup(w->wait);
    } else {
      io_start(w);
    }
    if (ts_await_ready(w->wait)) continue;
    ts_task_park(w->wait);
    return;
  }
}

static void drive_body(void *frame) { drive(frame); }

// Whatever the walk throws, which is the program's own `exclude` throwing or
// a pattern that would not compile, rejects the step or the promise.
static void walk_resume(void *frame) {
  if (tsi_guarded(drive_body, frame)) ts_task_reject_current();
}

// `fsPromises.glob`: an async generator over the walk.
void *ts_glob_iter(void *pattern, TsString *cwd, TsArray *exclude, void *exclude_fn,
                   int64_t flags) {
  Walk *w = walk_new(M_AGEN, pattern, cwd, exclude, exclude_fn, flags);
  return ts_agen_new(walk_resume, w, walk_release, w->types ? &ts_elem_dirent : &ts_elem_str);
}

// `fs.glob`'s promise, which is node's `Array.fromAsync` over the same walk
// and what the callback is a reaction to. The patterns are compiled before
// anything is spawned, so one that will not compile throws here.
TsPromise *ts_glob_all(void *pattern, TsString *cwd, TsArray *exclude, void *exclude_fn,
                       int64_t flags) {
  Walk *w = walk_new(M_TASK, pattern, cwd, exclude, exclude_fn, flags);
  build_now(w);
  w->all = ts_array_new(TS_PTR, 0, w->types ? &ts_elem_dirent : &ts_elem_str);
  return ts_spawn(walk_resume, w, walk_release, &ts_elem_array);
}
