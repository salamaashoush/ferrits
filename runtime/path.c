// `node:path`, the POSIX half.
//
// Every function here is node's own algorithm from `lib/path.js`, transcribed
// rather than reimplemented. That is deliberate: the answers are full of edge
// cases nobody would arrive at twice the same way, and the ones that bit the
// previous implementation were `join("/a", "b", "../c")` (concatenated rather
// than normalised), `resolve("a", "b")` (never reached the working directory)
// and `basename(p, ".txt")` (the suffix was declared and dropped).
//
// A path is bytes here and code units in node, which changes nothing: the
// only characters any of this compares against are `/` and `.`, and a
// multi-byte UTF-8 sequence contains no ASCII byte. Slicing at an index found
// by scanning for one of the two therefore lands on a character boundary.
#include "collections.h"
#include "path.h"
#include "rt.h"
#include "text.h"

#include <stdio.h>
#include <string.h>
#include <unistd.h>

// A path is built in a buffer on the stack and allocated once, at the end.
//
// This used to build every intermediate through the bump allocator: `join`
// alone was an array for its segments, a string for the concatenation, and a
// string for the normalised answer, which is three allocations and two UTF-16
// scans for a result that is at most a few hundred bytes. Measured on
// `benchmarks/micro/nodepath.ts` that was 264 ms against node's 150 and bun's
// 74, and three quarters of it was system time: the allocator was asking the
// kernel for memory in the middle of a loop that never keeps anything.
//
// So everything below works on `(bytes, length)` pairs in a fixed buffer and
// the only allocation is the answer. A path longer than this is a path no
// filesystem here will take. `path.h` is where the size is written down.

typedef struct {
  char *p;
  size_t n;
  size_t cap;
} Out;

static void out_start(Out *o, char *storage, size_t cap) {
  o->p = storage;
  o->n = 0;
  o->cap = cap;
  o->p[0] = 0;
}

static void out_add(Out *o, const char *s, size_t n) {
  if (o->n + n >= o->cap) trap("path too long");
  memcpy(o->p + o->n, s, n);
  o->n += n;
  o->p[o->n] = 0;
}

static void out_ch(Out *o, char c) { out_add(o, &c, 1); }

// The last `/` in the first `n` bytes, or NULL. `memrchr` is glibc's and this
// runs on Darwin too.
static const char *last_sep(const char *p, size_t n) {
  while (n--) {
    if (p[n] == '/') return p + n;
  }
  return NULL;
}

// The answer, allocated once. A path is bytes and almost always ASCII, so the
// UTF-16 length is the byte length unless something outside it says otherwise;
// `tsi_str_alloc` is what answers that, and it is one pass over a short string.
static TsString *out_str_bytes(const char *p, size_t n, int ascii) {
  if (n < TS_NUM_BUF) {
    char *b;
    TsString *s = tsi_str_inline(&b);
    memcpy(b, p, n);
    b[n] = 0;
    s->len = (int64_t)n;
    if (ascii) {
      s->u16len = (int64_t)n;
    } else {
      int64_t u16 = 0;
      for (size_t i = 0; i < n; ) {
        unsigned char c = (unsigned char)b[i];
        if (c < 0x80) { i++; u16++; }
        else if (c < 0xE0) { i += 2; u16++; }
        else if (c < 0xF0) { i += 3; u16++; }
        else { i += 4; u16 += 2; }
      }
      s->u16len = u16;
    }
    s->hash = 0;
    return s;
  }
  char *b = bump(n + 1);
  memcpy(b, p, n);
  b[n] = 0;
  if (ascii) return tsi_str_known(b, (int64_t)n, (int64_t)n);
  return tsi_str_alloc(b, (int64_t)n);
}

static TsString *out_str(const Out *o) {
  return out_str_bytes(o->p, o->n, 0);
}

// The short answers, made once. `dirname` of a bare name is `.` on every call,
// and allocating two bytes for it each time is two bytes and a scan that the
// benchmark spends more on than on the scan that found the answer.
static TsString *fixed(TsString **slot, const char *text) {
  if (!*slot) {
    *slot = ts_str_new_lit(text);
    (*slot)->rc = TS_RC_PERSISTENT;
  }
  return *slot;
}

#define FIXED(name, text)                     \
  static TsString *name(void) {               \
    static TsString *slot = NULL;             \
    return fixed(&slot, (text));              \
  }

FIXED(str_empty, "")
FIXED(str_dot, ".")
FIXED(str_dotslash, "./")
FIXED(str_slash, "/")
FIXED(str_slash2, "//")

// node's `normalizeString`: the whole of what `.` and `..` mean in a path.
//
// `allow_above_root` is what separates `normalize("../a")`, which keeps the
// `..` because there is no root to rise above, from `resolve("/", "../a")`,
// which drops it.
static void normalize_into(Out *o, const char *path, size_t len, int allow_above_root) {
  int64_t last_slash = -1;
  int dots = 0;
  int64_t last_segment_len = 0;
  char prev = 0;
  for (int64_t i = 0; i <= (int64_t)len; i++) {
    char code;
    if (i < (int64_t)len) {
      code = path[i];
    } else if (prev == '/') {
      break;
    } else {
      code = '/';
    }
    prev = code;

    if (code != '/') {
      // The common byte, first: a path is mostly names, and `dots` only moves
      // while a segment is nothing but dots.
      if (code == '.' && dots != -1) dots++;
      else dots = -1;
      continue;
    }
    if (last_slash == i - 1 || dots == 1) {
      // An empty segment or a `.`, both of which mean nothing.
    } else if (dots == 2) {
      int trailing_dotdot = o->n >= 2 && last_segment_len == 2 &&
                            o->p[o->n - 1] == '.' && o->p[o->n - 2] == '.';
      if (!trailing_dotdot) {
        if (o->n > 2) {
          const char *slash = last_sep(o->p, o->n);
          if (!slash) {
            o->n = 0;
            last_segment_len = 0;
          } else {
            o->n = (size_t)(slash - o->p);
            const char *before = last_sep(o->p, o->n);
            last_segment_len =
                before ? (int64_t)(o->n - 1 - (size_t)(before - o->p)) : (int64_t)o->n;
          }
          o->p[o->n] = 0;
          last_slash = i;
          dots = 0;
          continue;
        }
        if (o->n != 0) {
          o->n = 0;
          o->p[0] = 0;
          last_segment_len = 0;
          last_slash = i;
          dots = 0;
          continue;
        }
      }
      if (allow_above_root) {
        if (o->n > 0) out_ch(o, '/');
        out_add(o, "..", 2);
        last_segment_len = 2;
      }
    } else {
      if (o->n > 0) out_ch(o, '/');
      out_add(o, path + last_slash + 1, (size_t)(i - last_slash - 1));
      last_segment_len = i - last_slash - 1;
    }
    last_slash = i;
    dots = 0;
  }
}

// `normalize` over bytes, which is what every caller here actually wants:
// `join` normalises what it concatenated and `resolve` normalises what it
// walked, and neither needs a string in between.
static TsString *normalize_bytes(const char *s, size_t len) {
  if (len == 0) return str_dot();
  int absolute = s[0] == '/';
  int trailing = s[len - 1] == '/';
  char storage[TS_PATH_MAX];
  Out o;
  // One byte kept back for the leading `/` written below, so the answer is
  // built in place rather than copied into a second buffer.
  out_start(&o, storage + 1, sizeof storage - 1);
  normalize_into(&o, s, len, !absolute);
  if (o.n == 0) {
    if (absolute) return str_slash();
    return trailing ? str_dotslash() : str_dot();
  }
  if (trailing) out_ch(&o, '/');
  if (!absolute) return out_str(&o);
  storage[0] = '/';
  Out full = { storage, o.n + 1, sizeof storage };
  return out_str(&full);
}

// The same answer as bytes in a buffer the caller owns, which holds
// `TS_PATH_MAX`. A walk joins a path for every name it reads and keeps almost
// none of them, so a string each would be the allocation this file was
// rewritten to stop making.
static size_t normalize_to(char *out, const char *s, size_t len) {
  if (len == 0) {
    memcpy(out, ".", 2);
    return 1;
  }
  int absolute = s[0] == '/';
  int trailing = s[len - 1] == '/';
  Out o;
  out_start(&o, out + 1, TS_PATH_MAX - 1);
  normalize_into(&o, s, len, !absolute);
  if (o.n == 0) {
    const char *whole = absolute ? "/" : trailing ? "./" : ".";
    size_t n = strlen(whole);
    memcpy(out, whole, n + 1);
    return n;
  }
  if (trailing) out_ch(&o, '/');
  if (absolute) {
    out[0] = '/';
    return o.n + 1;
  }
  memmove(out, out + 1, o.n + 1);
  return o.n;
}

static int path_is_clean(const char *s, size_t len) {
  if (len == 0) return 0;
  size_t i = (s[0] == '/') ? 1 : 0;
  if (i == len) return 1;
  while (i < len) {
    if (s[i] == '/') return 0; // empty segment (`//`)
    size_t start = i;
    while (i < len && s[i] != '/') i++;
    size_t seg_len = i - start;
    if (seg_len == 1 && s[start] == '.') return 0;
    if (seg_len == 2 && s[start] == '.' && s[start + 1] == '.') return 0;
    if (i < len) i++; // consume single '/'
  }
  return 1;
}

TsString *ts_path_normalize(TsString *p) {
  const char *s = ts_str_flatten(p);
  if (path_is_clean(s, (size_t)p->len)) {
    ts_str_dup(p);
    return p;
  }
  return normalize_bytes(s, (size_t)p->len);
}

// The segments of a `join` or a `resolve`, as bytes. Two shapes reach here: a
// call whose arity the compiler knew, which passes its arguments directly, and
// one that did not, which passes an array.
typedef struct {
  const char *at[8];
  size_t len[8];
  int n;
} Segs;

static void segs_add(Segs *g, TsString *s) {
  if (!s || s->len == 0 || g->n == 8) return;
  g->at[g->n] = ts_str_flatten(s);
  g->len[g->n] = (size_t)s->len;
  g->n++;
}

static Segs segs_of(TsString *a, TsString *b, TsString *c) {
  Segs g = {{0}, {0}, 0};
  segs_add(&g, a);
  segs_add(&g, b);
  segs_add(&g, c);
  return g;
}

static Segs segs_of_array(TsArray *parts) {
  Segs g = {{0}, {0}, 0};
  int64_t n = parts ? parts->len : 0;
  for (int64_t i = 0; i < n; i++) segs_add(&g, ts_load_ptr(parts->data + i * TS_PTR));
  return g;
}

// `join(...)`: the segments with one separator between them, normalised.
// Empty segments are skipped, and a call with nothing left answers `.`.
static TsString *join_segs(const Segs *g) {
  if (g->n == 0) return str_dot();
  char storage[TS_PATH_MAX];
  Out o;
  out_start(&o, storage, sizeof storage);
  for (int i = 0; i < g->n; i++) {
    if (o.n) out_ch(&o, '/');
    out_add(&o, g->at[i], g->len[i]);
  }
  return normalize_bytes(o.p, o.n);
}

// `resolve(...)`: right to left until something absolute is reached, and the
// working directory behind the last of them. What makes this not `join` is
// that a later absolute segment discards everything before it.
//
// Answers the length, and through `off` where in `norm` the path starts;
// `norm` holds `TS_PATH_MAX`. Zero is a relative path with nothing left of
// it, which is `.`.
static size_t resolve_raw(char *norm, const Segs *g, size_t *off) {
  char storage[TS_PATH_MAX];
  Out o;
  out_start(&o, storage, sizeof storage);
  int absolute = 0;
  char cwd[TS_PATH_MAX];
  for (int i = g->n - 1; i >= -1 && !absolute; i--) {
    const char *seg;
    size_t len;
    if (i >= 0) {
      seg = g->at[i];
      len = g->len[i];
    } else {
      // Only reached when nothing written was absolute, which is what makes
      // the working directory a cost a rooted call never pays.
      if (!getcwd(cwd, sizeof cwd)) continue;
      seg = cwd;
      len = strlen(cwd);
      if (len == 0) continue;
    }
    // Prepending, which is what walking right to left means.
    if (o.n + len + 1 >= o.cap) trap("path too long");
    memmove(o.p + len + 1, o.p, o.n + 1);
    memcpy(o.p, seg, len);
    o.p[len] = '/';
    o.n += len + 1;
    o.p[o.n] = 0;
    absolute = seg[0] == '/';
  }
  Out out;
  out_start(&out, norm + 1, TS_PATH_MAX - 1);
  normalize_into(&out, o.p, o.n, !absolute);
  if (!absolute) {
    *off = 1;
    return out.n;
  }
  norm[0] = '/';
  *off = 0;
  return out.n + 1;
}

static TsString *resolve_segs(const Segs *g) {
  char norm[TS_PATH_MAX];
  size_t off;
  size_t n = resolve_raw(norm, g, &off);
  if (!n) return str_dot();
  Out whole = { norm + off, n, sizeof norm - off };
  return out_str(&whole);
}

// `join(a, b)` and `resolve(a, b)` as bytes in the caller's buffer, for the
// runtime's own walks. An empty segment is skipped, as it is for a program.
size_t tsi_path_join2(char *out, const char *a, size_t an, const char *b, size_t bn) {
  char storage[TS_PATH_MAX];
  Out o;
  out_start(&o, storage, sizeof storage);
  if (an) out_add(&o, a, an);
  if (bn) {
    if (o.n) out_ch(&o, '/');
    out_add(&o, b, bn);
  }
  if (!o.n) {
    memcpy(out, ".", 2);
    return 1;
  }
  return normalize_to(out, o.p, o.n);
}

size_t tsi_path_resolve2(char *out, const char *a, size_t an, const char *b, size_t bn) {
  Segs g = {{0}, {0}, 0};
  if (an) {
    g.at[g.n] = a;
    g.len[g.n++] = an;
  }
  if (bn) {
    g.at[g.n] = b;
    g.len[g.n++] = bn;
  }
  char norm[TS_PATH_MAX];
  size_t off;
  size_t n = resolve_raw(norm, &g, &off);
  if (!n) {
    memcpy(out, ".", 2);
    return 1;
  }
  memcpy(out, norm + off, n);
  out[n] = 0;
  return n;
}

// The four entry points the compiler picks between. A call whose arity it knew
// passes its segments directly; anything else packs them into an array, which
// is an allocation the first three do not make.
TsString *ts_path_join1(TsString *a) {
  Segs g = segs_of(a, NULL, NULL);
  return join_segs(&g);
}

TsString *ts_path_join2(TsString *a, TsString *b) {
  Segs g = segs_of(a, b, NULL);
  return join_segs(&g);
}

TsString *ts_path_join3(TsString *a, TsString *b, TsString *c) {
  Segs g = segs_of(a, b, c);
  return join_segs(&g);
}

TsString *ts_path_join(TsArray *parts) {
  Segs g = segs_of_array(parts);
  return join_segs(&g);
}

TsString *ts_path_resolve1(TsString *a) {
  Segs g = segs_of(a, NULL, NULL);
  return resolve_segs(&g);
}

TsString *ts_path_resolve2(TsString *a, TsString *b) {
  Segs g = segs_of(a, b, NULL);
  return resolve_segs(&g);
}

TsString *ts_path_resolve3(TsString *a, TsString *b, TsString *c) {
  Segs g = segs_of(a, b, c);
  return resolve_segs(&g);
}

TsString *ts_path_resolve(TsArray *parts) {
  Segs g = segs_of_array(parts);
  return resolve_segs(&g);
}

// Where the last component is, trailing separators left out. Answers zero for
// a path that has none.
static int base_span(const char *s, int64_t len, int64_t *start, int64_t *end) {
  int matched_slash = 1;
  *start = 0;
  *end = -1;
  for (int64_t i = len - 1; i >= 0; i--) {
    if (s[i] == '/') {
      if (!matched_slash) {
        *start = i + 1;
        break;
      }
    } else if (*end == -1) {
      matched_slash = 0;
      *end = i + 1;
    }
  }
  return *end != -1;
}

TsString *ts_path_basename(TsString *p, TsString *suffix) {
  const char *s = ts_str_flatten(p);
  int64_t len = p->len;
  int64_t start = 0, end = -1;
  int matched_slash = 1;

  if (suffix && suffix->len > 0 && suffix->len <= len) {
    const char *sfx = ts_str_flatten(suffix);
    if (suffix->len == len && !memcmp(s, sfx, (size_t)len)) return str_empty();
    int64_t ext = suffix->len - 1;
    int64_t first_non_slash_end = -1;
    for (int64_t i = len - 1; i >= 0; i--) {
      char code = s[i];
      if (code == '/') {
        if (!matched_slash) {
          start = i + 1;
          break;
        }
      } else {
        if (first_non_slash_end == -1) {
          matched_slash = 0;
          first_non_slash_end = i + 1;
        }
        if (ext >= 0) {
          if (code == sfx[ext]) {
            if (--ext == -1) end = i;
          } else {
            ext = -1;
            end = first_non_slash_end;
          }
        }
      }
    }
    if (start == end) end = first_non_slash_end;
    else if (end == -1) end = len;
    return tsi_str_sub(p, start, end);
  }

  if (!base_span(s, len, &start, &end)) return str_empty();
  return tsi_str_sub(p, start, end);
}

const char *tsi_path_basename(const char *s, size_t len, size_t *n) {
  int64_t start = 0, end = -1;
  if (!base_span(s, (int64_t)len, &start, &end)) {
    *n = 0;
    return "";
  }
  *n = (size_t)(end - start);
  return s + start;
}

// How much of the path its directory is, or one of the three answers that
// are not a prefix of it.
enum { DIR_DOT = -1, DIR_ROOT = -2, DIR_ROOT2 = -3 };

static int64_t dir_span(const char *s, int64_t len) {
  if (len == 0) return DIR_DOT;
  int has_root = s[0] == '/';
  int64_t end = -1;
  int matched_slash = 1;
  for (int64_t i = len - 1; i >= 1; i--) {
    if (s[i] == '/') {
      if (!matched_slash) {
        end = i;
        break;
      }
    } else {
      matched_slash = 0;
    }
  }
  if (end == -1) return has_root ? DIR_ROOT : DIR_DOT;
  if (has_root && end == 1) return DIR_ROOT2;
  return end;
}

TsString *ts_path_dirname(TsString *p) {
  int64_t end = dir_span(ts_str_flatten(p), p->len);
  if (end == DIR_DOT) return str_dot();
  if (end == DIR_ROOT) return str_slash();
  if (end == DIR_ROOT2) return str_slash2();
  return tsi_str_sub(p, 0, end);
}

const char *tsi_path_dirname(const char *s, size_t len, size_t *n) {
  int64_t end = dir_span(s, (int64_t)len);
  const char *whole = end == DIR_DOT ? "." : end == DIR_ROOT ? "/" : end == DIR_ROOT2 ? "//" : NULL;
  if (whole) {
    *n = strlen(whole);
    return whole;
  }
  *n = (size_t)end;
  return s;
}

// Where the extension starts and where the name ends, which `extname` and
// `parse` both need and which is the fiddly half of each: a leading dot is not
// an extension, and a component that is exactly `..` has none.
typedef struct {
  int64_t start_dot;
  int64_t start_part;
  int64_t end;
} ExtScan;

// `from` is where the scan stops, not where `start_part` begins: node's own
// version initialises `startPart` to zero whether the path is absolute or not,
// and `parse("/..")` depends on it. Starting it at `from` made `parse("/")`
// answer an empty `dir` where node answers `/`.
static ExtScan ext_scan(const char *s, int64_t len, int64_t from) {
  ExtScan r = {-1, 0, -1};
  int matched_slash = 1;
  int pre_dot = 0;
  for (int64_t i = len - 1; i >= from; i--) {
    char code = s[i];
    if (code == '/') {
      if (!matched_slash) {
        r.start_part = i + 1;
        break;
      }
      continue;
    }
    if (r.end == -1) {
      matched_slash = 0;
      r.end = i + 1;
    }
    if (code == '.') {
      if (r.start_dot == -1) r.start_dot = i;
      else if (pre_dot != 1) pre_dot = 1;
    } else if (r.start_dot != -1) {
      pre_dot = -1;
    }
  }
  int no_ext = r.start_dot == -1 || r.end == -1 || pre_dot == 0 ||
               (pre_dot == 1 && r.start_dot == r.end - 1 &&
                r.start_dot == r.start_part + 1);
  if (no_ext) r.start_dot = -1;
  return r;
}

TsString *ts_path_extname(TsString *p) {
  const char *s = ts_str_flatten(p);
  ExtScan e = ext_scan(s, p->len, 0);
  if (e.start_dot == -1) return str_empty();
  return tsi_str_sub(p, e.start_dot, e.end);
}

int32_t ts_path_is_absolute(TsString *p) {
  return p->len > 0 && ts_str_flatten(p)[0] == '/';
}

// `relative(from, to)`: how many levels to rise and what to descend into.
//
// Both sides are resolved first, which used to mean building a one-element
// array twice per call; the segment form takes the bytes straight.
static TsString *relative_bytes(const char *f, int64_t flen, const char *t, int64_t tlen, int ascii);

TsString *ts_path_relative(TsString *from_s, TsString *to_s) {
  const char *fs = ts_str_flatten(from_s);
  const char *ts = ts_str_flatten(to_s);
  if (from_s->len == to_s->len && !memcmp(fs, ts, (size_t)from_s->len))
    return str_empty();
  const int ascii = (from_s->len == from_s->u16len && to_s->len == to_s->u16len);
  if (fs[0] == '/' && ts[0] == '/' && path_is_clean(fs, (size_t)from_s->len) && path_is_clean(ts, (size_t)to_s->len)) {
    int64_t fl = from_s->len;
    int64_t tl = to_s->len;
    if (fl > 1 && fs[fl - 1] == '/') fl--;
    if (tl > 1 && ts[tl - 1] == '/') tl--;
    return relative_bytes(fs, fl, ts, tl, ascii);
  }
  char from_buf[TS_PATH_MAX];
  size_t from_off = 0;
  Segs one = segs_of(from_s, NULL, NULL);
  size_t fn = resolve_raw(from_buf, &one, &from_off);
  char to_buf[TS_PATH_MAX];
  size_t to_off = 0;
  Segs two = segs_of(to_s, NULL, NULL);
  size_t tn = resolve_raw(to_buf, &two, &to_off);
  const char *fp = fn ? from_buf + from_off : ".";
  const char *tp = tn ? to_buf + to_off : ".";
  return relative_bytes(fp, fn ? (int64_t)fn : 1, tp, tn ? (int64_t)tn : 1, 0);
}

static TsString *relative_bytes(const char *f, int64_t flen, const char *t, int64_t tlen, int ascii) {
  if (flen == tlen && !memcmp(f, t, (size_t)flen)) return str_empty();

  int64_t from_end = flen;
  int64_t from_len = from_end - 1;
  int64_t to_len = tlen - 1;
  int64_t length = from_len < to_len ? from_len : to_len;
  int64_t last_common = -1;
  int64_t i = 0;
  for (; i < length; i++) {
    char c = f[1 + i];
    if (c != t[1 + i]) break;
    if (c == '/') last_common = i;
  }
  if (i == length) {
    if (to_len > length) {
      if (t[1 + i] == '/') return out_str_bytes(t + 1 + i + 1, (size_t)(tlen - (1 + i + 1)), ascii);
      if (i == 0) return out_str_bytes(t + 1 + i, (size_t)(tlen - (1 + i)), ascii);
    } else if (from_len > length) {
      if (f[1 + i] == '/') last_common = i;
      else if (i == 0) last_common = 0;
    }
  }

  char storage[TS_PATH_MAX];
  Out o;
  out_start(&o, storage, sizeof storage);
  for (i = 1 + last_common + 1; i <= from_end; i++) {
    if (i == from_end || f[i] == '/') {
      if (o.n == 0) out_add(&o, "..", 2);
      else out_add(&o, "/..", 3);
    }
  }
  out_add(&o, t + 1 + last_common, (size_t)(tlen - (1 + last_common)));
  return out_str_bytes(o.p, o.n, ascii);
}

// ------------------------------------------------------------------- records

// Alphabetical, which is the layout order and not node's enumeration order.
// `crates/ferrits/src/api/record.rs` carries the other one.
typedef struct {
  TsString *base;
  TsString *dir;
  TsString *ext;
  TsString *name;
  TsString *root;
} TsRecParsedPath;

TsRecParsedPath *ts_path_parse(TsString *p, const TsElemOps *ops) {
  (void)ops;
  TsRecParsedPath *r = ts_alloc((int64_t)sizeof *r);
  r->root = NULL;
  r->dir = NULL;
  r->base = NULL;
  r->ext = NULL;
  r->name = NULL;
  int64_t len = p->len;
  const char *s = ts_str_flatten(p);
  if (len > 0) {
    int absolute = s[0] == '/';
    int64_t from = absolute ? 1 : 0;
    if (absolute) r->root = str_slash();
    ExtScan e = ext_scan(s, len, from);
    if (e.end != -1) {
      int64_t start = (e.start_part == 0 && absolute) ? 1 : e.start_part;
      if (e.start_dot == -1) {
        r->base = tsi_str_sub(p, start, e.end);
        r->name = tsi_str_sub(p, start, e.end);
      } else {
        r->name = tsi_str_sub(p, start, e.start_dot);
        r->base = tsi_str_sub(p, start, e.end);
        r->ext = tsi_str_sub(p, e.start_dot, e.end);
      }
    }
    if (e.start_part > 0) r->dir = tsi_str_sub(p, 0, e.start_part - 1);
    else if (absolute) r->dir = str_slash();
  }
  // Each absent member is the shared empty string, which is persistent: the
  // shape's release gives every field back and a persistent one ignores it,
  // so five references to one cost nothing and allocate nothing.
  TsString **fields[5] = {&r->root, &r->dir, &r->base, &r->ext, &r->name};
  for (int i = 0; i < 5; i++)
    if (!*fields[i]) *fields[i] = str_empty();
  return r;
}

// `format({ dir, root, base, name, ext })`. A missing member is the null
// pointer, which is what an absent optional property is here.
TsString *ts_path_format(TsString *dir, TsString *root, TsString *base,
                         TsString *name, TsString *ext) {
  TsString *d = (dir && dir->len) ? dir : root;
  char storage[TS_PATH_MAX];
  Out o;
  out_start(&o, storage, sizeof storage);
  if (d && d->len) {
    out_add(&o, ts_str_flatten(d), (size_t)d->len);
    // `dir === root` writes no separator, which is what keeps `/` + `a` from
    // being `//a`.
    int is_root = root && root->len == d->len &&
                  !memcmp(ts_str_flatten(root), ts_str_flatten(d), (size_t)d->len);
    if (!is_root) out_ch(&o, '/');
  }
  if (base && base->len) {
    out_add(&o, ts_str_flatten(base), (size_t)base->len);
    return out_str(&o);
  }
  if (name && name->len) out_add(&o, ts_str_flatten(name), (size_t)name->len);
  if (ext && ext->len) {
    const char *x = ts_str_flatten(ext);
    if (x[0] != '.') out_ch(&o, '.');
    out_add(&o, x, (size_t)ext->len);
  }
  return out_str(&o);
}
