// Strings: the flat, view and rope representations, and every method the
// subset exposes on one.
#include "rt.h"
#include "collections.h"
#include "except.h"
#include "fds.h"
#include "fs.h"
#include "text.h"

#include <ctype.h>
#include <locale.h>
#include <wchar.h>
#include <wctype.h>

// ---------------------------------------------------------------- strings

#define TS_STR_INLINE_BLOCK (sizeof(TsString) + TS_NUM_BUF)
static_assert(TS_NUM_BUF >= 32, "an inline block has to hold the longest number");

TsString *tsi_str_alloc(char *data, int64_t len) {
  TsString *s = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
  s->pad_ = 0;
  s->rc = 1;
  s->kind = TS_STR_FLAT;
  s->len = len;
  s->data = data;
  s->left = NULL;
  s->right = NULL;
  s->u16len = u16_len_of(data, len);
  s->hash = 0;
  return s;
}

// How much room a growable buffer has, from the eight bytes in front of it.
// A load through a `char *` the compiler cannot prove aligned is what `memcpy`
// is for here, exactly as `ts_load_ptr` does it for a pointer.
static inline int64_t tsi_build_cap(const char *data) {
  int64_t c;
  memcpy(&c, data - 8, sizeof c);
  return c;
}

// A flat string over a buffer whose UTF-16 length the caller already worked
// out. `tsi_str_alloc` scans the bytes for it, and at nearly every call site
// here the answer is arithmetic on the inputs: changing the case of ASCII
// leaves it ASCII, a repetition multiplies, and a replacement adds up what it
// put in and takes away what it took out.
/// A string over a buffer that may be bigger than what was written into it.
///
/// A decoder allocates the worst case, an escape being up to four bytes for
/// one input byte, and fills less of it. A flat string frees its buffer by its
/// length, so a block bigger than that goes back to the wrong size class and
/// the difference is lost for the rest of the run: `tests/leaks/node_buffer.ts`
/// measured sixteen bytes a turn. Where the block really is a different class,
/// this copies into an exact one and hands the original back whole.
TsString *tsi_str_from_buf(char *buf, size_t cap, int64_t len, int64_t u16len) {
  size_t want = (size_t)len + 1;
  if (TS_ROUND(cap) != TS_ROUND(want)) {
    char *exact = tsi_bump_k(want, TS_K_STR_DATA);
    memcpy(exact, buf, want);
    tsi_bump_free(buf, cap);
    buf = exact;
  }
  return tsi_str_known(buf, len, u16len);
}

int64_t tsi_wtf8_canon(char *d, int64_t n) {
  int64_t r = 0, w = 0;
  for (;;) {
    const char *hit = r < n ? memchr(d + r, 0xED, (size_t)(n - r)) : NULL;
    const int64_t at = hit ? hit - d : n;
    if (w != r) memmove(d + w, d + r, (size_t)(at - r));
    w += at - r;
    r = at;
    if (!hit) return w;
    if (n - r >= 6 && tsi_wtf8_high(d + r) && tsi_wtf8_low(d + r + 3)) {
      tsi_wtf8_pair(d + w, d + r, d + r + 3);
      w += 4;
      r += 6;
    } else {
      d[w++] = d[r++];
    }
  }
}

TsString *tsi_str_known(char *data, int64_t len, int64_t u16len) {
  TsString *s = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
  s->pad_ = 0;
  s->rc = 1;
  s->kind = TS_STR_FLAT;
  s->len = len;
  s->data = data;
  s->left = NULL;
  s->right = NULL;
  s->u16len = u16len;
  s->hash = 0;
  return s;
}

// A string whose bytes live in the block that holds it, filled by the caller.
//
// The size is fixed rather than derived from the length, which is what lets
// `ts_str_drop` hand the block back knowing only the kind, and what lets a
// caller write into it before it knows how much it is about to write.
TsString *tsi_str_inline(char **bytes) {
  TsString *s = tsi_bump_k(TS_STR_INLINE_BLOCK, TS_K_STR_HDR);
  s->pad_ = 0;
  s->rc = 1;
  s->kind = TS_STR_INLINE;
  s->left = NULL;
  s->right = NULL;
  *bytes = (char *)(s + 1);
  s->data = *bytes;
  return s;
}

// The bytes are adopted rather than copied: the caller mallocs, this owns, and
// the release frees. `--stats` is told about the block here so that `live=`
// still answers for a string whose buffer the bump allocator never saw.
TsString *tsi_str_own(char *data, int64_t len, int64_t u16len) {
  TsString *s = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
  s->pad_ = 0;
  s->rc = 1;
  s->kind = TS_STR_OWNED;
  s->len = len;
  s->data = data;
  s->left = NULL;
  s->right = NULL;
  s->u16len = u16len;
  s->hash = 0;
  tsi_stat_req_k((size_t)len + 1, TS_K_STR_DATA);
  tsi_stat_reserve((size_t)len + 1);
  return s;
}

// ------------------------------------------------------------ UTF-8 decode
//
// Reading a file with an encoding is a decode, and bytes that are not valid
// UTF-8 do not simply pass through: node replaces each maximal invalid subpart
// with U+FFFD, so `c0 af` becomes two replacements, `e4 b8` at the end of a
// file becomes one, and a lone `ed a0 80` becomes three. Passing the bytes
// through unchanged answered a different string and a different `.length`.
//
// The ranges are the ones that make a sequence valid rather than merely
// well-shaped: `C0` and `C1` are overlong and never leads, `E0` needs a second
// byte of `A0..BF`, `ED` needs `80..9F` so no surrogate can be spelled, `F0`
// needs `90..BF` and `F4` needs `80..8F` so nothing above U+10FFFF can be.
//
// How much of a broken sequence is consumed is what decides how many
// replacements come out, and it is the lead plus whatever continuations
// matched: `c3 62` consumes one byte, so the `62` survives.
size_t tsi_utf8_step(const unsigned char *d, size_t n, int *ok, int *units,
                     int *incomplete) {
  unsigned char c = d[0];
  *ok = 1;
  *units = 1;
  if (incomplete) *incomplete = 0;
  if (c < 0x80) return 1;
  unsigned char lo;
  unsigned char hi;
  size_t need;
  if (c >= 0xC2 && c <= 0xDF) {
    need = 1, lo = 0x80, hi = 0xBF;
  } else if (c == 0xE0) {
    need = 2, lo = 0xA0, hi = 0xBF;
  } else if (c >= 0xE1 && c <= 0xEC) {
    need = 2, lo = 0x80, hi = 0xBF;
  } else if (c == 0xED) {
    need = 2, lo = 0x80, hi = 0x9F;
  } else if (c >= 0xEE && c <= 0xEF) {
    need = 2, lo = 0x80, hi = 0xBF;
  } else if (c == 0xF0) {
    need = 3, lo = 0x90, hi = 0xBF, *units = 2;
  } else if (c >= 0xF1 && c <= 0xF3) {
    need = 3, lo = 0x80, hi = 0xBF, *units = 2;
  } else if (c == 0xF4) {
    need = 3, lo = 0x80, hi = 0x8F, *units = 2;
  } else {
    // A stray continuation byte, an overlong lead, or one above U+10FFFF.
    *ok = 0;
    return 1;
  }
  size_t got = 1;
  for (size_t i = 0; i < need; i++) {
    if (got >= n) {
      // Every byte so far was in range and the buffer ran out, which is a
      // different answer from a byte that could never have followed: a
      // streaming decoder holds this back for the next chunk and a
      // non-streaming one replaces it.
      *ok = 0;
      *units = 1;
      if (incomplete) *incomplete = 1;
      return got;
    }
    if (d[got] < lo || d[got] > hi) {
      *ok = 0;
      *units = 1;
      return got;
    }
    got++;
    lo = 0x80;
    hi = 0xBF;
  }
  return got;
}

// The three callers below predate the distinction and do not need it.
static inline size_t utf8_step(const unsigned char *d, size_t n, int *ok,
                               int *units) {
  return tsi_utf8_step(d, n, ok, units, NULL);
}

int64_t tsi_utf8_measure(const char *data, size_t n) {
  const unsigned char *d = (const unsigned char *)data;
  int64_t u = 0;
  size_t i = 0;
  while (i < n) {
    // The same wide ASCII scan `u16_len_of` uses, and for the same reason:
    // almost every file is ASCII and needs no decoding at all.
    while (n - i >= 32) {
      uint64_t a, b, c, e;
      memcpy(&a, data + i, 8);
      memcpy(&b, data + i + 8, 8);
      memcpy(&c, data + i + 16, 8);
      memcpy(&e, data + i + 24, 8);
      if ((a | b | c | e) & 0x8080808080808080ULL) break;
      i += 32;
      u += 32;
    }
    while (n - i >= 8) {
      uint64_t w;
      memcpy(&w, data + i, 8);
      if (w & 0x8080808080808080ULL) break;
      i += 8;
      u += 8;
    }
    if (i >= n) break;
    if (d[i] < 0x80) {
      i++;
      u++;
      continue;
    }
    int ok;
    int units;
    size_t adv = utf8_step(d + i, n - i, &ok, &units);
    if (!ok) return -1;
    i += adv;
    u += units;
  }
  return u;
}

char *tsi_utf8_repair(const char *data, size_t n, size_t *out_n, int64_t *u16) {
  const unsigned char *d = (const unsigned char *)data;
  // Counted first and built second, so the result is allocated at exactly its
  // size. Only bytes that are already known to be broken reach here, so the
  // second pass costs nothing that matters.
  size_t need = 0;
  int64_t u = 0;
  for (size_t i = 0; i < n;) {
    int ok;
    int units;
    size_t adv = utf8_step(d + i, n - i, &ok, &units);
    need += ok ? adv : 3;
    u += units;
    i += adv;
  }
  char *out = tsi_big_alloc(need + 1);
  if (!out) return NULL;
  size_t o = 0;
  for (size_t i = 0; i < n;) {
    int ok;
    int units;
    size_t adv = utf8_step(d + i, n - i, &ok, &units);
    (void)units;
    if (ok) {
      memcpy(out + o, d + i, adv);
      o += adv;
    } else {
      out[o] = (char)0xEF;
      out[o + 1] = (char)0xBF;
      out[o + 2] = (char)0xBD;
      o += 3;
    }
    i += adv;
  }
  out[o] = 0;
  *out_n = o;
  *u16 = u;
  return out;
}

// Where the last scan of a string's bytes stopped, at a code point's start:
// its UTF-16 index and its byte offset. Indexing a string that is not ASCII
// walks its bytes, so a loop over one in order walked it once per index and
// took quadratic time; picking up from here walks it once in all.
//
// Only a string this thread owns or a literal is remembered, and freeing one
// forgets it. A string's block goes back to the arena of the thread that
// frees it, so a block this thread reuses was freed here, through `str_free`,
// and cannot hand the next string a position that was never its own.
typedef struct {
  const TsString *s;
  const char *data;
  int64_t len, unit, byte;
} StrCursor;
TSI_PER_THREAD(StrCursor, cursor_of, {0});
#define cursor (*TSI_HERE(cursor_of))

// Where every 64th UTF-16 unit of a long string that is not ASCII starts, so
// an index into it is a table read and at most 64 units of walking.
//
// The cursor above is one position on this thread, which serves a loop over
// one string in order and nothing else: a scanner reading a source file it
// shares with other threads gets no cursor at all, a shared string's count
// being negative, and walked the file from its first byte on every
// `charCodeAt`. That was 25 times the instructions of checking `lib.dom.d.ts`.
//
// Kept in `left`, which only a view and a rope use. Built once, by whichever
// thread asks first: the table is the same whoever builds it, so a thread
// that loses the race frees its own and reads the winner's.
// Whether eight bytes are all ASCII, which is one load and one mask.
static inline bool ascii8(const char *p) {
  uint64_t w;
  memcpy(&w, p, sizeof w);
  return (w & 0x8080808080808080ull) == 0;
}

#define STR_INDEX_SHIFT 6
#define STR_INDEX_MIN 512

typedef struct {
  int64_t len;
  int32_t at[][2];  // the byte and the unit the code point holding unit 64j starts at
} StrIndex;

// A persistent string is a literal in read-only memory or one `publish` has
// handed to every thread, and only the second can have a table: `publish`
// builds it while the string is still its owner's, and a literal never gets
// one. Any other string builds its own the first time it is indexed.
static bool str_indexes(const TsString *s) {
  return s->len >= STR_INDEX_MIN && s->len < INT32_MAX &&
         (s->kind == TS_STR_FLAT || s->kind == TS_STR_OWNED) &&
         (s->left || tsi_rc_read(&s->rc) != TS_RC_PERSISTENT);
}

static const StrIndex *str_index(const TsString *s) {
  // The table is a cache beside the bytes, which the `const` is about.
  TsString *w = (TsString *)(uintptr_t)s;
  const StrIndex *have = __atomic_load_n((StrIndex **)&w->left, __ATOMIC_ACQUIRE);
  if (have) return have;
  const int64_t blocks = (s->u16len >> STR_INDEX_SHIFT) + 1;
  StrIndex *made = malloc(sizeof(StrIndex) + (size_t)blocks * sizeof made->at[0]);
  if (!made) return NULL;
  made->len = s->len;
  const char *d = s->data;
  const int64_t n = s->len;
  int64_t u = 0, b = 0;
  for (int64_t j = 0; j < blocks; j++) {
    const int64_t target = j << STR_INDEX_SHIFT;
    // To the code point holding unit `target`, eight bytes at a stride where
    // they are ASCII, which in a source file is nearly all of them.
    while (b < n) {
      if (target - u >= 8 && b + 8 <= n && ascii8(d + b)) {
        u += 8;
        b += 8;
        continue;
      }
      const int adv = utf8_adv((unsigned char)d[b]);
      const int64_t units = adv == 4 ? 2 : 1;
      if (u + units > target) break;
      u += units;
      b += adv;
    }
    made->at[j][0] = (int32_t)b;
    made->at[j][1] = (int32_t)u;
  }
  StrIndex *none = NULL;
  if (__atomic_compare_exchange_n((StrIndex **)&w->left, &none, made, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE))
    return made;
  free(made);
  return none;
}

// The table for a string about to be published, built here because once it is
// persistent nothing may write to it.
void tsi_str_index_ahead(TsString *s) {
  if (s->u16len != s->len && str_indexes(s)) (void)str_index(s);
}

// The table goes with the string, from the release that frees it.
static void str_index_free(TsString *s) {
  if ((s->kind == TS_STR_FLAT || s->kind == TS_STR_OWNED) && s->left) {
    free(s->left);
    s->left = NULL;
  }
}

// The byte offset of the code point holding UTF-16 unit `k` of a flat string
// that is not ASCII, `k` being inside it, and in `*start` the unit that code
// point starts at.
static int64_t unit_seek(const TsString *s, int64_t k, int64_t *start) {
  const char *d = s->data;
  if (str_indexes(s)) {
    const StrIndex *idx = str_index(s);
    if (idx) {
      const int64_t j = k >> STR_INDEX_SHIFT;
      const int32_t *at = idx->at[j];
      int64_t b = at[0], u = at[1];
      // A block as many bytes long as it is units has nothing in it but
      // ASCII, which in a source file is nearly every block, and in one of
      // those the offset is arithmetic.
      if (j < (s->u16len >> STR_INDEX_SHIFT)) {
        const int32_t *next = idx->at[j + 1];
        if (next[0] - b == next[1] - u) {
          *start = k;
          return b + (k - u);
        }
      } else if (s->len - b == s->u16len - u) {
        *start = k;
        return b + (k - u);
      }
      for (;;) {
        if (k - u >= 8 && b + 8 <= s->len && ascii8(d + b)) {
          u += 8;
          b += 8;
          continue;
        }
        const int adv = utf8_adv((unsigned char)d[b]);
        const int64_t units = adv == 4 ? 2 : 1;
        if (k < u + units) break;
        u += units;
        b += adv;
      }
      *start = u;
      return b;
    }
  }
  const bool keep = tsi_rc_read(&s->rc) >= 0;
  int64_t u = 0, b = 0;
  if (keep && cursor.s == s && cursor.data == d && cursor.len == s->len && k >= cursor.unit / 2) {
    u = cursor.unit;
    b = cursor.byte;
    while (u > k) {
      do b--;
      while (((unsigned char)d[b] & 0xC0) == 0x80);
      u -= utf8_adv((unsigned char)d[b]) == 4 ? 2 : 1;
    }
  }
  for (;;) {
    const int adv = utf8_adv((unsigned char)d[b]);
    const int64_t units = adv == 4 ? 2 : 1;
    if (k < u + units) break;
    u += units;
    b += adv;
  }
  if (keep) {
    cursor.s = s;
    cursor.data = d;
    cursor.len = s->len;
    cursor.unit = u;
    cursor.byte = b;
  }
  *start = u;
  return b;
}

/// Byte offset of a UTF-16 index. Landing inside a surrogate pair yields the
/// start of the code point after it.
static int64_t byte_at(const TsString *s, int64_t idx) {
  if (s->u16len == s->len) return idx < 0 ? 0 : (idx > s->len ? s->len : idx);
  if (idx <= 0) return 0;
  if (idx >= s->u16len) return s->len;
  int64_t start;
  const int64_t b = unit_seek(s, idx, &start);
  return start == idx ? b : b + 4;
}

// The UTF-16 index of a byte offset at a code point's start, which is what a
// search answers in. The index table is sorted by byte as well as by unit, so
// it is a binary search and at most 64 units of walking; without it this was
// the length of the string before the hit, every time, and `indexOf` over a
// source file was two thirds of checking `lib.dom.d.ts`.
static int64_t u16_at(const TsString *s, int64_t byte) {
  if (s->u16len == s->len) return byte;
  if (str_indexes(s)) {
    const StrIndex *idx = str_index(s);
    if (idx) {
      int64_t lo = 0, hi = s->u16len >> STR_INDEX_SHIFT;
      while (lo < hi) {
        const int64_t mid = (lo + hi + 1) / 2;
        if (idx->at[mid][0] <= byte) lo = mid;
        else hi = mid - 1;
      }
      int64_t b = idx->at[lo][0], u = idx->at[lo][1];
      const int64_t nb = lo < (s->u16len >> STR_INDEX_SHIFT) ? idx->at[lo + 1][0] : s->len;
      const int64_t nu = lo < (s->u16len >> STR_INDEX_SHIFT) ? idx->at[lo + 1][1] : s->u16len;
      if (nb - b == nu - u) return u + (byte - b);
      const char *d = s->data;
      while (b < byte) {
        if (byte - b >= 8 && ascii8(d + b)) {
          u += 8;
          b += 8;
          continue;
        }
        const int adv = utf8_adv((unsigned char)d[b]);
        u += adv == 4 ? 2 : 1;
        b += adv;
      }
      return u;
    }
  }
  return u16_len_of(s->data, byte);
}

// The same, for a caller outside this file. A regular expression works in byte
// offsets, because that is what the bytes are; a program counts in the units
// the specification does, and the two only differ once a string is not ASCII.
// How many bytes a string is, which is what a compiled pattern walks. A
// program counts in UTF-16 units and this does not; the two only differ once a
// string is not ASCII, and `tsi_str_u16_at` is what converts between them.
int64_t ts_str_bytes(TsString *s) { return s ? s->len : 0; }

int64_t tsi_str_u16_at(TsString *s, int64_t byte) {
  ts_str_flatten(s);
  return u16_at(s, byte);
}

// Releasing a string releases whatever it borrows: a view holds its owner
// alive, a rope holds both children, and a flat string owns its bytes.
//
// The walk is iterative along the left spine. `s = s + x` in a loop builds a
// rope whose depth is the iteration count and split() chains views, so
// recursing on those would overflow the stack on exactly the inputs this is
// meant to handle. Right children of a rope are shallow, so they recurse.
//
// Split in two so the count that does not reach zero can be inlined into the
// caller. Every release of a string that something else is still holding is
// then a load, a decrement and a store where it used to be a call into a
// switch, and the switch is where all the size of this lives.
__attribute__((noinline)) static void str_free(TsString *s);

void ts_str_drop(TsString *s) {
  tsi_stat_rc(TS_RCS_STR, TS_RCS_DROP);
  if (!s) {
    tsi_stat_rc(TS_RCS_STR, TS_RCS_INERT);
    return;
  }
  int32_t n = tsi_rc_read(&s->rc);
  if (n == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_STR, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if (s->kind < TS_STR_FLAT || s->kind > TS_STR_BUILD)
    rc_fail("drop of a string with a corrupt kind, probably already freed", s);
#endif
  if (!tsi_rc_release_read(&s->rc, n)) return;
  tsi_stat_rc(TS_RCS_STR, TS_RCS_FREED);
  // Handed back at one, because `str_free` takes it from one to zero the way
  // every other entry into the walk does. A shared string reaches zero from
  // below and is set to one here for the same reason.
  s->rc = 1;
  str_free(s);
}

// The walk down a rope or a view, one node at a time.
//
// Every count here goes through the encoding rather than through a plain
// decrement, and that is not caution. A string handed to the threads carries
// its count in the *negative* half, so `--rc` on one of those reads -2 as
// "one left" and frees a value two threads are still holding. It was invisible
// while the only shared string a program could reach was an element of a
// `parMap`'s array, which is short and so is flattened where it is built;
// `parReduce(words, "", (a, b) => a + b)` builds a rope whose right child is
// one, and it freed the source array's elements out from under it.
// Out of line and cold: its table is thread-local, and inlined, the release
// of every string looked the table up in its prologue on Darwin.
__attribute__((noinline, cold)) static void str_object_free(TsString *s);

__attribute__((noinline)) static void str_free(TsString *s) {
  while (s) {
#ifdef TS_RC_CHECK
    if (s->kind < TS_STR_FLAT || s->kind > TS_STR_BUILD)
      rc_fail("drop of a string with a corrupt kind, probably already freed", s);
#endif
    // The caller hands the entry node over at one, so this takes it to zero.
    // A child reached below arrives with the count it has, which is what makes
    // one loop do both.
    if (!tsi_rc_release(&s->rc)) return;
    if (cursor.s == s) cursor.s = NULL;
    str_index_free(s);
    // The UTF-8 copy `tsi_utf8` keeps beside a string that has a lone
    // surrogate in it, in the slot only a rope uses otherwise.
    if (s->kind != TS_STR_ROPE && s->right) ts_str_drop(s->right);
    if (s->pad_ & TS_STR_OBJECT) str_object_free(s);
    TsString *next = NULL;
    size_t block = sizeof(TsString);
    switch (s->kind) {
      case TS_STR_VIEW:
        next = s->left;
        break;
      case TS_STR_ROPE: {
        // A rope's right child is usually a literal or a piece something else
        // is still holding, and for both of those the whole of the release is
        // a count that does not reach zero. Testing it here rather than in the
        // callee's prologue is what stops a hundred-thousand-node accumulator
        // paying a call per node to do nothing: the drop was 40% of the
        // concatenation benchmark and most of it was that.
        TsString *r = s->right;
        if (tsi_rc_release(&r->rc)) {
          r->rc = 1;  // the recursive walk takes it from one to zero
          str_free(r);
        }
        next = s->left;
        break;
      }
      // Adopted from `malloc` rather than taken from the bump allocator, so it
      // goes back the way it came.
      case TS_STR_OWNED:
        if (s->data) {
          tsi_big_free(ts_owned(s->data), (size_t)s->len + 1);
          tsi_stat_release((size_t)s->len + 1);
        }
        break;
      // The bytes are inside the block, so there is nothing else to give back
      // and the length has no say in how big it was.
      case TS_STR_INLINE:
        block = TS_STR_INLINE_BLOCK;
        break;
      // The buffer is bigger than the length: how much bigger is written in
      // the eight bytes in front of it, which is what goes back.
      case TS_STR_BUILD:
        if (s->data) {
          char *base = (char *)ts_owned(s->data) - 8;
          tsi_bump_free(base, (size_t)tsi_build_cap(s->data) + 8);
        }
        break;
      default:  // TS_STR_FLAT owns its buffer
        if (s->data) tsi_bump_free(ts_owned(s->data), (size_t)s->len + 1);
        break;
    }
    tsi_bump_free(s, block);
    s = next;
  }
}

void ts_str_dup(TsString *s) {
  tsi_stat_rc(TS_RCS_STR, TS_RCS_DUP);
  if (!s) {
    tsi_stat_rc(TS_RCS_STR, TS_RCS_INERT);
    return;
  }
  int32_t n = tsi_rc_read(&s->rc);
  if (n == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_STR, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if (s->kind < TS_STR_FLAT || s->kind > TS_STR_BUILD)
    rc_fail("dup of a string with a corrupt kind, probably already freed", s);
#endif
  tsi_rc_dup_read(&s->rc, n);
}

// Every way a string is built records its UTF-16 length as it goes, a rope
// included: a concatenation is the sum of its children's. So `.length` is a
// load, where flattening first made asking a hundred-thousand-piece rope how
// long it is copy the whole thing.
// The length in the units a program counts in, and zero for a string that is
// not there. The null case is what makes one call answer whether a
// `string | undefined` is truthy: absent and empty are both falsy, and both
// are zero here.
int64_t ts_str_u16_len(TsString *s) { return s ? s->u16len : 0; }

// Copy a rope into `out` without recursing. `s = s + x` in a loop builds a
// left-leaning tree whose depth is the iteration count, so the stack has to
// grow rather than being capped.
static void rope_copy(TsString *s, char **out) {
  TsString *small[64];
  TsString **stack = small;
  int sp = 0, cap = 64;
  for (;;) {
    while (s->data == NULL) {
      if (sp == cap) {
        cap *= 2;
        TsString **grown = malloc(sizeof(TsString *) * (size_t)cap);
        if (!grown) trap("out of memory flattening a string");
        memcpy(grown, stack, sizeof(TsString *) * (size_t)sp);
        if (stack != small) free(stack);
        stack = grown;
      }
      stack[sp++] = s->right;
      s = s->left;
    }
    memcpy(*out, s->data, (size_t)s->len);
    *out += s->len;
    if (sp == 0) break;
    s = stack[--sp];
  }
  if (stack != small) free(stack);
}

// Split so the answer a flat string already has can be inlined into the
// caller. Nearly every call is that: a rope is flattened once and every read
// after it is a load of the pointer that was written then.
__attribute__((noinline)) static const char *rope_flatten(TsString *s);

const char *ts_str_flatten(TsString *s) {
  if (s->data) return s->data;
  return rope_flatten(s);
}

__attribute__((noinline)) static const char *rope_flatten(TsString *s) {
  char *buf = tsi_bump_k((size_t)s->len + 1, TS_K_STR_DATA);
  char *out = buf;
  rope_copy(s, &out);
  *out = 0;
  s->data = buf;
  // The children have been copied out and the node now owns its bytes, so the
  // references it held have to go. Clearing the fields without releasing them
  // is what would strand the whole left spine of a concatenation loop.
  TsString *l = s->left, *r = s->right;
  s->left = NULL;
  s->right = NULL;
  s->kind = TS_STR_FLAT;
  ts_str_drop(l);
  ts_str_drop(r);
  return buf;
}

// Short results are flattened eagerly: a rope node costs more than the copy,
// and one that fits an inline block costs one allocation rather than two.
#define TS_ROPE_MIN 32
static_assert(TS_ROPE_MIN <= TS_NUM_BUF,
              "a flattened concatenation has to fit the block it is written into");

// The convention every string helper follows: arguments are borrowed, the
// returned string is owned by the caller, and anything kept past the call is
// dup'd. Getting this wrong is silent, so it is stated once here rather than
// rediscovered at each site.
//
// The trap is the no-op path. A helper that finds nothing to do and hands back
// its argument is still handing back a reference the caller will release, so it
// has to take one first. replaceAll on a string with no match and padStart on a
// string already long enough both looked like they were returning the argument
// untouched, and were in fact giving away a reference they did not have.
// A rope node over two strings the caller has already taken a reference to.
static TsString *tsi_rope(TsString *a, TsString *b) {
  TsString *s = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
  s->pad_ = 0;
  s->rc = 1;
  s->kind = TS_STR_ROPE;
  s->len = a->len + b->len;
  s->data = NULL;
  s->left = a;
  s->right = b;
  s->u16len = a->u16len + b->u16len;
  s->hash = 0;
  return s;
}

// Whether `s` ends with a lone high surrogate and whether it begins with a
// lone low one, read at the leaf at that end rather than by flattening. A
// leaf is a whole string, so a surrogate's three bytes are never split
// between two.
static int str_ends_high(TsString *s) {
  while (!s->data) s = s->right;
  return s->len >= 3 && tsi_wtf8_high(s->data + s->len - 3);
}

static int str_starts_low(TsString *s) {
  while (!s->data) s = s->left;
  return s->len >= 3 && tsi_wtf8_low(s->data);
}

static TsString *tsi_str_flat_of(TsString **parts, int64_t n, int64_t total);

// A rope node over two strings the caller has taken references to, or, where
// the two halves of a surrogate pair meet between them, the flat string with
// the pair written as one code point. That is rare and costs a copy; a node
// over the halves would be a second spelling of the same string.
static TsString *tsi_join(TsString *a, TsString *b) {
  if (str_ends_high(a) && str_starts_low(b)) {
    TsString *parts[2] = {a, b};
    TsString *s = tsi_str_flat_of(parts, 2, a->len + b->len);
    ts_str_drop(a);
    ts_str_drop(b);
    return s;
  }
  return tsi_rope(a, b);
}

// The bytes of `n` pieces, in order, as one flat string.
static TsString *tsi_str_flat_of(TsString **parts, int64_t n, int64_t total) {
  char *buf;
  TsString *s;
  if (total < TS_ROPE_MIN) {
    s = tsi_str_inline(&buf);
  } else {
    buf = tsi_bump_k((size_t)total + 1, TS_K_STR_DATA);
    s = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
    s->pad_ = 0;
    s->rc = 1;
    s->kind = TS_STR_FLAT;
    s->data = buf;
    s->left = NULL;
    s->right = NULL;
  }
  char *o = buf;
  int64_t u16 = 0;
  for (int64_t i = 0; i < n; i++) {
    TsString *p = parts[i];
    o = tsi_wtf8_put(buf, o, ts_str_flatten(p), (size_t)p->len);
    u16 += p->u16len;
  }
  *o = 0;
  s->len = o - buf;
  s->u16len = u16;
  s->hash = 0;
  // A flat string's bytes go back at the size its length says, so a pair
  // written shorter than its halves has to be in a block of that size.
  if (s->kind == TS_STR_FLAT && TS_ROUND((size_t)total + 1) != TS_ROUND((size_t)s->len + 1)) {
    char *exact = tsi_bump_k((size_t)s->len + 1, TS_K_STR_DATA);
    memcpy(exact, buf, (size_t)s->len + 1);
    tsi_bump_free(buf, (size_t)total + 1);
    s->data = exact;
  }
  return s;
}

// What a concatenation answers is a primitive, so a `String` object handed
// back whole, `"" + s` or `s += ""`, is unwrapped. Takes the reference the
// caller was handed.
static TsString *str_unwrapped(TsString *s) {
  if (!(s->pad_ & TS_STR_OBJECT)) return s;
  TsString *v = tsi_str_sub(s, 0, s->len);
  ts_str_drop(s);
  return v;
}

TsString *ts_str_concat(TsString *a, TsString *b) {
  int64_t n = a->len + b->len;
  if (n == a->len) {
    ts_str_dup(a);
    return str_unwrapped(a);
  }
  if (n == b->len) {
    ts_str_dup(b);
    return str_unwrapped(b);
  }
  // A short result is one block with its bytes inside it, and its UTF-16
  // length is the sum of the two it came from. `tsi_str_alloc` would scan the
  // bytes to work that out, which is a pass over a string whose answer both
  // operands are already carrying.
  if (n < TS_ROPE_MIN) {
    char *buf;
    TsString *s = tsi_str_inline(&buf);
    char *o = tsi_copy_small(buf, ts_str_flatten(a), (size_t)a->len);
    o = tsi_wtf8_put(buf, o, ts_str_flatten(b), (size_t)b->len);
    *o = 0;
    s->len = o - buf;
    s->u16len = a->u16len + b->u16len;
    s->hash = 0;
    return s;
  }
  ts_str_dup(a);
  ts_str_dup(b);
  return tsi_join(a, b);
}

// `acc = acc + x`, where the value being read is the one being overwritten.
//
// The rope makes that O(1) a step, and it costs two nodes and ninety-six bytes
// for the six characters a step usually adds: the hundred-and-twenty kilobyte
// line the benchmark builds was nearly four megabytes of nodes. Appending into
// a buffer that doubles is the same amortised cost in a fraction of the
// memory, and it is what CPython, V8 and the JVM each do for this statement.
//
// Whether it is safe is not something the runtime can work out. A count of one
// says this local is the only reference, but `const b = acc; acc = acc + "x"`
// has a count of one at the concatenation too and `b` must not change under
// it. So the compiler is what decides: it emits this only where the target of
// the assignment is the first operand of the concatenation, and the count is
// what then rules out a view or a rope holding the same bytes.
#define TS_BUILD_MIN 64

#define TS_BUILD_MIN 64

// A string with room past its length, for a caller that knows an upper bound
// but not yet the answer. The capacity goes in the eight bytes in front of the
// buffer, which is what `ts_str_drop` reads to give the block back, so nothing
// else has to grow a field to carry it.
TsString *tsi_str_grow(int64_t cap, char **bytes) {
  if (cap < TS_BUILD_MIN) cap = TS_BUILD_MIN;
  char *base = tsi_bump_k((size_t)cap + 8, TS_K_STR_DATA);
  memcpy(base, &cap, sizeof cap);
  *bytes = base + 8;
  TsString *s = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
  s->pad_ = 0;
  s->rc = 1;
  s->kind = TS_STR_BUILD;
  s->len = 0;
  s->data = *bytes;
  s->left = NULL;
  s->right = NULL;
  s->u16len = 0;
  s->hash = 0;
  return s;
}

TsString *ts_str_append_n(TsString **parts, int64_t n) {
  TsString *acc = parts[0];
  int64_t add = 0, add_u16 = 0;
  int aliased = 0;
  for (int64_t i = 1; i < n; i++) {
    add += parts[i]->len;
    add_u16 += parts[i]->u16len;
    // `acc = acc + acc` reads the buffer it is about to grow, and growing it
    // moves the bytes out from under the read.
    aliased |= parts[i] == acc;
  }
  if (add == 0) {
    ts_str_dup(acc);
    return str_unwrapped(acc);
  }

  if (acc->kind == TS_STR_BUILD && acc->rc == 1 && !aliased &&
      acc->len + add < tsi_build_cap(acc->data)) {
    // A UTF-8 copy of what the bytes were is not a copy of what they are.
    if (acc->right) {
      ts_str_drop(acc->right);
      acc->right = NULL;
    }
    char *start = (char *)ts_owned(acc->data), *o = start + acc->len;
    for (int64_t i = 1; i < n; i++) {
      o = tsi_wtf8_put(start, o, ts_str_flatten(parts[i]), (size_t)parts[i]->len);
    }
    *o = 0;
    acc->len = o - start;
    acc->u16len += add_u16;
    // The bytes changed, so what was hashed is not what is here. A builder
    // that had been used as a key and then appended to would otherwise be
    // looked up by the hash of what it used to be.
    acc->hash = 0;
    ts_str_dup(acc);
    return acc;
  }

  // No room, or something else can see these bytes. A buffer twice what is
  // needed, so the copy this pays for is one the next appends do not.
  int64_t want = acc->len + add + 1;
  if (want > INT64_MAX / 2) trap("string is too long");
  char *data;
  TsString *s = tsi_str_grow(want * 2, &data);
  char *o = data;
  memcpy(o, ts_str_flatten(acc), (size_t)acc->len);
  o += acc->len;
  for (int64_t i = 1; i < n; i++) {
    o = tsi_wtf8_put(data, o, ts_str_flatten(parts[i]), (size_t)parts[i]->len);
  }
  *o = 0;
  s->len = o - data;
  s->u16len = acc->u16len + add_u16;
  s->hash = 0;
  return s;
}

// The pieces of one concatenation, in the order they were written.
//
// A template literal and an `a + b + c` chain are k pieces the compiler holds
// at once, and folding them pairwise builds k-2 strings nobody asked for: each
// allocates, is copied out of again and is dropped, and each rescans for a
// UTF-16 length its operands were already carrying. Summing the lengths first
// makes a short result one block and one pass.
//
// The rope is what stops `s = s + x` in a loop being quadratic and it survives
// this. Pieces are gathered into runs small enough to be worth copying, and a
// piece too big for a run is joined on as a node exactly as the pairwise form
// would have joined it, so `acc = acc + w + ","` still costs a node and six
// bytes rather than a copy of the accumulator.
#define TS_CONCAT_CHUNK 256

TsString *ts_str_concat_n(TsString **parts, int64_t n) {
  int64_t total = 0;
  for (int64_t i = 0; i < n; i++) total += parts[i]->len;
  if (total < TS_ROPE_MIN) return tsi_str_flat_of(parts, n, total);

  TsString *acc = NULL;
  int64_t i = 0;
  while (i < n) {
    TsString *piece = parts[i];
    // An empty piece contributes nothing and would otherwise cost a node.
    if (piece->len == 0) {
      i++;
      continue;
    }
    // Three pieces that fit one chunk between them are worth one copy: it
    // trades two nodes for one block. Two are not, because a node costs about
    // what a block does and the copy is then all that changes hands.
    // `acc = acc + w + ","` is the shape that decides this, and coalescing its
    // tail measured 50% slower than joining the pair as nodes.
    if (n - i >= 3 && piece->len <= TS_CONCAT_CHUNK) {
      int64_t run = piece->len, j = i + 1;
      while (j < n && run + parts[j]->len <= TS_CONCAT_CHUNK) {
        run += parts[j]->len;
        j++;
      }
      if (j >= i + 3) {
        TsString *chunk = tsi_str_flat_of(parts + i, j - i, run);
        acc = acc ? tsi_join(acc, chunk) : chunk;
        i = j;
        continue;
      }
    }
    ts_str_dup(piece);
    acc = acc ? tsi_join(acc, piece) : piece;
    i++;
  }
  if (acc) return str_unwrapped(acc);
  char *buf;
  TsString *s = tsi_str_inline(&buf);
  *buf = 0;
  s->len = 0;
  s->u16len = 0;
  s->hash = 0;
  return s;
}

// The bytes of two strings of one length, out of line so that what is left of
// `ts_str_eq` is small enough for the link-time pass to put at every call.
__attribute__((noinline)) static int32_t str_eq_bytes(TsString *a, TsString *b) {
  // A `String` object is an object, equal to nothing but itself, whatever it
  // spells. Asked only once the lengths agree, so a comparison that already
  // differs pays nothing for it.
  if ((a->pad_ | b->pad_) & TS_STR_OBJECT) return 0;
  const size_t n = (size_t)a->len;
  if (n == 0) return 1;
  const char *x = tsi_bytes(a);
  const char *y = tsi_bytes(b);
  if (x[0] != y[0]) return 0;
  return tsi_bytes_eq(x, y, n);
}

// Against a literal, which is most comparisons, the length is a constant once
// this is inlined: a `switch` over thirty names is thirty compares of one word
// and the byte comparison of whichever has the length.
int32_t ts_str_eq(TsString *a, TsString *b) {
  // A string that is not there is `undefined`, which the compiler holds as the
  // null pointer. It equals nothing but itself, and comparing one against a
  // literal is what `def.action === "append"` does whenever the property was
  // not written: reading its length instead was a read through null.
  if (a == b) return 1;
  if (!a || !b) return 0;
  const int64_t len = a->len;
  if (len != b->len) return 0;
  if (len == 0) return ((a->pad_ | b->pad_) & TS_STR_OBJECT) == 0;
  const char *x = a->data;
  const char *y = b->data;
  if (x && y && x[0] != y[0]) return 0;
  return str_eq_bytes(a, b);
}

// `new String(v)`: a view of the primitive whose header says it is an object.
// Every string operation reads it as the string it wraps, which is what a
// `String` object is everywhere but `typeof`, `===` and `instanceof`, and
// those three ask the flag. The properties a program hangs on one live in a
// table beside it, keyed by the header, since every field of the header
// already has a use and a view may become flat under `tsi_cstr`.
typedef struct {
  TsString *s;
  void *props;
  const TsElemOps *ops;
  // The program's printer for the record's layout, which `console.log`
  // writes after the string: `[String: 'a'] { x: 1 }`.
  void (*print)(void *);
} StrProps;

static _Thread_local StrProps *str_props;
static _Thread_local size_t str_props_cap;
static _Thread_local size_t str_props_n;

static size_t str_props_slot(const TsString *s) {
  uintptr_t h = (uintptr_t)s;
  h ^= h >> 17;
  h *= 0x9E3779B97F4A7C15ull;
  return (size_t)(h >> 7) & (str_props_cap - 1);
}

static StrProps *str_props_find(const TsString *s) {
  if (!str_props_cap) return NULL;
  for (size_t i = str_props_slot(s);; i = (i + 1) & (str_props_cap - 1)) {
    if (str_props[i].s == s) return &str_props[i];
    if (!str_props[i].s) return NULL;
  }
}

static void str_props_put(TsString *s, void *props, const TsElemOps *ops, void (*print)(void *)) {
  if ((str_props_n + 1) * 2 > str_props_cap) {
    size_t cap = str_props_cap ? str_props_cap * 2 : 16;
    StrProps *old = str_props;
    size_t old_cap = str_props_cap;
    str_props = calloc(cap, sizeof(StrProps));
    if (!str_props) {
      fputs("ferrits: out of memory\n", stderr);
      exit(1);
    }
    str_props_cap = cap;
    for (size_t i = 0; i < old_cap; i++) {
      if (!old[i].s) continue;
      size_t j = str_props_slot(old[i].s);
      while (str_props[j].s) j = (j + 1) & (cap - 1);
      str_props[j] = old[i];
    }
    free(old);
  }
  size_t i = str_props_slot(s);
  while (str_props[i].s) i = (i + 1) & (str_props_cap - 1);
  str_props[i] = (StrProps){s, props, ops, print};
  str_props_n++;
}

// Linear probing deleted by shifting back what follows, so a lookup never
// meets a hole that a later entry was placed past.
static void str_props_remove(StrProps *at) {
  size_t i = (size_t)(at - str_props);
  str_props[i].s = NULL;
  str_props_n--;
  for (size_t j = (i + 1) & (str_props_cap - 1); str_props[j].s; j = (j + 1) & (str_props_cap - 1)) {
    size_t home = str_props_slot(str_props[j].s);
    if ((j > i && (home <= i || home > j)) || (j < i && home <= i && home > j)) {
      str_props[i] = str_props[j];
      str_props[j].s = NULL;
      i = j;
    }
  }
}

TsString *ts_string_object(TsString *s) {
  TsString *v = tsi_str_sub(s, 0, s->len);
  v->pad_ |= TS_STR_OBJECT;
  return v;
}

int32_t ts_string_is_object(TsString *s) { return s && (s->pad_ & TS_STR_OBJECT); }

// `==` between two strings: a `String` object beside a primitive is read as
// the string it wraps, and only two objects compare as values.
int32_t ts_str_loose_eq(TsString *a, TsString *b) {
  if (a == b) return 1;
  if (!a || !b) return 0;
  if (ts_string_is_object(a) && ts_string_is_object(b)) return 0;
  if (a->len != b->len) return 0;
  return tsi_bytes_eq(ts_str_flatten(a), ts_str_flatten(b), (size_t)a->len);
}

// The primitive a `String` object wraps, which `toString` and `valueOf`
// answer: the same characters under a header that is not an object.
TsString *ts_string_primitive(TsString *s) {
  if (!ts_string_is_object(s)) {
    ts_str_dup(s);
    return s;
  }
  return tsi_str_sub(s, 0, s->len);
}

// The record, counted for the caller, or null.
void *ts_string_props(TsString *s) {
  if (!ts_string_is_object(s)) return NULL;
  StrProps *at = str_props_find(s);
  if (!at) return NULL;
  if (at->ops && at->ops->dup) at->ops->dup(at->props);
  return at->props;
}

// The record a write goes into, counted for the caller, or null where the
// object has none yet and the caller makes one. A primitive takes no property in a module, which is
// strict code: node's `TypeError`, naming the property and the string.
void *ts_string_props_for(TsString *s, TsString *key) {
  if (!ts_string_is_object(s)) {
    // In a buffer the thread keeps, as a null read's message is: nothing
    // after the throw could free one made here.
    static _Thread_local char *text = NULL;
    static _Thread_local size_t room = 0;
    const char *k = tsi_cstr(key);
    const char *v = s ? tsi_cstr(s) : "";
    size_t need = strlen(k) + strlen(v) + 48;
    if (need > room) {
      char *grown = realloc(text, need);
      if (!grown) {
        fputs("ferrits: out of memory\n", stderr);
        exit(1);
      }
      text = grown;
      room = need;
    }
    snprintf(text, room, "Cannot create property '%s' on string '%s'", k, v);
    tsi_throw_named("TypeError", text);
  }
  StrProps *at = str_props_find(s);
  if (!at) return NULL;
  if (at->ops && at->ops->dup) at->ops->dup(at->props);
  return at->props;
}

// The table keeps a count of its own on the record, released with the object.
void ts_string_props_attach(TsString *s, void *props, const TsElemOps *ops, void (*print)(void *)) {
  if (ops && ops->dup) ops->dup(props);
  str_props_put(s, props, ops, print);
}

// The record a `String` object carries and its printer, for the inspector,
// borrowed. Null where it has none.
void *tsi_string_props_printer(TsString *s, void (**print)(void *)) {
  *print = NULL;
  if (!ts_string_is_object(s)) return NULL;
  StrProps *at = str_props_find(s);
  if (!at) return NULL;
  *print = at->print;
  return at->props;
}

static void str_object_free(TsString *s) {
  StrProps *at = str_props_find(s);
  if (!at) return;
  void *props = at->props;
  const TsElemOps *ops = at->ops;
  str_props_remove(at);
  if (ops && ops->drop) ops->drop(props);
}

// `Number.prototype.toString(radix)`, which for any radix but ten is not a
// `printf` away.
//
// V8's `DoubleToRadixCString` is what a node program prints, and the fraction
// half of it is not the obvious loop. It stops when what is left of the
// fraction is smaller than the gap between this double and the next, so the
// digits it emits are the ones the value actually distinguishes; and it rounds
// the last one up with a carry that can run off the front of the fraction and
// into the integer part.
TsString *ts_num_to_radix(double value, double radix_arg) {
  int radix = (int)radix_arg;
  if ((double)radix != radix_arg || radix < 2 || radix > 36)
    tsi_throw_message("toString() radix must be between 2 and 36");
  if (radix == 10) return ts_num_to_str(value);
  if (isnan(value)) return ts_str_new_lit("NaN");
  if (isinf(value)) return ts_str_new_lit(value > 0 ? "Infinity" : "-Infinity");
  if (value == 0) return &tsi_ascii_strs['0'];

  static const char digits[] = "0123456789abcdefghijklmnopqrstuvwxyz";
  // Fast path for non-negative safe integers: avoids the 2200-byte stack
  // buffer, `nextafter`, `floor`, and repeated `fmod` calls (hot in HTTP
  // chunked encoding's `len.toString(16)`).
  if (value > 0.0 && value <= 9007199254740991.0) {
    uint64_t v = (uint64_t)value;
    if ((double)v == value) {
      char buf[64];
      char *end = buf + sizeof(buf);
      char *p = end;
      if (radix == 16) {
        do {
          *--p = digits[v & 15u];
          v >>= 4;
        } while (v);
      } else {
        uint64_t r = (uint64_t)radix;
        do {
          *--p = digits[v % r];
          v /= r;
        } while (v);
      }
      int64_t n = (int64_t)(end - p);
      if (n == 1) return &tsi_ascii_strs[(unsigned char)*p];
      if (n < TS_NUM_BUF) {
        char *out;
        TsString *s = tsi_str_inline(&out);
        memcpy(out, p, (size_t)n);
        out[n] = 0;
        s->len = n;
        s->u16len = n;
        s->hash = 0;
        return s;
      }
      char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
      memcpy(out, p, (size_t)n);
      out[n] = 0;
      return tsi_str_known(out, n, n);
    }
  }
  // Grown from the middle: the integer part runs backwards from here and the
  // fraction forwards. A binary expansion of the smallest and largest doubles
  // is what decides the size.
  char buffer[2200];
  int integer_cursor = 1100;
  int fraction_cursor = integer_cursor;

  int negative = value < 0;
  if (negative) value = -value;
  double integer = floor(value);
  double fraction = value - integer;
  // Half the distance to the next representable double, which is how far the
  // digits are worth carrying: below it the expansion is describing noise.
  // `INFINITY` is a `float` and this file is built with
  // `-Wdouble-promotion`, so the limit is spelled as a double.
  double delta = 0.5 * (nextafter(value, HUGE_VAL) - value);
  double tiny = nextafter(0.0, 1.0);
  if (delta < tiny) delta = tiny;

  if (fraction >= delta) {
    buffer[fraction_cursor++] = '.';
    for (;;) {
      fraction *= radix;
      delta *= radix;
      int digit = (int)fraction;
      buffer[fraction_cursor++] = digits[digit];
      fraction -= digit;
      // Round half to even, and only where rounding up would not overshoot
      // what the double could have meant.
      if ((fraction > 0.5 || (fraction == 0.5 && (digit & 1))) &&
          fraction + delta > 1) {
        // The carry walks back through the digits already written, and can
        // reach the point, in which case it lands on the integer part.
        for (;;) {
          fraction_cursor--;
          if (fraction_cursor == integer_cursor) {
            integer += 1;
            break;
          }
          char c = buffer[fraction_cursor];
          int back = c > '9' ? (c - 'a' + 10) : (c - '0');
          if (back + 1 < radix) {
            buffer[fraction_cursor++] = digits[back + 1];
            break;
          }
        }
        break;
      }
      if (fraction < delta) break;
    }
  }

  // Above 2^53 a double cannot tell consecutive integers apart, so the digits
  // below that point are not there to be printed: they are zeros.
  while (integer / radix >= 9007199254740992.0) {
    integer /= radix;
    buffer[--integer_cursor] = '0';
  }
  do {
    double remainder = fmod(integer, radix);
    buffer[--integer_cursor] = digits[(int)remainder];
    integer = (integer - remainder) / radix;
  } while (integer > 0);
  if (negative) buffer[--integer_cursor] = '-';

  int64_t n = fraction_cursor - integer_cursor;
  char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  memcpy(out, buffer + integer_cursor, (size_t)n);
  out[n] = 0;
  // Digits, a point and a sign are all ASCII, so there is nothing to count.
  return tsi_str_known(out, n, n);
}

// ECMAScript Number::toString(10), spec section "Number::toString".
// Step 1 finds the shortest decimal that round-trips; steps 2+ apply the
// spec's fixed-vs-exponential formatting rules, which %g does not match.
// The digits, which are `runtime/dtoa.cpp` and the one part of this with an
// algorithm behind it. Everything below is ECMAScript's own formatting, which
// is arithmetic on the digit string and the exponent.
void tsi_shortest_digits(double x, uint64_t *significand, int32_t *exponent);

// Two digits at a time, which is the standard table every fast integer
// formatter uses. A digit at a time is a division by ten each, and a division
// is twenty cycles where a division by a hundred the compiler turns into a
// multiply is three; on a seventeen-digit significand that is the difference
// between seventeen of them and nine.
const char tsi_digit_pairs[201] =
    "00010203040506070809"
    "10111213141516171819"
    "20212223242526272829"
    "30313233343536373839"
    "40414243444546474849"
    "50515253545556575859"
    "60616263646566676869"
    "70717273747576777879"
    "80818283848586878889"
    "90919293949596979899";

// How many decimal digits `v` has, so the digits can be written backwards
// straight into where they belong rather than into a buffer and out again.
static int decimal_len(uint64_t v) {
  int n = 1;
  for (;;) {
    if (v < 10) return n;
    if (v < 100) return n + 1;
    if (v < 1000) return n + 2;
    if (v < 10000) return n + 3;
    v /= 10000;
    n += 4;
  }
}

// The decimal of `v`, most significant digit first, answering how many.
static int decimal_digits(uint64_t v, char *out) {
  int k = decimal_len(v);
  char *e = out + k;
  while (v >= 100) {
    uint32_t r = (uint32_t)(v % 100);
    v /= 100;
    e -= 2;
    memcpy(e, tsi_digit_pairs + r * 2, 2);
  }
  if (v >= 10) memcpy(e - 2, tsi_digit_pairs + v * 2, 2);
  else e[-1] = (char)('0' + (int)v);
  return k;
}

// The decimal of an unsigned, for everything outside this file that writes
// one. There were four ways to do this: the table below, a digit-at-a-time
// loop in `http.c`, a `%lld` through the C formatter in `ts_log_int`, and a
// forward declaration `json.c` wrote for itself. They are all this now, so
// what a number looks like and what it costs are decided once.
int64_t tsi_uint_to_buf(uint64_t v, char *out) { return decimal_digits(v, out); }

// `String(x)`, written into a caller's buffer and answering its length. The
// buffer needs 32 bytes: the longest of the four shapes below is a number just
// under one in millionths, which is `0.` and six zeros and seventeen digits.
//
// No allocation, because the two callers want different ones. A string wants
// a `TsString` and `JSON.stringify` wants the bytes straight into the document
// it is building, and the old shape gave the second one a string to copy out
// of and throw away once per number.
int64_t tsi_num_to_buf(double x, char *out) {
  if (isnan(x)) {
    memcpy(out, "NaN", 4);
    return 3;
  }
  if (isinf(x)) {
    const char *s = x > 0 ? "Infinity" : "-Infinity";
    size_t n = strlen(s);
    memcpy(out, s, n + 1);
    return (int64_t)n;
  }
  // Negative zero prints as zero, which is the one place the sign of a double
  // is not the sign of what it prints.
  if (x == 0) {
    memcpy(out, "0", 2);
    return 1;
  }

  int neg = signbit(x);
  double mag = neg ? -x : x;

  // An integer small enough to be exact is most of what a document holds: an
  // identifier, a count, a length. Its own digits are the answer, so it needs
  // no shortest-round-trip search and none of the four shapes below: the
  // digits go straight where they belong and that is the whole of it.
  if (mag < 1e15 && mag == (double)(int64_t)mag) {
    char *o = out;
    if (neg) *o++ = '-';
    o += decimal_digits((uint64_t)(int64_t)mag, o);
    *o = 0;
    return o - out;
  }

  char digits[32];
  uint64_t sig = 0;
  int32_t e10 = 0;
  tsi_shortest_digits(mag, &sig, &e10);
  int k = decimal_digits(sig, digits);
  // Trailing zeros belong to the exponent rather than to the digits, which is
  // what makes `k` the count the four shapes below are written against.
  while (k > 1 && digits[k - 1] == '0') {
    k--;
    e10++;
  }
  int n = k + e10;

  char *o = out;
  if (neg) *o++ = '-';
  if (k <= n && n <= 21) {
    memcpy(o, digits, (size_t)k);
    o += k;
    for (int i = 0; i < n - k; i++) *o++ = '0';
  } else if (0 < n && n <= 21) {
    memcpy(o, digits, (size_t)n);
    o += n;
    *o++ = '.';
    memcpy(o, digits + n, (size_t)(k - n));
    o += k - n;
  } else if (-6 < n && n <= 0) {
    *o++ = '0';
    *o++ = '.';
    for (int i = 0; i < -n; i++) *o++ = '0';
    memcpy(o, digits, (size_t)k);
    o += k;
  } else {
    *o++ = digits[0];
    if (k > 1) {
      *o++ = '.';
      memcpy(o, digits + 1, (size_t)(k - 1));
      o += k - 1;
    }
    // The exponent is two or three digits and went through `snprintf`, which
    // is the C formatter and a locale lookup for them. `text.c` has the table.
    int64_t e = (int64_t)n - 1;
    *o++ = 'e';
    *o++ = e >= 0 ? '+' : '-';
    o += tsi_uint_to_buf((uint64_t)(e >= 0 ? e : -e), o);
  }
  *o = 0;
  return o - out;
}

// The digits go straight into the block the string is in. Formatting into a
// buffer and copying out of it was a call to `memmove` per number, which on a
// twenty-byte copy costs more than the digits it moves.
//
// Every byte of a number's spelling is ASCII, so the UTF-16 length is the byte
// length. `tsi_str_alloc` would scan the bytes to find that out, which is a
// pass over the string with a known answer.
TsString *ts_num_to_str(double x) {
  char *b;
  TsString *s = tsi_str_inline(&b);
  s->len = tsi_num_to_buf(x, b);
  s->u16len = s->len;
  s->hash = 0;
  return s;
}

// Integers skip the shortest-round-trip search entirely, and `snprintf` with
// it: a `%lld` through the C formatter is about forty nanoseconds of locale
// lookup, output-buffer machinery and a digit at a time, where the table below
// is a handful of multiplies. This is `String(n)` for every integer a program
// prints, not a JSON path.
int64_t tsi_int_to_buf(int64_t v, char *out) {
  char *o = out;
  // Negating the most negative int64 is undefined; complementing it is not,
  // and on two's complement it is the same magnitude.
  uint64_t mag = (uint64_t)v;
  if (v < 0) {
    *o++ = '-';
    mag = ~mag + 1;
  }
  o += decimal_digits(mag, o);
  *o = 0;
  return o - out;
}

TsString *ts_int_to_str(int64_t v) {
  char *b;
  TsString *s = tsi_str_inline(&b);
  s->len = tsi_int_to_buf(v, b);
  s->u16len = s->len;
  s->hash = 0;
  return s;
}

TsString *ts_bool_to_str(int32_t b) {
  char *out;
  TsString *s = tsi_str_inline(&out);
  memcpy(out, b ? "true" : "false", b ? 5u : 6u);
  s->len = b ? 4 : 5;
  s->u16len = s->len;
  s->hash = 0;
  return s;
}

// ------------------------------------------------------- string methods
//
// Indices are UTF-8 byte offsets, not UTF-16 code units. The two agree for
// ASCII, which is what the supported subset targets; see README.

// ECMAScript's ToIntegerOrInfinity, which every index goes through before it
// is used. A C cast from a double that is NaN or outside the integer range is
// undefined, and the two architectures this targets disagree about what it
// produces: `fcvtzs` gives zero for NaN where `cvttsd2si` gives the most
// negative integer. `"hello".charCodeAt(NaN)` printed 104 on arm64 and NaN on
// x86-64 until this existed.
static int64_t to_integer(double v) {
  if (isnan(v)) return 0;
  double t = trunc(v);
  if (t <= (double)INT64_MIN) return INT64_MIN;
  if (t >= (double)INT64_MAX) return INT64_MAX;
  return (int64_t)t;
}

int64_t tsi_clamp_index(double v, int64_t len) {
  if (isnan(v)) return 0;
  double t = trunc(v);
  if (t < 0) {
    t += (double)len;
    if (t < 0) return 0;
  }
  if (t > (double)len) return len;
  return (int64_t)t;
}

/// A substring shares the parent's buffer. `data[len]` is always readable
/// (it is either the parent's next byte or its terminator), which is what
/// `tsi_cstr` below relies on to decide whether a copy is needed.
// The empty string, as a slice of anything answers it.
static TsString empty_slice = {.rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .data = ""};

TsString *tsi_str_sub(TsString *s, int64_t from, int64_t to) {
  if (to < from) to = from;
  const char *base = ts_str_flatten(s);
  int64_t n = to - from;
  // Nothing, and one ASCII character, are strings every program shares, the
  // way `s[i]` reads them: a regexp's empty group was a view per match.
  if (n == 0) return &empty_slice;
  if (n == 1 && (unsigned char)base[from] < 128) return &tsi_ascii_strs[(unsigned char)base[from]];
  TsString *v = tsi_bump_k(sizeof(TsString), TS_K_STR_HDR);
  v->pad_ = 0;
  v->rc = 1;
  v->kind = TS_STR_VIEW;
  v->len = n;
  v->data = base + from;
  v->left = s;  // the owner of `data`, kept alive for as long as the view is
  ts_str_dup(s);
  v->right = NULL;
  // An all-ASCII parent has all-ASCII slices, so the scan is skipped.
  v->u16len = (s->u16len == s->len) ? n : u16_len_of(base + from, n);
  v->hash = 0;
  return v;
}

/// A NUL-terminated view of the bytes, for the C library. Slices usually
/// already end at a terminator or at a byte that happens to be zero; one that
/// does not becomes a flat string of its own, the way a rope is flattened, so
/// the terminated copy lives exactly as long as the string the caller holds.
/// A copy handed back on the side had no owner and was never given back.
const char *tsi_cstr(TsString *s) {
  const char *d = ts_str_flatten(s);
  if (d[s->len] == 0) return d;
  if (s->kind != TS_STR_VIEW) trap("a string that owns its bytes has no terminator");
  char *buf = tsi_bump_k((size_t)s->len + 1, TS_K_STR_DATA);
  memcpy(buf, d, (size_t)s->len);
  buf[s->len] = 0;
  // `left` is cleared before the kind says flat: on a flat string it is the
  // UTF-16 index, and the owner pointer read as one is not.
  TsString *owner = s->left;
  s->left = NULL;
  s->data = buf;
  s->kind = TS_STR_FLAT;
  ts_str_drop(owner);
  return buf;
}

// UTF-16 units `from` up to `to` of a flat string, which is what every
// slicing member answers. A cut through a surrogate pair keeps the half on
// this side of it, as node does: `"😀".slice(0, 1)` is the lone high half,
// spelled in WTF-8 the way every lone surrogate here is. Taking the whole
// code point instead answered two units for a slice of one.
static TsString *char_at_byte(TsString *s, int64_t from, int64_t to);

static TsString *str_units(TsString *s, int64_t from, int64_t to) {
  if (s->u16len == s->len || from >= to) return tsi_str_sub(s, byte_at(s, from), byte_at(s, to));
  const char *d = s->data;
  int64_t first, last;
  const int64_t head = unit_seek(s, from, &first);
  const int64_t tail = unit_seek(s, to - 1, &last);
  const bool tail_adv4 = utf8_adv((unsigned char)d[tail]) == 4;
  const bool head_half = first != from;
  const bool tail_half = tail_adv4 && last == to - 1;
  const int64_t mid_from = head_half ? head + 4 : head;
  const int64_t mid_to = tail_half ? tail : tail + utf8_adv((unsigned char)d[tail]);
  if (!head_half && !tail_half) return char_at_byte(s, mid_from, mid_to);
  const int64_t mid = mid_to > mid_from ? mid_to - mid_from : 0;
  const int64_t n = mid + (head_half ? 3 : 0) + (tail_half ? 3 : 0);
  char *out = bump((size_t)n + 1);
  int64_t o = 0;
  if (head_half) {
    const uint32_t cp = tsi_utf8_decode(d + head, 4) - 0x10000;
    const uint32_t unit = 0xDC00 + (cp & 0x3FF);
    out[o++] = (char)(0xE0 | (unit >> 12));
    out[o++] = (char)(0x80 | ((unit >> 6) & 0x3F));
    out[o++] = (char)(0x80 | (unit & 0x3F));
  }
  if (mid) memcpy(out + o, d + mid_from, (size_t)mid);
  o += mid;
  if (tail_half) {
    const uint32_t cp = tsi_utf8_decode(d + tail, 4) - 0x10000;
    const uint32_t unit = 0xD800 + (cp >> 10);
    out[o++] = (char)(0xE0 | (unit >> 12));
    out[o++] = (char)(0x80 | ((unit >> 6) & 0x3F));
    out[o++] = (char)(0x80 | (unit & 0x3F));
  }
  out[o] = 0;
  return tsi_str_known(out, o, to - from);
}

TsString *ts_str_slice(TsString *s, double a, double b, int32_t has_b) {
  ts_str_flatten(s);
  int64_t from = tsi_clamp_index(a, s->u16len);
  int64_t to = has_b ? tsi_clamp_index(b, s->u16len) : s->u16len;
  return str_units(s, from, to);
}

// `String.prototype.substr`, which Annex B keeps and which is not `slice`: the
// second argument is a length rather than an end, and a negative start counts
// back from the end rather than clamping to it.
TsString *ts_str_substr(TsString *s, double from, double count, int32_t has_count) {
  ts_str_flatten(s);
  int64_t len = s->u16len;
  int64_t start = to_integer(from);
  if (start < 0) {
    start += len;
    if (start < 0) start = 0;
  } else if (start > len) {
    start = len;
  }
  int64_t n = has_count ? to_integer(count) : len - start;
  if (n < 0) n = 0;
  if (n > len - start) n = len - start;
  return str_units(s, start, start + n);
}

TsString *ts_str_substring(TsString *s, double a, double b, int32_t has_b) {
  ts_str_flatten(s);
  int64_t from = tsi_clamp_index(a < 0 ? 0 : a, s->u16len);
  int64_t to = has_b ? tsi_clamp_index(b < 0 ? 0 : b, s->u16len) : s->u16len;
  if (from > to) {
    int64_t t = from;
    from = to;
    to = t;
  }
  return str_units(s, from, to);
}

/// Searching byte by byte with `memcmp` costs a call per position. Anchoring
/// on the needle's first byte with `memchr` lets the C library use its vector
/// path, which is most of the difference on multi-megabyte inputs.
int64_t tsi_find_sub(const char *h, int64_t hn, const char *n, int64_t nn,
                     int64_t from) {
  if (nn == 0) return from <= hn ? from : hn;
  if (from < 0) from = 0;
  while (from + nn <= hn) {
    const char *hit = memchr(h + from, n[0], (size_t)(hn - from - nn + 1));
    if (!hit) return -1;
    int64_t i = hit - h;
    if (nn == 1 || memcmp(h + i + 1, n + 1, (size_t)(nn - 1)) == 0) return i;
    from = i + 1;
  }
  return -1;
}

int64_t ts_str_index_of(TsString *s, TsString *n, int64_t from) {
  const char *d = ts_str_flatten(s);
  // An all-ASCII subject and a one-byte needle, which is what walking lines is
  // and what almost every `indexOf` in real code is. There a UTF-16 index and a
  // byte offset are the same number, so the two conversions either side of the
  // search have nothing to do, and the whole of the call is one `memchr`.
  //
  // Measured against the same walk written in C over a 26 MB corpus: 7.0 ms
  // through the general path and 2.8 ms for the `memchr` alone, so four of
  // every seven milliseconds were the conversions and the second flatten rather
  // than the search. This is what closes that.
  if (s->u16len == s->len && n->len == 1) {
    int64_t f = from < 0 ? 0 : from;
    if (f >= s->len) return -1;
    const char *hit = memchr(d + f, ts_str_flatten(n)[0], (size_t)(s->len - f));
    return hit ? (int64_t)(hit - d) : -1;
  }
  int64_t f = byte_at(s, tsi_clamp_index((double)(from < 0 ? 0 : from), s->u16len));
  int64_t at = tsi_find_sub(d, s->len, ts_str_flatten(n), n->len, f);
  return at < 0 ? -1 : u16_at(s, at);
}

// Anchored on the needle's first byte, the way `tsi_find_sub` anchors going
// forwards. What was here called `memcmp` at every position, so searching a
// hundred-byte header for a one-byte needle was a hundred calls into the C
// library to compare one byte each; it was 19% of the string benchmark.
// The position is where the match may start, so the search begins there and
// walks back. `NaN` means the end, which is what leaving it off gives too.
int64_t ts_str_last_index_of(TsString *s, TsString *n, double at) {
  const char *h = ts_str_flatten(s);
  const char *nd = ts_str_flatten(n);
  int64_t start = s->len - n->len;
  if (!isnan(at)) {
    int64_t from = byte_at(s, tsi_clamp_index(at < 0 ? 0 : at, s->u16len));
    if (from < start) start = from;
  }
  if (n->len == 0) return isnan(at) ? s->u16len : u16_at(s, start < 0 ? 0 : start);
  if (n->len > s->len) return -1;
  char first = nd[0];
  for (int64_t i = start; i >= 0; i--) {
    if (h[i] != first) continue;
    if (n->len == 1 || memcmp(h + i + 1, nd + 1, (size_t)n->len - 1) == 0)
      return u16_at(s, i);
  }
  return -1;
}

// The three predicates take a position, which is measured in UTF-16 code
// units like every other index here. Leaving it off is the start for the first
// two and the length for `endsWith`, which is what makes `s.endsWith(p)` the
// same question as `s.endsWith(p, s.length)`.
int32_t ts_str_starts_with(TsString *s, TsString *p, double at) {
  ts_str_flatten(s);
  int64_t from = byte_at(s, tsi_clamp_index(at < 0 ? 0 : at, s->u16len));
  return s->len - from >= p->len &&
         tsi_bytes_eq(s->data + from, ts_str_flatten(p), (size_t)p->len);
}

int32_t ts_str_ends_with(TsString *s, TsString *p, double end, int32_t has_end) {
  ts_str_flatten(s);
  int64_t stop =
      has_end ? byte_at(s, tsi_clamp_index(end < 0 ? 0 : end, s->u16len)) : s->len;
  return stop >= p->len &&
         tsi_bytes_eq(s->data + stop - p->len, ts_str_flatten(p), (size_t)p->len);
}

int32_t ts_str_includes(TsString *s, TsString *n, double at) {
  ts_str_flatten(s);
  int64_t from = byte_at(s, tsi_clamp_index(at < 0 ? 0 : at, s->u16len));
  return tsi_find_sub(s->data, s->len, ts_str_flatten(n), n->len, from) >= 0;
}

uint32_t tsi_utf8_decode(const char *d, int adv) {
  switch (adv) {
    case 1: return (unsigned char)d[0];
    case 2: return ((uint32_t)(unsigned char)d[0] & 0x1Fu) << 6 | ((uint32_t)(unsigned char)d[1] & 0x3Fu);
    case 3:
      return ((uint32_t)(unsigned char)d[0] & 0x0Fu) << 12 | ((uint32_t)(unsigned char)d[1] & 0x3Fu) << 6 |
             ((unsigned char)d[2] & 0x3F);
    default:
      return ((uint32_t)(unsigned char)d[0] & 0x07u) << 18 | ((uint32_t)(unsigned char)d[1] & 0x3Fu) << 12 |
             ((uint32_t)(unsigned char)d[2] & 0x3Fu) << 6 | ((uint32_t)(unsigned char)d[3] & 0x3Fu);
  }
}

int tsi_utf8_encode(uint32_t cp, char *out) {
  if (cp < 0x80) { out[0] = (char)cp; return 1; }
  if (cp < 0x800) {
    out[0] = (char)(0xC0 | (cp >> 6));
    out[1] = (char)(0x80 | (cp & 0x3F));
    return 2;
  }
  if (cp < 0x10000) {
    out[0] = (char)(0xE0 | (cp >> 12));
    out[1] = (char)(0x80 | ((cp >> 6) & 0x3F));
    out[2] = (char)(0x80 | (cp & 0x3F));
    return 3;
  }
  out[0] = (char)(0xF0 | (cp >> 18));
  out[1] = (char)(0x80 | ((cp >> 12) & 0x3F));
  out[2] = (char)(0x80 | ((cp >> 6) & 0x3F));
  out[3] = (char)(0x80 | (cp & 0x3F));
  return 4;
}

// Unicode SpecialCasing: the code points whose uppercase form is more than
// one code point. `towupper` cannot express these because it maps one wide
// character to one wide character, so they are handled from a table first.
// The polytonic Greek iota-subscript block (U+1F80..U+1FFC) is not included;
// see README.
static const struct {
  uint32_t cp;
  uint32_t up[3];
} special_upper[] = {
    {0x00DF, {0x0053, 0x0053, 0}},        // sharp s
    {0x0149, {0x02BC, 0x004E, 0}},
    {0x01F0, {0x004A, 0x030C, 0}},
    {0x0390, {0x0399, 0x0308, 0x0301}},
    {0x03B0, {0x03A5, 0x0308, 0x0301}},
    {0x0587, {0x0535, 0x0552, 0}},
    {0x1E96, {0x0048, 0x0331, 0}},
    {0x1E97, {0x0054, 0x0308, 0}},
    {0x1E98, {0x0057, 0x030A, 0}},
    {0x1E99, {0x0059, 0x030A, 0}},
    {0x1E9A, {0x0041, 0x02BE, 0}},
    {0x1F50, {0x03A5, 0x0313, 0}},
    {0x1F52, {0x03A5, 0x0313, 0x0300}},
    {0x1F54, {0x03A5, 0x0313, 0x0301}},
    {0x1F56, {0x03A5, 0x0313, 0x0342}},
    {0xFB00, {0x0046, 0x0046, 0}},
    {0xFB01, {0x0046, 0x0049, 0}},
    {0xFB02, {0x0046, 0x004C, 0}},
    {0xFB03, {0x0046, 0x0046, 0x0049}},
    {0xFB04, {0x0046, 0x0046, 0x004C}},
    {0xFB05, {0x0053, 0x0054, 0}},
    {0xFB06, {0x0053, 0x0054, 0}},
    {0xFB13, {0x0544, 0x0546, 0}},
    {0xFB14, {0x0544, 0x0535, 0}},
    {0xFB15, {0x0544, 0x053B, 0}},
    {0xFB16, {0x054E, 0x0546, 0}},
    {0xFB17, {0x0544, 0x053D, 0}},
};

static const uint32_t *special_upper_of(uint32_t cp) {
  for (size_t i = 0; i < sizeof special_upper / sizeof special_upper[0]; i++)
    if (special_upper[i].cp == cp) return special_upper[i].up;
  return NULL;
}

// Case in ASCII is one bit, and which bytes own it is arithmetic: a byte is a
// letter of the wrong case when it is at or above the low end of the range and
// below the high end, and both comparisons are a carry out of bit seven. So a
// word of eight goes over at once with no table and no branch.
//
// The C library's `toupper` is what was here, and on a string that is already
// known to be ASCII it is a call through the dynamic linker into locale tables
// per byte. It was 29% of the string benchmark.
#define TS_SWAR_ONES 0x0101010101010101ULL
#define TS_SWAR_HIGH 0x8080808080808080ULL

static inline uint64_t swar_case(uint64_t w, int up) {
  // `lo` is 0x80 minus the first character of the range, `hi` 0x80 minus one
  // past its last, so the two additions put bit seven of a lane at one exactly
  // when the byte is inside.
  uint64_t lo = (up ? 0x1FULL : 0x3FULL) * TS_SWAR_ONES;   // 0x80 - 'a' / 'A'
  uint64_t hi = (up ? 0x05ULL : 0x25ULL) * TS_SWAR_ONES;   // 0x80 - 'z' - 1
  uint64_t in = (w + lo) & ~(w + hi) & TS_SWAR_HIGH;
  // Bit seven down to bit five is the 0x20 that separates the two cases.
  return up ? w - (in >> 2) : w + (in >> 2);
}

/// Case mapping goes through the C library's wide-character tables, so
/// accented Latin, Greek and Cyrillic map the way JavaScript maps them rather
/// than being left alone by a byte-wise `toupper`.
static TsString *map_case(TsString *s, int up) {
  const char *d = ts_str_flatten(s);
  if (s->u16len == s->len) {  // ASCII fast path
    char *buf = bump((size_t)s->len + 1);
    int64_t i = 0;
    for (; s->len - i >= 8; i += 8) {
      uint64_t w;
      memcpy(&w, d + i, 8);
      w = swar_case(w, up);
      memcpy(buf + i, &w, 8);
    }
    for (; i < s->len; i++) {
      unsigned char c = (unsigned char)d[i];
      unsigned char lo = up ? 'a' : 'A', hi = up ? 'z' : 'Z';
      buf[i] = (char)(c >= lo && c <= hi ? (up ? c - 32 : c + 32) : c);
    }
    buf[s->len] = 0;
    return tsi_str_known(buf, s->len, s->len);
  }
  char *buf = bump((size_t)s->len * 4 + 8);
  int64_t n = 0, u16 = 0;
  for (int64_t i = 0; i < s->len;) {
    int adv = utf8_adv((unsigned char)d[i]);
    uint32_t cp = tsi_utf8_decode(d + i, adv);
    const uint32_t *sp = up ? special_upper_of(cp) : NULL;
    if (sp) {
      for (int k = 0; k < 3 && sp[k]; k++) {
        n += tsi_utf8_encode(sp[k], buf + n);
        u16 += sp[k] > 0xFFFF ? 2 : 1;
      }
    } else {
      wint_t m = up ? towupper((wint_t)cp) : towlower((wint_t)cp);
      n += tsi_utf8_encode((uint32_t)m, buf + n);
      u16 += (uint32_t)m > 0xFFFF ? 2 : 1;
    }
    i += adv;
  }
  buf[n] = 0;
  // Counted while encoding, because a code point's width in UTF-16 is what
  // decides where it was written; scanning the result asks the same question
  // a second time.
  //
  // The buffer is the worst case, four bytes for one, and the answer is nearly
  // always shorter, so it goes back as the block it was rather than as the
  // string's length.
  return tsi_str_from_buf(buf, (size_t)s->len * 4 + 8, n, u16);
}

TsString *ts_str_upper(TsString *s) { return map_case(s, 1); }
TsString *ts_str_lower(TsString *s) { return map_case(s, 0); }

static int is_ws(unsigned char c) { return c == ' ' || (c >= 9 && c <= 13); }

TsString *ts_str_trim(TsString *s, int32_t start, int32_t end) {
  const char *d = ts_str_flatten(s);
  int64_t a = 0, b = s->len;
  if (start)
    while (a < b && is_ws((unsigned char)d[a])) a++;
  if (end)
    while (b > a && is_ws((unsigned char)d[b - 1])) b--;
  return tsi_str_sub(s, a, b);
}

TsString *ts_str_repeat(TsString *s, double n) {
  int64_t k = to_integer(n);
  if (k < 0 || isinf(n)) tsi_throw_named("RangeError", "Invalid count value");
  if (k == 0 || s->len == 0) return ts_str_new_lit("");
  if (k == 1) { ts_str_dup(s); return s; }
  if (k > (INT64_MAX - 1) / s->len) {
    tsi_throw_named("RangeError", "Invalid string length");
  }
  int64_t total = s->len * k;
  char *buf = bump((size_t)total + 1);
  memcpy(buf, ts_str_flatten(s), (size_t)s->len);
  // Each copy doubles the completed prefix. The last copy consumes only
  // the remaining bytes, so source and destination never overlap.
  for (int64_t filled = s->len; filled < total;) {
    int64_t count = filled < total - filled ? filled : total - filled;
    memcpy(buf + filled, buf, (size_t)count);
    filled += count;
  }
  buf[total] = 0;
  // A string that begins with a low surrogate and ends with a high one makes
  // a pair at every seam.
  if (str_starts_low(s) && str_ends_high(s)) {
    const int64_t len = tsi_wtf8_canon(buf, total);
    buf[len] = 0;
    return tsi_str_from_buf(buf, (size_t)total + 1, len, s->u16len * k);
  }
  return tsi_str_known(buf, total, s->u16len * k);
}

static inline int tsi_wtf8_encode(uint32_t cp, char *o);

/// Pads to a target measured in UTF-16 code units, repeating whole code
/// points from the pad string rather than raw bytes.
TsString *ts_str_pad(TsString *s, double target, TsString *pad, int32_t at_start) {
  ts_str_flatten(s);
  ts_str_flatten(pad);
  int64_t want = to_integer(target);
  if (want <= s->u16len || pad->len == 0) {
    ts_str_dup(s);
    return s;
  }
  int64_t fill = want - s->u16len;
  if (fill > INT64_MAX / 4 - 2) trap("padded string is too long");
  char *fillbuf = bump((size_t)(fill + 2) * 4);
  int64_t fn = 0, produced = 0, pi = 0;
  while (produced < fill) {
    int adv = utf8_adv((unsigned char)pad->data[pi]);
    int64_t units = adv == 4 ? 2 : 1;
    // The fill is code units, so one short of a pair takes its high half,
    // which is what a page's padding ends with.
    if (produced + units > fill) {
      const unsigned char *q = (const unsigned char *)pad->data + pi;
      const uint32_t cp = (uint32_t)(q[0] & 0x07) << 18 | (uint32_t)(q[1] & 0x3F) << 12 |
                          (uint32_t)(q[2] & 0x3F) << 6 | (uint32_t)(q[3] & 0x3F);
      fn += tsi_wtf8_encode(0xD800 + ((cp - 0x10000) >> 10), fillbuf + fn);
      produced++;
      break;
    }
    memcpy(fillbuf + fn, pad->data + pi, (size_t)adv);
    fn += adv;
    produced += units;
    pi += adv;
    if (pi >= pad->len) pi = 0;
  }
  int64_t total = s->len + fn;
  char *buf = bump((size_t)total + 1);
  if (at_start) {
    memcpy(buf, fillbuf, (size_t)fn);
    memcpy(buf + fn, s->data, (size_t)s->len);
  } else {
    memcpy(buf, s->data, (size_t)s->len);
    memcpy(buf + s->len, fillbuf, (size_t)fn);
  }
  buf[total] = 0;
  tsi_bump_free(fillbuf, (size_t)(fill + 2) * 4);
  // The pad repeated can meet itself, and the fill meets the string, and
  // either seam may be the two halves of a pair.
  const int64_t len = tsi_wtf8_canon(buf, total);
  buf[len] = 0;
  return tsi_str_from_buf(buf, (size_t)total + 1, len, s->u16len + produced);
}

/// Two passes: count the matches to size the result exactly, then fill it.
/// Growing byte by byte made this quadratic on large inputs.
TsString *ts_str_replace(TsString *s, TsString *from, TsString *to, int32_t all) {
  const char *h = ts_str_flatten(s);
  const char *f = ts_str_flatten(from);
  const char *t = ts_str_flatten(to);
  if (from->len == 0 || from->len > s->len) {
    ts_str_dup(s);
    return s;
  }

  // Where the matches are, found once. The count has to be known before the
  // result can be sized, and searching again to copy meant every occurrence
  // was located twice. Past what the frame holds the positions spill to the
  // allocator rather than the search running a second time.
  int64_t small[32];
  int64_t *at = small;
  int64_t cap = (int64_t)(sizeof small / sizeof small[0]);
  int64_t hits = 0;
  for (int64_t i = 0; i + from->len <= s->len;) {
    int64_t k = tsi_find_sub(h, s->len, f, from->len, i);
    if (k < 0) break;
    if (hits == cap) {
      int64_t *grown = bump((size_t)cap * 2 * sizeof(int64_t));
      memcpy(grown, at, (size_t)cap * sizeof(int64_t));
      at = grown;
      cap *= 2;
    }
    at[hits++] = k;
    i = k + from->len;
    if (!all) break;
  }
  if (hits == 0) {
    ts_str_dup(s);
    return s;
  }

  int64_t total = s->len + hits * (to->len - from->len);
  char *buf = bump((size_t)total + 1);
  int64_t n = 0, i = 0;
  for (int64_t k = 0; k < hits; k++) {
    memcpy(buf + n, h + i, (size_t)(at[k] - i));
    n += at[k] - i;
    memcpy(buf + n, t, (size_t)to->len);
    n += to->len;
    i = at[k] + from->len;
  }
  memcpy(buf + n, h + i, (size_t)(s->len - i));
  n += s->len - i;
  // A replacement meets what is either side of it, and either seam may be the
  // two halves of a pair.
  const int64_t len = tsi_wtf8_canon(buf, n);
  buf[len] = 0;
  // What went in less what came out, so the result needs no scan of its own.
  return tsi_str_from_buf(buf, (size_t)total + 1, len, s->u16len + hits * (to->u16len - from->u16len));
}

/// The UTF-16 code unit at `i`, including the surrogate halves of an
/// astral code point.
// The code point covering UTF-16 index `k`, and which half of a surrogate pair
// `k` names. `pair` is 0 for a code point that is one unit, 1 for the first
// unit of a pair and 2 for the second, which is the whole difference between
// `charCodeAt` and `codePointAt`: one wants the unit and the other wants the
// code point, and they only disagree outside the basic plane.
//
// Answers zero when `k` is outside the string.
static int code_point_at(TsString *s, int64_t k, uint32_t *cp, int *pair) {
  ts_str_flatten(s);
  *pair = 0;
  if (k < 0 || k >= s->u16len) return 0;
  const char *d = s->data;
  if (s->u16len == s->len) {
    *cp = (unsigned char)d[k];
    return 1;
  }
  int64_t u;
  const int64_t b = unit_seek(s, k, &u);
  const int adv = utf8_adv((unsigned char)d[b]);
  *cp = tsi_utf8_decode(d + b, adv);
  if (adv == 4) *pair = k == u ? 1 : 2;
  return 1;
}

// `undefined` outside the string, which is what the lib types it as and what
// makes it different from `charCodeAt`, whose answer there is NaN.
double ts_str_code_point_at(TsString *s, double i) {
  uint32_t cp;
  int pair;
  if (!code_point_at(s, to_integer(i), &cp, &pair)) return tsi_opt_num_absent();
  // Landing on the second half of a pair answers that half, exactly as
  // `charCodeAt` would: only the first half names the whole code point.
  return pair == 2 ? (double)(0xDC00u + ((cp - 0x10000u) & 0x3FFu)) : (double)cp;
}

double ts_str_char_code_at(TsString *s, double i) {
  ts_str_flatten(s);
  int64_t k = to_integer(i);
  if (k < 0 || k >= s->u16len) return TS_NAN;
  if (s->u16len == s->len) return (double)(unsigned char)s->data[k];
  uint32_t cp;
  int pair;
  code_point_at(s, k, &cp, &pair);
  if (pair) {
    cp -= 0x10000;
    return (double)(pair == 1 ? 0xD800 + (cp >> 10) : 0xDC00 + (cp & 0x3FF));
  }
  return (double)cp;
}

TsString *ts_str_char_at(TsString *s, double i) {
  ts_str_flatten(s);
  int64_t k = to_integer(i);
  if (k < 0 || k >= s->u16len) {
    // The terminator matters: `tsi_cstr` reads the byte past the length to
    // decide whether it has to copy, and `bump` does not zero what it hands
    // back.
    char *b = bump(1);
    b[0] = 0;
    return tsi_str_known(b, 0, 0);
  }
  return str_units(s, k, k + 1);
}

// `String.prototype.at`, which is not `charAt`.
//
// A negative index counts back from the end, and an index outside the string
// is `undefined` rather than the empty string. The two shared a helper under a
// comment saying neither could be reached with a negative index, and
// `"Hello".at(-1)` is exactly that: it answered "" where node answers "o".
// The one-character strings, built once at startup.
//
// Indexing a string answers one of these for anything below 128, which is
// nearly every character a program looks at. Each is persistent, so taking a
// reference to one and letting it go are both nothing, and a loop over a
// string allocates nothing at all. Without it every `s[i]` was an allocation
// and a release: four times bun over a scan, where the same loop with the
// table is level with it. V8 keeps the same table for the same reason.
static char ascii_bytes[256];
// Not static: the emitter indexes this table directly, which is what lets
// `s[i]` be a load rather than a call. `runtime/text.h` declares it and
// `abi-check` holds the layout the emitter indexes it by.
TsString tsi_ascii_strs[128];

void tsi_ascii_init(void) {
  for (int i = 0; i < 128; i++) {
    ascii_bytes[i * 2] = (char)i;
    ascii_bytes[i * 2 + 1] = 0;
    tsi_ascii_strs[i].rc = TS_RC_PERSISTENT;
    tsi_ascii_strs[i].kind = TS_STR_FLAT;
    tsi_ascii_strs[i].len = 1;
    tsi_ascii_strs[i].u16len = 1;
    tsi_ascii_strs[i].data = &ascii_bytes[i * 2];
    tsi_ascii_strs[i].left = NULL;
    tsi_ascii_strs[i].right = NULL;
  }
}

// The character at a byte offset, where it is one byte, as the shared string
// for it. Anything wider is a substring like any other.
static TsString *char_at_byte(TsString *s, int64_t from, int64_t to) {
  if (to - from == 1) {
    unsigned char c = (unsigned char)s->data[from];
    if (c < 128) return &tsi_ascii_strs[c];
  }
  return tsi_str_sub(s, from, to);
}

// `s[i]`, which is `at` without the wrap: a negative index is not the end of
// the string, it is nothing, and that is the whole difference between the two.
TsString *ts_str_index(TsString *s, double i) {
  // The whole of it for a string that is already flat and all ASCII, which is
  // what a scan walks: the index is the byte offset, so there is no flatten,
  // no walk to find the offset, and the character is a shared string rather
  // than an allocation. Four calls per character became none, and a scan went
  // from four times bun to level with it.
  int64_t k = (int64_t)i;
  if ((double)k == i && s->data && s->len == s->u16len) {
    if (k < 0 || k >= s->len) return NULL;
    unsigned char c = (unsigned char)s->data[k];
    if (c < 128) return &tsi_ascii_strs[c];
  }
  ts_str_flatten(s);
  k = to_integer(i);
  if (k < 0 || k >= s->u16len) return NULL;
  if (s->len == s->u16len) return char_at_byte(s, k, k + 1);
  return str_units(s, k, k + 1);
}

TsString *ts_str_at(TsString *s, double i) {
  ts_str_flatten(s);
  int64_t k = to_integer(i);
  if (k < 0) k += s->u16len;
  if (k < 0 || k >= s->u16len) return NULL;
  if (s->len == s->u16len) return char_at_byte(s, k, k + 1);
  return str_units(s, k, k + 1);
}

// UTF-8, and an unpaired surrogate in the three bytes the same arithmetic
// gives it, which is WTF-8: a JavaScript string is code units, and one of them
// on its own is a value a program can hold and ask about.
static inline int tsi_wtf8_encode(uint32_t cp, char *o) {
  if (cp < 0xD800 || cp > 0xDFFF) return tsi_utf8_encode(cp, o);
  o[0] = (char)0xED;
  o[1] = (char)(0x80 | ((cp >> 6) & 0x3F));
  o[2] = (char)(0x80 | (cp & 0x3F));
  return 3;
}

// `String.fromCharCode`, over the UTF-16 code units an array holds.
//
// What was here handled one code unit and wrote it as one byte, so anything
// above U+007F was truncated and a surrogate pair could not be spelled at all.
// It was also unreachable, under a comment saying the missing half was one
// line. A code unit is sixteen bits and a pair of surrogates is one code
// point, which is the whole of what this has to get right.
TsString *ts_str_from_char_code(TsArray *a) {
  int64_t n = a ? a->len : 0;
  // Four bytes is the most any code point takes, and a lone surrogate becomes
  // the replacement character, which is three.
  char *buf = bump((size_t)n * 4 + 1);
  char *o = buf;
  int64_t u16 = 0;
  for (int64_t i = 0; i < n; i++) {
    double d;
    memcpy(&d, a->data + i * 8, sizeof d);
    uint32_t unit = (uint32_t)(int64_t)fmod(trunc(isnan(d) ? 0 : d), 65536.0) & 0xFFFFu;
    uint32_t cp = unit;
    // A high surrogate followed by a low one is one code point; either alone
    // is not, and the standard leaves it as an unpaired surrogate, which this
    // runtime holds as UTF-8 cannot and so writes as U+FFFD.
    if (unit >= 0xD800 && unit <= 0xDBFF && i + 1 < n) {
      double nd;
      memcpy(&nd, a->data + (i + 1) * 8, sizeof nd);
      uint32_t low = (uint32_t)(int64_t)fmod(trunc(isnan(nd) ? 0 : nd), 65536.0) & 0xFFFFu;
      if (low >= 0xDC00 && low <= 0xDFFF) {
        cp = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
        i++;
        u16++;
      }
    }
    o += tsi_wtf8_encode(cp, o);
    u16++;
  }
  *o = 0;
  return tsi_str_from_buf(buf, (size_t)n * 4 + 1, o - buf, u16);
}

// `String.fromCodePoint`, which takes code points rather than code units, so
// nothing here pairs and anything outside the range is an error rather than a
// replacement.
TsString *ts_str_from_code_point(TsArray *a) {
  int64_t n = a ? a->len : 0;
  char *buf = bump((size_t)n * 4 + 1);
  char *o = buf;
  int64_t u16 = 0;
  for (int64_t i = 0; i < n; i++) {
    double d;
    memcpy(&d, a->data + i * 8, sizeof d);
    if (isnan(d) || d != trunc(d) || d < 0 || d > 0x10FFFF) {
      trap("String.fromCodePoint needs an integer code point");
    }
    uint32_t cp = (uint32_t)d;
    u16 += cp > 0xFFFF ? 2 : 1;
    o += tsi_wtf8_encode(cp, o);
  }
  *o = 0;
  return tsi_str_from_buf(buf, (size_t)n * 4 + 1, o - buf, u16);
}

// A string literal that holds an unpaired surrogate, which the parser cannot
// hand over as UTF-8 and so spells: U+FFFD and then the code unit's four hex
// digits, with `fffd` for a U+FFFD the program really wrote. What comes back
// is the string the literal means, the code unit in the three bytes `split("")`
// already makes one of.
TsString *ts_str_lone(TsString *spelled) {
  const unsigned char *p = (const unsigned char *)tsi_bytes(spelled);
  const unsigned char *end = p + spelled->len;
  char *buf = bump((size_t)spelled->len + 1);
  char *o = buf;
  int64_t u16 = 0;
  while (p < end) {
    if (end - p >= 7 && p[0] == 0xEF && p[1] == 0xBF && p[2] == 0xBD) {
      uint32_t unit = 0;
      for (int i = 3; i < 7; i++) {
        unsigned char c = p[i];
        unit = unit << 4 | (uint32_t)(c <= '9' ? c - '0' : (c | 0x20) - 'a' + 10);
      }
      o += tsi_wtf8_encode(unit, o);
      u16++;
      p += 7;
      continue;
    }
    int n = utf8_adv(*p);
    if (n > end - p) n = (int)(end - p);
    u16 += n == 4 ? 2 : 1;
    memcpy(o, p, (size_t)n);
    o += n;
    p += n;
  }
  *o = 0;
  return tsi_str_from_buf(buf, (size_t)spelled->len + 1, o - buf, u16);
}

void ts_str_require_implicit(int32_t symbol) {
  if (symbol) tsi_throw_named("TypeError", "Cannot convert a Symbol value to a string");
}

// Strings can contain WTF-8 surrogate code units (for example split(""))
// as well as ordinary UTF-8. Locate a lone surrogate without allocating.
static int64_t lone_surrogate(const char *data, int64_t len, int64_t from) {
  for (int64_t i = from; i + 2 < len; i++) {
    const char *hit = memchr(data + i, 0xED, (size_t)(len - 2 - i));
    if (!hit) return -1;
    i = hit - data;
    const unsigned char *p = (const unsigned char *)data + i;
    if (p[1] < 0xA0 || p[1] > 0xBF) continue;
    // A high followed by a low is a valid UTF-16 pair even if the rope
    // stored the two code units separately instead of a four-byte scalar.
    if (p[1] < 0xB0 && i + 5 < len && p[3] == 0xED && p[4] >= 0xB0 && p[4] <= 0xBF) {
      i += 5;
      continue;
    }
    return i;
  }
  return -1;
}

const char *tsi_utf8(TsString *s) {
  const char *d = tsi_bytes(s);
  if (!memchr(d, 0xED, (size_t)s->len) || lone_surrogate(d, s->len, 0) < 0) return d;
  // A string two threads hold may be asked by both; the first copy made is
  // the one kept.
  TsString *kept = __atomic_load_n(&s->right, __ATOMIC_ACQUIRE);
  if (!kept) {
    TsString *made = ts_str_to_well_formed(s);
    if (__atomic_compare_exchange_n(&s->right, &kept, made, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
      kept = made;
    } else {
      ts_str_drop(made);
    }
  }
  return kept->data;
}

int32_t ts_str_is_well_formed(TsString *s) {
  return lone_surrogate(ts_str_flatten(s), s->len, 0) < 0;
}

TsString *ts_str_to_well_formed(TsString *s) {
  const char *data = ts_str_flatten(s);
  int64_t at = lone_surrogate(data, s->len, 0);
  if (at < 0) {
    ts_str_dup(s);
    return s;
  }
  char *out = bump((size_t)s->len + 1);
  memcpy(out, data, (size_t)s->len + 1);
  do {
    // A surrogate and U+FFFD both occupy three bytes and one code unit.
    out[at] = (char)0xEF;
    out[at + 1] = (char)0xBF;
    out[at + 2] = (char)0xBD;
    at = lone_surrogate(data, s->len, at + 3);
  } while (at >= 0);
  return tsi_str_known(out, s->len, s->u16len);
}

int32_t ts_str_cmp(TsString *a, TsString *b) {
  int64_t n = a->len < b->len ? a->len : b->len;
  int r = memcmp(ts_str_flatten(a), ts_str_flatten(b), (size_t)n);
  if (r) return r < 0 ? -1 : 1;
  return a->len == b->len ? 0 : (a->len < b->len ? -1 : 1);
}

// ------------------------------------------------- decimal to double
//
// The inverse of `tsi_shortest_digits`, and the reason `strtod` is not on any
// path that matters. Eisel-Lemire: the significand and the power of ten go
// through one 64x64 multiply against a table of the truncated 128-bit powers
// of five, and what comes out is the correctly rounded double. Daniel
// Lemire's "Number Parsing at a Gigabyte per Second" is the paper; Rust's own
// float parser, simdjson and fast_float are all this algorithm.
//
// What it replaced was `strtod`, which on a table of readings was a fifth of
// the parse and brought `localeconv` with it, the decimal point being the
// locale's business and never JSON's.
//
// A significand of more than nineteen digits does not fit the sixty-four bits
// this works in. Those are answered by running it twice, over the truncation
// and over the truncation plus one: where the two agree the answer is between
// them and so is theirs, and where they do not this says so and the caller
// falls back. `runtime/tests/dec2flt.c` holds the whole of it against
// `strtod` over the corners and a few million random values.

// 5^q as 128 bits, for q in [-342, 308], two words each with the high one
// first because that is the order the multiply wants them in.
//
// A positive power is exact where it fits and truncated where it does not. A
// negative one is rounded *up*, which is what makes the product an
// over-estimate whose error the check below can bound; truncating those
// instead answers `60556948293247435e-1` as the double below the halfway
// point rather than the one above it, which is one value in a few million and
// exactly the kind of thing `runtime/tests/dec2flt_test.c` exists to catch.
// The generator is fast_float's and the table is entry-for-entry the one in
// Rust's own `core::num::dec2flt`.
static const uint64_t TSI_POW5[(308 + 342 + 1) * 2] = {
    0xeef453d6923bd65aULL, 0x113faa2906a13b3fULL, 0x9558b4661b6565f8ULL, 0x4ac7ca59a424c507ULL,
    0xbaaee17fa23ebf76ULL, 0x5d79bcf00d2df649ULL, 0xe95a99df8ace6f53ULL, 0xf4d82c2c107973dcULL,
    0x91d8a02bb6c10594ULL, 0x79071b9b8a4be869ULL, 0xb64ec836a47146f9ULL, 0x9748e2826cdee284ULL,
    0xe3e27a444d8d98b7ULL, 0xfd1b1b2308169b25ULL, 0x8e6d8c6ab0787f72ULL, 0xfe30f0f5e50e20f7ULL,
    0xb208ef855c969f4fULL, 0xbdbd2d335e51a935ULL, 0xde8b2b66b3bc4723ULL, 0xad2c788035e61382ULL,
    0x8b16fb203055ac76ULL, 0x4c3bcb5021afcc31ULL, 0xaddcb9e83c6b1793ULL, 0xdf4abe242a1bbf3dULL,
    0xd953e8624b85dd78ULL, 0xd71d6dad34a2af0dULL, 0x87d4713d6f33aa6bULL, 0x8672648c40e5ad68ULL,
    0xa9c98d8ccb009506ULL, 0x680efdaf511f18c2ULL, 0xd43bf0effdc0ba48ULL, 0x0212bd1b2566def2ULL,
    0x84a57695fe98746dULL, 0x014bb630f7604b57ULL, 0xa5ced43b7e3e9188ULL, 0x419ea3bd35385e2dULL,
    0xcf42894a5dce35eaULL, 0x52064cac828675b9ULL, 0x818995ce7aa0e1b2ULL, 0x7343efebd1940993ULL,
    0xa1ebfb4219491a1fULL, 0x1014ebe6c5f90bf8ULL, 0xca66fa129f9b60a6ULL, 0xd41a26e077774ef6ULL,
    0xfd00b897478238d0ULL, 0x8920b098955522b4ULL, 0x9e20735e8cb16382ULL, 0x55b46e5f5d5535b0ULL,
    0xc5a890362fddbc62ULL, 0xeb2189f734aa831dULL, 0xf712b443bbd52b7bULL, 0xa5e9ec7501d523e4ULL,
    0x9a6bb0aa55653b2dULL, 0x47b233c92125366eULL, 0xc1069cd4eabe89f8ULL, 0x999ec0bb696e840aULL,
    0xf148440a256e2c76ULL, 0xc00670ea43ca250dULL, 0x96cd2a865764dbcaULL, 0x380406926a5e5728ULL,
    0xbc807527ed3e12bcULL, 0xc605083704f5ecf2ULL, 0xeba09271e88d976bULL, 0xf7864a44c633682eULL,
    0x93445b8731587ea3ULL, 0x7ab3ee6afbe0211dULL, 0xb8157268fdae9e4cULL, 0x5960ea05bad82964ULL,
    0xe61acf033d1a45dfULL, 0x6fb92487298e33bdULL, 0x8fd0c16206306babULL, 0xa5d3b6d479f8e056ULL,
    0xb3c4f1ba87bc8696ULL, 0x8f48a4899877186cULL, 0xe0b62e2929aba83cULL, 0x331acdabfe94de87ULL,
    0x8c71dcd9ba0b4925ULL, 0x9ff0c08b7f1d0b14ULL, 0xaf8e5410288e1b6fULL, 0x07ecf0ae5ee44dd9ULL,
    0xdb71e91432b1a24aULL, 0xc9e82cd9f69d6150ULL, 0x892731ac9faf056eULL, 0xbe311c083a225cd2ULL,
    0xab70fe17c79ac6caULL, 0x6dbd630a48aaf406ULL, 0xd64d3d9db981787dULL, 0x092cbbccdad5b108ULL,
    0x85f0468293f0eb4eULL, 0x25bbf56008c58ea5ULL, 0xa76c582338ed2621ULL, 0xaf2af2b80af6f24eULL,
    0xd1476e2c07286faaULL, 0x1af5af660db4aee1ULL, 0x82cca4db847945caULL, 0x50d98d9fc890ed4dULL,
    0xa37fce126597973cULL, 0xe50ff107bab528a0ULL, 0xcc5fc196fefd7d0cULL, 0x1e53ed49a96272c8ULL,
    0xff77b1fcbebcdc4fULL, 0x25e8e89c13bb0f7aULL, 0x9faacf3df73609b1ULL, 0x77b191618c54e9acULL,
    0xc795830d75038c1dULL, 0xd59df5b9ef6a2417ULL, 0xf97ae3d0d2446f25ULL, 0x4b0573286b44ad1dULL,
    0x9becce62836ac577ULL, 0x4ee367f9430aec32ULL, 0xc2e801fb244576d5ULL, 0x229c41f793cda73fULL,
    0xf3a20279ed56d48aULL, 0x6b43527578c1110fULL, 0x9845418c345644d6ULL, 0x830a13896b78aaa9ULL,
    0xbe5691ef416bd60cULL, 0x23cc986bc656d553ULL, 0xedec366b11c6cb8fULL, 0x2cbfbe86b7ec8aa8ULL,
    0x94b3a202eb1c3f39ULL, 0x7bf7d71432f3d6a9ULL, 0xb9e08a83a5e34f07ULL, 0xdaf5ccd93fb0cc53ULL,
    0xe858ad248f5c22c9ULL, 0xd1b3400f8f9cff68ULL, 0x91376c36d99995beULL, 0x23100809b9c21fa1ULL,
    0xb58547448ffffb2dULL, 0xabd40a0c2832a78aULL, 0xe2e69915b3fff9f9ULL, 0x16c90c8f323f516cULL,
    0x8dd01fad907ffc3bULL, 0xae3da7d97f6792e3ULL, 0xb1442798f49ffb4aULL, 0x99cd11cfdf41779cULL,
    0xdd95317f31c7fa1dULL, 0x40405643d711d583ULL, 0x8a7d3eef7f1cfc52ULL, 0x482835ea666b2572ULL,
    0xad1c8eab5ee43b66ULL, 0xda3243650005eecfULL, 0xd863b256369d4a40ULL, 0x90bed43e40076a82ULL,
    0x873e4f75e2224e68ULL, 0x5a7744a6e804a291ULL, 0xa90de3535aaae202ULL, 0x711515d0a205cb36ULL,
    0xd3515c2831559a83ULL, 0x0d5a5b44ca873e03ULL, 0x8412d9991ed58091ULL, 0xe858790afe9486c2ULL,
    0xa5178fff668ae0b6ULL, 0x626e974dbe39a872ULL, 0xce5d73ff402d98e3ULL, 0xfb0a3d212dc8128fULL,
    0x80fa687f881c7f8eULL, 0x7ce66634bc9d0b99ULL, 0xa139029f6a239f72ULL, 0x1c1fffc1ebc44e80ULL,
    0xc987434744ac874eULL, 0xa327ffb266b56220ULL, 0xfbe9141915d7a922ULL, 0x4bf1ff9f0062baa8ULL,
    0x9d71ac8fada6c9b5ULL, 0x6f773fc3603db4a9ULL, 0xc4ce17b399107c22ULL, 0xcb550fb4384d21d3ULL,
    0xf6019da07f549b2bULL, 0x7e2a53a146606a48ULL, 0x99c102844f94e0fbULL, 0x2eda7444cbfc426dULL,
    0xc0314325637a1939ULL, 0xfa911155fefb5308ULL, 0xf03d93eebc589f88ULL, 0x793555ab7eba27caULL,
    0x96267c7535b763b5ULL, 0x4bc1558b2f3458deULL, 0xbbb01b9283253ca2ULL, 0x9eb1aaedfb016f16ULL,
    0xea9c227723ee8bcbULL, 0x465e15a979c1cadcULL, 0x92a1958a7675175fULL, 0x0bfacd89ec191ec9ULL,
    0xb749faed14125d36ULL, 0xcef980ec671f667bULL, 0xe51c79a85916f484ULL, 0x82b7e12780e7401aULL,
    0x8f31cc0937ae58d2ULL, 0xd1b2ecb8b0908810ULL, 0xb2fe3f0b8599ef07ULL, 0x861fa7e6dcb4aa15ULL,
    0xdfbdcece67006ac9ULL, 0x67a791e093e1d49aULL, 0x8bd6a141006042bdULL, 0xe0c8bb2c5c6d24e0ULL,
    0xaecc49914078536dULL, 0x58fae9f773886e18ULL, 0xda7f5bf590966848ULL, 0xaf39a475506a899eULL,
    0x888f99797a5e012dULL, 0x6d8406c952429603ULL, 0xaab37fd7d8f58178ULL, 0xc8e5087ba6d33b83ULL,
    0xd5605fcdcf32e1d6ULL, 0xfb1e4a9a90880a64ULL, 0x855c3be0a17fcd26ULL, 0x5cf2eea09a55067fULL,
    0xa6b34ad8c9dfc06fULL, 0xf42faa48c0ea481eULL, 0xd0601d8efc57b08bULL, 0xf13b94daf124da26ULL,
    0x823c12795db6ce57ULL, 0x76c53d08d6b70858ULL, 0xa2cb1717b52481edULL, 0x54768c4b0c64ca6eULL,
    0xcb7ddcdda26da268ULL, 0xa9942f5dcf7dfd09ULL, 0xfe5d54150b090b02ULL, 0xd3f93b35435d7c4cULL,
    0x9efa548d26e5a6e1ULL, 0xc47bc5014a1a6dafULL, 0xc6b8e9b0709f109aULL, 0x359ab6419ca1091bULL,
    0xf867241c8cc6d4c0ULL, 0xc30163d203c94b62ULL, 0x9b407691d7fc44f8ULL, 0x79e0de63425dcf1dULL,
    0xc21094364dfb5636ULL, 0x985915fc12f542e4ULL, 0xf294b943e17a2bc4ULL, 0x3e6f5b7b17b2939dULL,
    0x979cf3ca6cec5b5aULL, 0xa705992ceecf9c42ULL, 0xbd8430bd08277231ULL, 0x50c6ff782a838353ULL,
    0xece53cec4a314ebdULL, 0xa4f8bf5635246428ULL, 0x940f4613ae5ed136ULL, 0x871b7795e136be99ULL,
    0xb913179899f68584ULL, 0x28e2557b59846e3fULL, 0xe757dd7ec07426e5ULL, 0x331aeada2fe589cfULL,
    0x9096ea6f3848984fULL, 0x3ff0d2c85def7621ULL, 0xb4bca50b065abe63ULL, 0x0fed077a756b53a9ULL,
    0xe1ebce4dc7f16dfbULL, 0xd3e8495912c62894ULL, 0x8d3360f09cf6e4bdULL, 0x64712dd7abbbd95cULL,
    0xb080392cc4349decULL, 0xbd8d794d96aacfb3ULL, 0xdca04777f541c567ULL, 0xecf0d7a0fc5583a0ULL,
    0x89e42caaf9491b60ULL, 0xf41686c49db57244ULL, 0xac5d37d5b79b6239ULL, 0x311c2875c522ced5ULL,
    0xd77485cb25823ac7ULL, 0x7d633293366b828bULL, 0x86a8d39ef77164bcULL, 0xae5dff9c02033197ULL,
    0xa8530886b54dbdebULL, 0xd9f57f830283fdfcULL, 0xd267caa862a12d66ULL, 0xd072df63c324fd7bULL,
    0x8380dea93da4bc60ULL, 0x4247cb9e59f71e6dULL, 0xa46116538d0deb78ULL, 0x52d9be85f074e608ULL,
    0xcd795be870516656ULL, 0x67902e276c921f8bULL, 0x806bd9714632dff6ULL, 0x00ba1cd8a3db53b6ULL,
    0xa086cfcd97bf97f3ULL, 0x80e8a40eccd228a4ULL, 0xc8a883c0fdaf7df0ULL, 0x6122cd128006b2cdULL,
    0xfad2a4b13d1b5d6cULL, 0x796b805720085f81ULL, 0x9cc3a6eec6311a63ULL, 0xcbe3303674053bb0ULL,
    0xc3f490aa77bd60fcULL, 0xbedbfc4411068a9cULL, 0xf4f1b4d515acb93bULL, 0xee92fb5515482d44ULL,
    0x991711052d8bf3c5ULL, 0x751bdd152d4d1c4aULL, 0xbf5cd54678eef0b6ULL, 0xd262d45a78a0635dULL,
    0xef340a98172aace4ULL, 0x86fb897116c87c34ULL, 0x9580869f0e7aac0eULL, 0xd45d35e6ae3d4da0ULL,
    0xbae0a846d2195712ULL, 0x8974836059cca109ULL, 0xe998d258869facd7ULL, 0x2bd1a438703fc94bULL,
    0x91ff83775423cc06ULL, 0x7b6306a34627ddcfULL, 0xb67f6455292cbf08ULL, 0x1a3bc84c17b1d542ULL,
    0xe41f3d6a7377eecaULL, 0x20caba5f1d9e4a93ULL, 0x8e938662882af53eULL, 0x547eb47b7282ee9cULL,
    0xb23867fb2a35b28dULL, 0xe99e619a4f23aa43ULL, 0xdec681f9f4c31f31ULL, 0x6405fa00e2ec94d4ULL,
    0x8b3c113c38f9f37eULL, 0xde83bc408dd3dd04ULL, 0xae0b158b4738705eULL, 0x9624ab50b148d445ULL,
    0xd98ddaee19068c76ULL, 0x3badd624dd9b0957ULL, 0x87f8a8d4cfa417c9ULL, 0xe54ca5d70a80e5d6ULL,
    0xa9f6d30a038d1dbcULL, 0x5e9fcf4ccd211f4cULL, 0xd47487cc8470652bULL, 0x7647c3200069671fULL,
    0x84c8d4dfd2c63f3bULL, 0x29ecd9f40041e073ULL, 0xa5fb0a17c777cf09ULL, 0xf468107100525890ULL,
    0xcf79cc9db955c2ccULL, 0x7182148d4066eeb4ULL, 0x81ac1fe293d599bfULL, 0xc6f14cd848405530ULL,
    0xa21727db38cb002fULL, 0xb8ada00e5a506a7cULL, 0xca9cf1d206fdc03bULL, 0xa6d90811f0e4851cULL,
    0xfd442e4688bd304aULL, 0x908f4a166d1da663ULL, 0x9e4a9cec15763e2eULL, 0x9a598e4e043287feULL,
    0xc5dd44271ad3cdbaULL, 0x40eff1e1853f29fdULL, 0xf7549530e188c128ULL, 0xd12bee59e68ef47cULL,
    0x9a94dd3e8cf578b9ULL, 0x82bb74f8301958ceULL, 0xc13a148e3032d6e7ULL, 0xe36a52363c1faf01ULL,
    0xf18899b1bc3f8ca1ULL, 0xdc44e6c3cb279ac1ULL, 0x96f5600f15a7b7e5ULL, 0x29ab103a5ef8c0b9ULL,
    0xbcb2b812db11a5deULL, 0x7415d448f6b6f0e7ULL, 0xebdf661791d60f56ULL, 0x111b495b3464ad21ULL,
    0x936b9fcebb25c995ULL, 0xcab10dd900beec34ULL, 0xb84687c269ef3bfbULL, 0x3d5d514f40eea742ULL,
    0xe65829b3046b0afaULL, 0x0cb4a5a3112a5112ULL, 0x8ff71a0fe2c2e6dcULL, 0x47f0e785eaba72abULL,
    0xb3f4e093db73a093ULL, 0x59ed216765690f56ULL, 0xe0f218b8d25088b8ULL, 0x306869c13ec3532cULL,
    0x8c974f7383725573ULL, 0x1e414218c73a13fbULL, 0xafbd2350644eeacfULL, 0xe5d1929ef90898faULL,
    0xdbac6c247d62a583ULL, 0xdf45f746b74abf39ULL, 0x894bc396ce5da772ULL, 0x6b8bba8c328eb783ULL,
    0xab9eb47c81f5114fULL, 0x066ea92f3f326564ULL, 0xd686619ba27255a2ULL, 0xc80a537b0efefebdULL,
    0x8613fd0145877585ULL, 0xbd06742ce95f5f36ULL, 0xa798fc4196e952e7ULL, 0x2c48113823b73704ULL,
    0xd17f3b51fca3a7a0ULL, 0xf75a15862ca504c5ULL, 0x82ef85133de648c4ULL, 0x9a984d73dbe722fbULL,
    0xa3ab66580d5fdaf5ULL, 0xc13e60d0d2e0ebbaULL, 0xcc963fee10b7d1b3ULL, 0x318df905079926a8ULL,
    0xffbbcfe994e5c61fULL, 0xfdf17746497f7052ULL, 0x9fd561f1fd0f9bd3ULL, 0xfeb6ea8bedefa633ULL,
    0xc7caba6e7c5382c8ULL, 0xfe64a52ee96b8fc0ULL, 0xf9bd690a1b68637bULL, 0x3dfdce7aa3c673b0ULL,
    0x9c1661a651213e2dULL, 0x06bea10ca65c084eULL, 0xc31bfa0fe5698db8ULL, 0x486e494fcff30a62ULL,
    0xf3e2f893dec3f126ULL, 0x5a89dba3c3efccfaULL, 0x986ddb5c6b3a76b7ULL, 0xf89629465a75e01cULL,
    0xbe89523386091465ULL, 0xf6bbb397f1135823ULL, 0xee2ba6c0678b597fULL, 0x746aa07ded582e2cULL,
    0x94db483840b717efULL, 0xa8c2a44eb4571cdcULL, 0xba121a4650e4ddebULL, 0x92f34d62616ce413ULL,
    0xe896a0d7e51e1566ULL, 0x77b020baf9c81d17ULL, 0x915e2486ef32cd60ULL, 0x0ace1474dc1d122eULL,
    0xb5b5ada8aaff80b8ULL, 0x0d819992132456baULL, 0xe3231912d5bf60e6ULL, 0x10e1fff697ed6c69ULL,
    0x8df5efabc5979c8fULL, 0xca8d3ffa1ef463c1ULL, 0xb1736b96b6fd83b3ULL, 0xbd308ff8a6b17cb2ULL,
    0xddd0467c64bce4a0ULL, 0xac7cb3f6d05ddbdeULL, 0x8aa22c0dbef60ee4ULL, 0x6bcdf07a423aa96bULL,
    0xad4ab7112eb3929dULL, 0x86c16c98d2c953c6ULL, 0xd89d64d57a607744ULL, 0xe871c7bf077ba8b7ULL,
    0x87625f056c7c4a8bULL, 0x11471cd764ad4972ULL, 0xa93af6c6c79b5d2dULL, 0xd598e40d3dd89bcfULL,
    0xd389b47879823479ULL, 0x4aff1d108d4ec2c3ULL, 0x843610cb4bf160cbULL, 0xcedf722a585139baULL,
    0xa54394fe1eedb8feULL, 0xc2974eb4ee658828ULL, 0xce947a3da6a9273eULL, 0x733d226229feea32ULL,
    0x811ccc668829b887ULL, 0x0806357d5a3f525fULL, 0xa163ff802a3426a8ULL, 0xca07c2dcb0cf26f7ULL,
    0xc9bcff6034c13052ULL, 0xfc89b393dd02f0b5ULL, 0xfc2c3f3841f17c67ULL, 0xbbac2078d443ace2ULL,
    0x9d9ba7832936edc0ULL, 0xd54b944b84aa4c0dULL, 0xc5029163f384a931ULL, 0x0a9e795e65d4df11ULL,
    0xf64335bcf065d37dULL, 0x4d4617b5ff4a16d5ULL, 0x99ea0196163fa42eULL, 0x504bced1bf8e4e45ULL,
    0xc06481fb9bcf8d39ULL, 0xe45ec2862f71e1d6ULL, 0xf07da27a82c37088ULL, 0x5d767327bb4e5a4cULL,
    0x964e858c91ba2655ULL, 0x3a6a07f8d510f86fULL, 0xbbe226efb628afeaULL, 0x890489f70a55368bULL,
    0xeadab0aba3b2dbe5ULL, 0x2b45ac74ccea842eULL, 0x92c8ae6b464fc96fULL, 0x3b0b8bc90012929dULL,
    0xb77ada0617e3bbcbULL, 0x09ce6ebb40173744ULL, 0xe55990879ddcaabdULL, 0xcc420a6a101d0515ULL,
    0x8f57fa54c2a9eab6ULL, 0x9fa946824a12232dULL, 0xb32df8e9f3546564ULL, 0x47939822dc96abf9ULL,
    0xdff9772470297ebdULL, 0x59787e2b93bc56f7ULL, 0x8bfbea76c619ef36ULL, 0x57eb4edb3c55b65aULL,
    0xaefae51477a06b03ULL, 0xede622920b6b23f1ULL, 0xdab99e59958885c4ULL, 0xe95fab368e45ecedULL,
    0x88b402f7fd75539bULL, 0x11dbcb0218ebb414ULL, 0xaae103b5fcd2a881ULL, 0xd652bdc29f26a119ULL,
    0xd59944a37c0752a2ULL, 0x4be76d3346f0495fULL, 0x857fcae62d8493a5ULL, 0x6f70a4400c562ddbULL,
    0xa6dfbd9fb8e5b88eULL, 0xcb4ccd500f6bb952ULL, 0xd097ad07a71f26b2ULL, 0x7e2000a41346a7a7ULL,
    0x825ecc24c873782fULL, 0x8ed400668c0c28c8ULL, 0xa2f67f2dfa90563bULL, 0x728900802f0f32faULL,
    0xcbb41ef979346bcaULL, 0x4f2b40a03ad2ffb9ULL, 0xfea126b7d78186bcULL, 0xe2f610c84987bfa8ULL,
    0x9f24b832e6b0f436ULL, 0x0dd9ca7d2df4d7c9ULL, 0xc6ede63fa05d3143ULL, 0x91503d1c79720dbbULL,
    0xf8a95fcf88747d94ULL, 0x75a44c6397ce912aULL, 0x9b69dbe1b548ce7cULL, 0xc986afbe3ee11abaULL,
    0xc24452da229b021bULL, 0xfbe85badce996168ULL, 0xf2d56790ab41c2a2ULL, 0xfae27299423fb9c3ULL,
    0x97c560ba6b0919a5ULL, 0xdccd879fc967d41aULL, 0xbdb6b8e905cb600fULL, 0x5400e987bbc1c920ULL,
    0xed246723473e3813ULL, 0x290123e9aab23b68ULL, 0x9436c0760c86e30bULL, 0xf9a0b6720aaf6521ULL,
    0xb94470938fa89bceULL, 0xf808e40e8d5b3e69ULL, 0xe7958cb87392c2c2ULL, 0xb60b1d1230b20e04ULL,
    0x90bd77f3483bb9b9ULL, 0xb1c6f22b5e6f48c2ULL, 0xb4ecd5f01a4aa828ULL, 0x1e38aeb6360b1af3ULL,
    0xe2280b6c20dd5232ULL, 0x25c6da63c38de1b0ULL, 0x8d590723948a535fULL, 0x579c487e5a38ad0eULL,
    0xb0af48ec79ace837ULL, 0x2d835a9df0c6d851ULL, 0xdcdb1b2798182244ULL, 0xf8e431456cf88e65ULL,
    0x8a08f0f8bf0f156bULL, 0x1b8e9ecb641b58ffULL, 0xac8b2d36eed2dac5ULL, 0xe272467e3d222f3fULL,
    0xd7adf884aa879177ULL, 0x5b0ed81dcc6abb0fULL, 0x86ccbb52ea94baeaULL, 0x98e947129fc2b4e9ULL,
    0xa87fea27a539e9a5ULL, 0x3f2398d747b36224ULL, 0xd29fe4b18e88640eULL, 0x8eec7f0d19a03aadULL,
    0x83a3eeeef9153e89ULL, 0x1953cf68300424acULL, 0xa48ceaaab75a8e2bULL, 0x5fa8c3423c052dd7ULL,
    0xcdb02555653131b6ULL, 0x3792f412cb06794dULL, 0x808e17555f3ebf11ULL, 0xe2bbd88bbee40bd0ULL,
    0xa0b19d2ab70e6ed6ULL, 0x5b6aceaeae9d0ec4ULL, 0xc8de047564d20a8bULL, 0xf245825a5a445275ULL,
    0xfb158592be068d2eULL, 0xeed6e2f0f0d56712ULL, 0x9ced737bb6c4183dULL, 0x55464dd69685606bULL,
    0xc428d05aa4751e4cULL, 0xaa97e14c3c26b886ULL, 0xf53304714d9265dfULL, 0xd53dd99f4b3066a8ULL,
    0x993fe2c6d07b7fabULL, 0xe546a8038efe4029ULL, 0xbf8fdb78849a5f96ULL, 0xde98520472bdd033ULL,
    0xef73d256a5c0f77cULL, 0x963e66858f6d4440ULL, 0x95a8637627989aadULL, 0xdde7001379a44aa8ULL,
    0xbb127c53b17ec159ULL, 0x5560c018580d5d52ULL, 0xe9d71b689dde71afULL, 0xaab8f01e6e10b4a6ULL,
    0x9226712162ab070dULL, 0xcab3961304ca70e8ULL, 0xb6b00d69bb55c8d1ULL, 0x3d607b97c5fd0d22ULL,
    0xe45c10c42a2b3b05ULL, 0x8cb89a7db77c506aULL, 0x8eb98a7a9a5b04e3ULL, 0x77f3608e92adb242ULL,
    0xb267ed1940f1c61cULL, 0x55f038b237591ed3ULL, 0xdf01e85f912e37a3ULL, 0x6b6c46dec52f6688ULL,
    0x8b61313bbabce2c6ULL, 0x2323ac4b3b3da015ULL, 0xae397d8aa96c1b77ULL, 0xabec975e0a0d081aULL,
    0xd9c7dced53c72255ULL, 0x96e7bd358c904a21ULL, 0x881cea14545c7575ULL, 0x7e50d64177da2e54ULL,
    0xaa242499697392d2ULL, 0xdde50bd1d5d0b9e9ULL, 0xd4ad2dbfc3d07787ULL, 0x955e4ec64b44e864ULL,
    0x84ec3c97da624ab4ULL, 0xbd5af13bef0b113eULL, 0xa6274bbdd0fadd61ULL, 0xecb1ad8aeacdd58eULL,
    0xcfb11ead453994baULL, 0x67de18eda5814af2ULL, 0x81ceb32c4b43fcf4ULL, 0x80eacf948770ced7ULL,
    0xa2425ff75e14fc31ULL, 0xa1258379a94d028dULL, 0xcad2f7f5359a3b3eULL, 0x096ee45813a04330ULL,
    0xfd87b5f28300ca0dULL, 0x8bca9d6e188853fcULL, 0x9e74d1b791e07e48ULL, 0x775ea264cf55347eULL,
    0xc612062576589ddaULL, 0x95364afe032a819eULL, 0xf79687aed3eec551ULL, 0x3a83ddbd83f52205ULL,
    0x9abe14cd44753b52ULL, 0xc4926a9672793543ULL, 0xc16d9a0095928a27ULL, 0x75b7053c0f178294ULL,
    0xf1c90080baf72cb1ULL, 0x5324c68b12dd6339ULL, 0x971da05074da7beeULL, 0xd3f6fc16ebca5e04ULL,
    0xbce5086492111aeaULL, 0x88f4bb1ca6bcf585ULL, 0xec1e4a7db69561a5ULL, 0x2b31e9e3d06c32e6ULL,
    0x9392ee8e921d5d07ULL, 0x3aff322e62439fd0ULL, 0xb877aa3236a4b449ULL, 0x09befeb9fad487c3ULL,
    0xe69594bec44de15bULL, 0x4c2ebe687989a9b4ULL, 0x901d7cf73ab0acd9ULL, 0x0f9d37014bf60a11ULL,
    0xb424dc35095cd80fULL, 0x538484c19ef38c95ULL, 0xe12e13424bb40e13ULL, 0x2865a5f206b06fbaULL,
    0x8cbccc096f5088cbULL, 0xf93f87b7442e45d4ULL, 0xafebff0bcb24aafeULL, 0xf78f69a51539d749ULL,
    0xdbe6fecebdedd5beULL, 0xb573440e5a884d1cULL, 0x89705f4136b4a597ULL, 0x31680a88f8953031ULL,
    0xabcc77118461cefcULL, 0xfdc20d2b36ba7c3eULL, 0xd6bf94d5e57a42bcULL, 0x3d32907604691b4dULL,
    0x8637bd05af6c69b5ULL, 0xa63f9a49c2c1b110ULL, 0xa7c5ac471b478423ULL, 0x0fcf80dc33721d54ULL,
    0xd1b71758e219652bULL, 0xd3c36113404ea4a9ULL, 0x83126e978d4fdf3bULL, 0x645a1cac083126eaULL,
    0xa3d70a3d70a3d70aULL, 0x3d70a3d70a3d70a4ULL, 0xccccccccccccccccULL, 0xcccccccccccccccdULL,
    0x8000000000000000ULL, 0x0000000000000000ULL, 0xa000000000000000ULL, 0x0000000000000000ULL,
    0xc800000000000000ULL, 0x0000000000000000ULL, 0xfa00000000000000ULL, 0x0000000000000000ULL,
    0x9c40000000000000ULL, 0x0000000000000000ULL, 0xc350000000000000ULL, 0x0000000000000000ULL,
    0xf424000000000000ULL, 0x0000000000000000ULL, 0x9896800000000000ULL, 0x0000000000000000ULL,
    0xbebc200000000000ULL, 0x0000000000000000ULL, 0xee6b280000000000ULL, 0x0000000000000000ULL,
    0x9502f90000000000ULL, 0x0000000000000000ULL, 0xba43b74000000000ULL, 0x0000000000000000ULL,
    0xe8d4a51000000000ULL, 0x0000000000000000ULL, 0x9184e72a00000000ULL, 0x0000000000000000ULL,
    0xb5e620f480000000ULL, 0x0000000000000000ULL, 0xe35fa931a0000000ULL, 0x0000000000000000ULL,
    0x8e1bc9bf04000000ULL, 0x0000000000000000ULL, 0xb1a2bc2ec5000000ULL, 0x0000000000000000ULL,
    0xde0b6b3a76400000ULL, 0x0000000000000000ULL, 0x8ac7230489e80000ULL, 0x0000000000000000ULL,
    0xad78ebc5ac620000ULL, 0x0000000000000000ULL, 0xd8d726b7177a8000ULL, 0x0000000000000000ULL,
    0x878678326eac9000ULL, 0x0000000000000000ULL, 0xa968163f0a57b400ULL, 0x0000000000000000ULL,
    0xd3c21bcecceda100ULL, 0x0000000000000000ULL, 0x84595161401484a0ULL, 0x0000000000000000ULL,
    0xa56fa5b99019a5c8ULL, 0x0000000000000000ULL, 0xcecb8f27f4200f3aULL, 0x0000000000000000ULL,
    0x813f3978f8940984ULL, 0x4000000000000000ULL, 0xa18f07d736b90be5ULL, 0x5000000000000000ULL,
    0xc9f2c9cd04674edeULL, 0xa400000000000000ULL, 0xfc6f7c4045812296ULL, 0x4d00000000000000ULL,
    0x9dc5ada82b70b59dULL, 0xf020000000000000ULL, 0xc5371912364ce305ULL, 0x6c28000000000000ULL,
    0xf684df56c3e01bc6ULL, 0xc732000000000000ULL, 0x9a130b963a6c115cULL, 0x3c7f400000000000ULL,
    0xc097ce7bc90715b3ULL, 0x4b9f100000000000ULL, 0xf0bdc21abb48db20ULL, 0x1e86d40000000000ULL,
    0x96769950b50d88f4ULL, 0x1314448000000000ULL, 0xbc143fa4e250eb31ULL, 0x17d955a000000000ULL,
    0xeb194f8e1ae525fdULL, 0x5dcfab0800000000ULL, 0x92efd1b8d0cf37beULL, 0x5aa1cae500000000ULL,
    0xb7abc627050305adULL, 0xf14a3d9e40000000ULL, 0xe596b7b0c643c719ULL, 0x6d9ccd05d0000000ULL,
    0x8f7e32ce7bea5c6fULL, 0xe4820023a2000000ULL, 0xb35dbf821ae4f38bULL, 0xdda2802c8a800000ULL,
    0xe0352f62a19e306eULL, 0xd50b2037ad200000ULL, 0x8c213d9da502de45ULL, 0x4526f422cc340000ULL,
    0xaf298d050e4395d6ULL, 0x9670b12b7f410000ULL, 0xdaf3f04651d47b4cULL, 0x3c0cdd765f114000ULL,
    0x88d8762bf324cd0fULL, 0xa5880a69fb6ac800ULL, 0xab0e93b6efee0053ULL, 0x8eea0d047a457a00ULL,
    0xd5d238a4abe98068ULL, 0x72a4904598d6d880ULL, 0x85a36366eb71f041ULL, 0x47a6da2b7f864750ULL,
    0xa70c3c40a64e6c51ULL, 0x999090b65f67d924ULL, 0xd0cf4b50cfe20765ULL, 0xfff4b4e3f741cf6dULL,
    0x82818f1281ed449fULL, 0xbff8f10e7a8921a4ULL, 0xa321f2d7226895c7ULL, 0xaff72d52192b6a0dULL,
    0xcbea6f8ceb02bb39ULL, 0x9bf4f8a69f764490ULL, 0xfee50b7025c36a08ULL, 0x02f236d04753d5b4ULL,
    0x9f4f2726179a2245ULL, 0x01d762422c946590ULL, 0xc722f0ef9d80aad6ULL, 0x424d3ad2b7b97ef5ULL,
    0xf8ebad2b84e0d58bULL, 0xd2e0898765a7deb2ULL, 0x9b934c3b330c8577ULL, 0x63cc55f49f88eb2fULL,
    0xc2781f49ffcfa6d5ULL, 0x3cbf6b71c76b25fbULL, 0xf316271c7fc3908aULL, 0x8bef464e3945ef7aULL,
    0x97edd871cfda3a56ULL, 0x97758bf0e3cbb5acULL, 0xbde94e8e43d0c8ecULL, 0x3d52eeed1cbea317ULL,
    0xed63a231d4c4fb27ULL, 0x4ca7aaa863ee4bddULL, 0x945e455f24fb1cf8ULL, 0x8fe8caa93e74ef6aULL,
    0xb975d6b6ee39e436ULL, 0xb3e2fd538e122b44ULL, 0xe7d34c64a9c85d44ULL, 0x60dbbca87196b616ULL,
    0x90e40fbeea1d3a4aULL, 0xbc8955e946fe31cdULL, 0xb51d13aea4a488ddULL, 0x6babab6398bdbe41ULL,
    0xe264589a4dcdab14ULL, 0xc696963c7eed2dd1ULL, 0x8d7eb76070a08aecULL, 0xfc1e1de5cf543ca2ULL,
    0xb0de65388cc8ada8ULL, 0x3b25a55f43294bcbULL, 0xdd15fe86affad912ULL, 0x49ef0eb713f39ebeULL,
    0x8a2dbf142dfcc7abULL, 0x6e3569326c784337ULL, 0xacb92ed9397bf996ULL, 0x49c2c37f07965404ULL,
    0xd7e77a8f87daf7fbULL, 0xdc33745ec97be906ULL, 0x86f0ac99b4e8dafdULL, 0x69a028bb3ded71a3ULL,
    0xa8acd7c0222311bcULL, 0xc40832ea0d68ce0cULL, 0xd2d80db02aabd62bULL, 0xf50a3fa490c30190ULL,
    0x83c7088e1aab65dbULL, 0x792667c6da79e0faULL, 0xa4b8cab1a1563f52ULL, 0x577001b891185938ULL,
    0xcde6fd5e09abcf26ULL, 0xed4c0226b55e6f86ULL, 0x80b05e5ac60b6178ULL, 0x544f8158315b05b4ULL,
    0xa0dc75f1778e39d6ULL, 0x696361ae3db1c721ULL, 0xc913936dd571c84cULL, 0x03bc3a19cd1e38e9ULL,
    0xfb5878494ace3a5fULL, 0x04ab48a04065c723ULL, 0x9d174b2dcec0e47bULL, 0x62eb0d64283f9c76ULL,
    0xc45d1df942711d9aULL, 0x3ba5d0bd324f8394ULL, 0xf5746577930d6500ULL, 0xca8f44ec7ee36479ULL,
    0x9968bf6abbe85f20ULL, 0x7e998b13cf4e1ecbULL, 0xbfc2ef456ae276e8ULL, 0x9e3fedd8c321a67eULL,
    0xefb3ab16c59b14a2ULL, 0xc5cfe94ef3ea101eULL, 0x95d04aee3b80ece5ULL, 0xbba1f1d158724a12ULL,
    0xbb445da9ca61281fULL, 0x2a8a6e45ae8edc97ULL, 0xea1575143cf97226ULL, 0xf52d09d71a3293bdULL,
    0x924d692ca61be758ULL, 0x593c2626705f9c56ULL, 0xb6e0c377cfa2e12eULL, 0x6f8b2fb00c77836cULL,
    0xe498f455c38b997aULL, 0x0b6dfb9c0f956447ULL, 0x8edf98b59a373fecULL, 0x4724bd4189bd5eacULL,
    0xb2977ee300c50fe7ULL, 0x58edec91ec2cb657ULL, 0xdf3d5e9bc0f653e1ULL, 0x2f2967b66737e3edULL,
    0x8b865b215899f46cULL, 0xbd79e0d20082ee74ULL, 0xae67f1e9aec07187ULL, 0xecd8590680a3aa11ULL,
    0xda01ee641a708de9ULL, 0xe80e6f4820cc9495ULL, 0x884134fe908658b2ULL, 0x3109058d147fdcddULL,
    0xaa51823e34a7eedeULL, 0xbd4b46f0599fd415ULL, 0xd4e5e2cdc1d1ea96ULL, 0x6c9e18ac7007c91aULL,
    0x850fadc09923329eULL, 0x03e2cf6bc604ddb0ULL, 0xa6539930bf6bff45ULL, 0x84db8346b786151cULL,
    0xcfe87f7cef46ff16ULL, 0xe612641865679a63ULL, 0x81f14fae158c5f6eULL, 0x4fcb7e8f3f60c07eULL,
    0xa26da3999aef7749ULL, 0xe3be5e330f38f09dULL, 0xcb090c8001ab551cULL, 0x5cadf5bfd3072cc5ULL,
    0xfdcb4fa002162a63ULL, 0x73d9732fc7c8f7f6ULL, 0x9e9f11c4014dda7eULL, 0x2867e7fddcdd9afaULL,
    0xc646d63501a1511dULL, 0xb281e1fd541501b8ULL, 0xf7d88bc24209a565ULL, 0x1f225a7ca91a4226ULL,
    0x9ae757596946075fULL, 0x3375788de9b06958ULL, 0xc1a12d2fc3978937ULL, 0x0052d6b1641c83aeULL,
    0xf209787bb47d6b84ULL, 0xc0678c5dbd23a49aULL, 0x9745eb4d50ce6332ULL, 0xf840b7ba963646e0ULL,
    0xbd176620a501fbffULL, 0xb650e5a93bc3d898ULL, 0xec5d3fa8ce427affULL, 0xa3e51f138ab4cebeULL,
    0x93ba47c980e98cdfULL, 0xc66f336c36b10137ULL, 0xb8a8d9bbe123f017ULL, 0xb80b0047445d4184ULL,
    0xe6d3102ad96cec1dULL, 0xa60dc059157491e5ULL, 0x9043ea1ac7e41392ULL, 0x87c89837ad68db2fULL,
    0xb454e4a179dd1877ULL, 0x29babe4598c311fbULL, 0xe16a1dc9d8545e94ULL, 0xf4296dd6fef3d67aULL,
    0x8ce2529e2734bb1dULL, 0x1899e4a65f58660cULL, 0xb01ae745b101e9e4ULL, 0x5ec05dcff72e7f8fULL,
    0xdc21a1171d42645dULL, 0x76707543f4fa1f73ULL, 0x899504ae72497ebaULL, 0x6a06494a791c53a8ULL,
    0xabfa45da0edbde69ULL, 0x0487db9d17636892ULL, 0xd6f8d7509292d603ULL, 0x45a9d2845d3c42b6ULL,
    0x865b86925b9bc5c2ULL, 0x0b8a2392ba45a9b2ULL, 0xa7f26836f282b732ULL, 0x8e6cac7768d7141eULL,
    0xd1ef0244af2364ffULL, 0x3207d795430cd926ULL, 0x8335616aed761f1fULL, 0x7f44e6bd49e807b8ULL,
    0xa402b9c5a8d3a6e7ULL, 0x5f16206c9c6209a6ULL, 0xcd036837130890a1ULL, 0x36dba887c37a8c0fULL,
    0x802221226be55a64ULL, 0xc2494954da2c9789ULL, 0xa02aa96b06deb0fdULL, 0xf2db9baa10b7bd6cULL,
    0xc83553c5c8965d3dULL, 0x6f92829494e5acc7ULL, 0xfa42a8b73abbf48cULL, 0xcb772339ba1f17f9ULL,
    0x9c69a97284b578d7ULL, 0xff2a760414536efbULL, 0xc38413cf25e2d70dULL, 0xfef5138519684abaULL,
    0xf46518c2ef5b8cd1ULL, 0x7eb258665fc25d69ULL, 0x98bf2f79d5993802ULL, 0xef2f773ffbd97a61ULL,
    0xbeeefb584aff8603ULL, 0xaafb550ffacfd8faULL, 0xeeaaba2e5dbf6784ULL, 0x95ba2a53f983cf38ULL,
    0x952ab45cfa97a0b2ULL, 0xdd945a747bf26183ULL, 0xba756174393d88dfULL, 0x94f971119aeef9e4ULL,
    0xe912b9d1478ceb17ULL, 0x7a37cd5601aab85dULL, 0x91abb422ccb812eeULL, 0xac62e055c10ab33aULL,
    0xb616a12b7fe617aaULL, 0x577b986b314d6009ULL, 0xe39c49765fdf9d94ULL, 0xed5a7e85fda0b80bULL,
    0x8e41ade9fbebc27dULL, 0x14588f13be847307ULL, 0xb1d219647ae6b31cULL, 0x596eb2d8ae258fc8ULL,
    0xde469fbd99a05fe3ULL, 0x6fca5f8ed9aef3bbULL, 0x8aec23d680043beeULL, 0x25de7bb9480d5854ULL,
    0xada72ccc20054ae9ULL, 0xaf561aa79a10ae6aULL, 0xd910f7ff28069da4ULL, 0x1b2ba1518094da04ULL,
    0x87aa9aff79042286ULL, 0x90fb44d2f05d0842ULL, 0xa99541bf57452b28ULL, 0x353a1607ac744a53ULL,
    0xd3fa922f2d1675f2ULL, 0x42889b8997915ce8ULL, 0x847c9b5d7c2e09b7ULL, 0x69956135febada11ULL,
    0xa59bc234db398c25ULL, 0x43fab9837e699095ULL, 0xcf02b2c21207ef2eULL, 0x94f967e45e03f4bbULL,
    0x8161afb94b44f57dULL, 0x1d1be0eebac278f5ULL, 0xa1ba1ba79e1632dcULL, 0x6462d92a69731732ULL,
    0xca28a291859bbf93ULL, 0x7d7b8f7503cfdcfeULL, 0xfcb2cb35e702af78ULL, 0x5cda735244c3d43eULL,
    0x9defbf01b061adabULL, 0x3a0888136afa64a7ULL, 0xc56baec21c7a1916ULL, 0x088aaa1845b8fdd0ULL,
    0xf6c69a72a3989f5bULL, 0x8aad549e57273d45ULL, 0x9a3c2087a63f6399ULL, 0x36ac54e2f678864bULL,
    0xc0cb28a98fcf3c7fULL, 0x84576a1bb416a7ddULL, 0xf0fdf2d3f3c30b9fULL, 0x656d44a2a11c51d5ULL,
    0x969eb7c47859e743ULL, 0x9f644ae5a4b1b325ULL, 0xbc4665b596706114ULL, 0x873d5d9f0dde1feeULL,
    0xeb57ff22fc0c7959ULL, 0xa90cb506d155a7eaULL, 0x9316ff75dd87cbd8ULL, 0x09a7f12442d588f2ULL,
    0xb7dcbf5354e9beceULL, 0x0c11ed6d538aeb2fULL, 0xe5d3ef282a242e81ULL, 0x8f1668c8a86da5faULL,
    0x8fa475791a569d10ULL, 0xf96e017d694487bcULL, 0xb38d92d760ec4455ULL, 0x37c981dcc395a9acULL,
    0xe070f78d3927556aULL, 0x85bbe253f47b1417ULL, 0x8c469ab843b89562ULL, 0x93956d7478ccec8eULL,
    0xaf58416654a6babbULL, 0x387ac8d1970027b2ULL, 0xdb2e51bfe9d0696aULL, 0x06997b05fcc0319eULL,
    0x88fcf317f22241e2ULL, 0x441fece3bdf81f03ULL, 0xab3c2fddeeaad25aULL, 0xd527e81cad7626c3ULL,
    0xd60b3bd56a5586f1ULL, 0x8a71e223d8d3b074ULL, 0x85c7056562757456ULL, 0xf6872d5667844e49ULL,
    0xa738c6bebb12d16cULL, 0xb428f8ac016561dbULL, 0xd106f86e69d785c7ULL, 0xe13336d701beba52ULL,
    0x82a45b450226b39cULL, 0xecc0024661173473ULL, 0xa34d721642b06084ULL, 0x27f002d7f95d0190ULL,
    0xcc20ce9bd35c78a5ULL, 0x31ec038df7b441f4ULL, 0xff290242c83396ceULL, 0x7e67047175a15271ULL,
    0x9f79a169bd203e41ULL, 0x0f0062c6e984d386ULL, 0xc75809c42c684dd1ULL, 0x52c07b78a3e60868ULL,
    0xf92e0c3537826145ULL, 0xa7709a56ccdf8a82ULL, 0x9bbcc7a142b17ccbULL, 0x88a66076400bb691ULL,
    0xc2abf989935ddbfeULL, 0x6acff893d00ea435ULL, 0xf356f7ebf83552feULL, 0x0583f6b8c4124d43ULL,
    0x98165af37b2153deULL, 0xc3727a337a8b704aULL, 0xbe1bf1b059e9a8d6ULL, 0x744f18c0592e4c5cULL,
    0xeda2ee1c7064130cULL, 0x1162def06f79df73ULL, 0x9485d4d1c63e8be7ULL, 0x8addcb5645ac2ba8ULL,
    0xb9a74a0637ce2ee1ULL, 0x6d953e2bd7173692ULL, 0xe8111c87c5c1ba99ULL, 0xc8fa8db6ccdd0437ULL,
    0x910ab1d4db9914a0ULL, 0x1d9c9892400a22a2ULL, 0xb54d5e4a127f59c8ULL, 0x2503beb6d00cab4bULL,
    0xe2a0b5dc971f303aULL, 0x2e44ae64840fd61dULL, 0x8da471a9de737e24ULL, 0x5ceaecfed289e5d2ULL,
    0xb10d8e1456105dadULL, 0x7425a83e872c5f47ULL, 0xdd50f1996b947518ULL, 0xd12f124e28f77719ULL,
    0x8a5296ffe33cc92fULL, 0x82bd6b70d99aaa6fULL, 0xace73cbfdc0bfb7bULL, 0x636cc64d1001550bULL,
    0xd8210befd30efa5aULL, 0x3c47f7e05401aa4eULL, 0x8714a775e3e95c78ULL, 0x65acfaec34810a71ULL,
    0xa8d9d1535ce3b396ULL, 0x7f1839a741a14d0dULL, 0xd31045a8341ca07cULL, 0x1ede48111209a050ULL,
    0x83ea2b892091e44dULL, 0x934aed0aab460432ULL, 0xa4e4b66b68b65d60ULL, 0xf81da84d5617853fULL,
    0xce1de40642e3f4b9ULL, 0x36251260ab9d668eULL, 0x80d2ae83e9ce78f3ULL, 0xc1d72b7c6b426019ULL,
    0xa1075a24e4421730ULL, 0xb24cf65b8612f81fULL, 0xc94930ae1d529cfcULL, 0xdee033f26797b627ULL,
    0xfb9b7cd9a4a7443cULL, 0x169840ef017da3b1ULL, 0x9d412e0806e88aa5ULL, 0x8e1f289560ee864eULL,
    0xc491798a08a2ad4eULL, 0xf1a6f2bab92a27e2ULL, 0xf5b5d7ec8acb58a2ULL, 0xae10af696774b1dbULL,
    0x9991a6f3d6bf1765ULL, 0xacca6da1e0a8ef29ULL, 0xbff610b0cc6edd3fULL, 0x17fd090a58d32af3ULL,
    0xeff394dcff8a948eULL, 0xddfc4b4cef07f5b0ULL, 0x95f83d0a1fb69cd9ULL, 0x4abdaf101564f98eULL,
    0xbb764c4ca7a4440fULL, 0x9d6d1ad41abe37f1ULL, 0xea53df5fd18d5513ULL, 0x84c86189216dc5edULL,
    0x92746b9be2f8552cULL, 0x32fd3cf5b4e49bb4ULL, 0xb7118682dbb66a77ULL, 0x3fbc8c33221dc2a1ULL,
    0xe4d5e82392a40515ULL, 0x0fabaf3feaa5334aULL, 0x8f05b1163ba6832dULL, 0x29cb4d87f2a7400eULL,
    0xb2c71d5bca9023f8ULL, 0x743e20e9ef511012ULL, 0xdf78e4b2bd342cf6ULL, 0x914da9246b255416ULL,
    0x8bab8eefb6409c1aULL, 0x1ad089b6c2f7548eULL, 0xae9672aba3d0c320ULL, 0xa184ac2473b529b1ULL,
    0xda3c0f568cc4f3e8ULL, 0xc9e5d72d90a2741eULL, 0x8865899617fb1871ULL, 0x7e2fa67c7a658892ULL,
    0xaa7eebfb9df9de8dULL, 0xddbb901b98feeab7ULL, 0xd51ea6fa85785631ULL, 0x552a74227f3ea565ULL,
    0x8533285c936b35deULL, 0xd53a88958f87275fULL, 0xa67ff273b8460356ULL, 0x8a892abaf368f137ULL,
    0xd01fef10a657842cULL, 0x2d2b7569b0432d85ULL, 0x8213f56a67f6b29bULL, 0x9c3b29620e29fc73ULL,
    0xa298f2c501f45f42ULL, 0x8349f3ba91b47b8fULL, 0xcb3f2f7642717713ULL, 0x241c70a936219a73ULL,
    0xfe0efb53d30dd4d7ULL, 0xed238cd383aa0110ULL, 0x9ec95d1463e8a506ULL, 0xf4363804324a40aaULL,
    0xc67bb4597ce2ce48ULL, 0xb143c6053edcd0d5ULL, 0xf81aa16fdc1b81daULL, 0xdd94b7868e94050aULL,
    0x9b10a4e5e9913128ULL, 0xca7cf2b4191c8326ULL, 0xc1d4ce1f63f57d72ULL, 0xfd1c2f611f63a3f0ULL,
    0xf24a01a73cf2dccfULL, 0xbc633b39673c8cecULL, 0x976e41088617ca01ULL, 0xd5be0503e085d813ULL,
    0xbd49d14aa79dbc82ULL, 0x4b2d8644d8a74e18ULL, 0xec9c459d51852ba2ULL, 0xddf8e7d60ed1219eULL,
    0x93e1ab8252f33b45ULL, 0xcabb90e5c942b503ULL, 0xb8da1662e7b00a17ULL, 0x3d6a751f3b936243ULL,
    0xe7109bfba19c0c9dULL, 0x0cc512670a783ad4ULL, 0x906a617d450187e2ULL, 0x27fb2b80668b24c5ULL,
    0xb484f9dc9641e9daULL, 0xb1f9f660802dedf6ULL, 0xe1a63853bbd26451ULL, 0x5e7873f8a0396973ULL,
    0x8d07e33455637eb2ULL, 0xdb0b487b6423e1e8ULL, 0xb049dc016abc5e5fULL, 0x91ce1a9a3d2cda62ULL,
    0xdc5c5301c56b75f7ULL, 0x7641a140cc7810fbULL, 0x89b9b3e11b6329baULL, 0xa9e904c87fcb0a9dULL,
    0xac2820d9623bf429ULL, 0x546345fa9fbdcd44ULL, 0xd732290fbacaf133ULL, 0xa97c177947ad4095ULL,
    0x867f59a9d4bed6c0ULL, 0x49ed8eabcccc485dULL, 0xa81f301449ee8c70ULL, 0x5c68f256bfff5a74ULL,
    0xd226fc195c6a2f8cULL, 0x73832eec6fff3111ULL, 0x83585d8fd9c25db7ULL, 0xc831fd53c5ff7eabULL,
    0xa42e74f3d032f525ULL, 0xba3e7ca8b77f5e55ULL, 0xcd3a1230c43fb26fULL, 0x28ce1bd2e55f35ebULL,
    0x80444b5e7aa7cf85ULL, 0x7980d163cf5b81b3ULL, 0xa0555e361951c366ULL, 0xd7e105bcc332621fULL,
    0xc86ab5c39fa63440ULL, 0x8dd9472bf3fefaa7ULL, 0xfa856334878fc150ULL, 0xb14f98f6f0feb951ULL,
    0x9c935e00d4b9d8d2ULL, 0x6ed1bf9a569f33d3ULL, 0xc3b8358109e84f07ULL, 0x0a862f80ec4700c8ULL,
    0xf4a642e14c6262c8ULL, 0xcd27bb612758c0faULL, 0x98e7e9cccfbd7dbdULL, 0x8038d51cb897789cULL,
    0xbf21e44003acdd2cULL, 0xe0470a63e6bd56c3ULL, 0xeeea5d5004981478ULL, 0x1858ccfce06cac74ULL,
    0x95527a5202df0ccbULL, 0x0f37801e0c43ebc8ULL, 0xbaa718e68396cffdULL, 0xd30560258f54e6baULL,
    0xe950df20247c83fdULL, 0x47c6b82ef32a2069ULL, 0x91d28b7416cdd27eULL, 0x4cdc331d57fa5441ULL,
    0xb6472e511c81471dULL, 0xe0133fe4adf8e952ULL, 0xe3d8f9e563a198e5ULL, 0x58180fddd97723a6ULL,
    0x8e679c2f5e44ff8fULL, 0x570f09eaa7ea7648ULL,
};

#define TSI_POW5_MIN (-342)
#define TSI_POW5_MAX 308

typedef struct {
  uint64_t low, high;
} TsU128;

static inline TsU128 tsi_mul128(uint64_t a, uint64_t b) {
  unsigned __int128 r = (unsigned __int128)a * b;
  return (TsU128){ (uint64_t)r, (uint64_t)(r >> 64) };
}

static inline double tsi_bits_to_double(uint64_t bits) {
  double d;
  memcpy(&d, &bits, sizeof d);
  return d;
}

// `w * 10^q` as a double, for a `w` that is exactly the digits written.
//
// Answers zero where 128 bits are not enough to say which way to round, which
// is the one case the caller has to take somewhere exact.
static int tsi_lemire(uint64_t w, int64_t q, double *out) {
  int lz = __builtin_clzll(w);
  w <<= lz;
  int index = 2 * (int)(q - TSI_POW5_MIN);
  TsU128 pr = tsi_mul128(w, TSI_POW5[index]);
  // Fifty-five bits of the product decide the answer: the fifty-two the
  // format stores, the implicit one, one for rounding and one the
  // normalisation below may take. Where the approximation is not that good,
  // the low half of the power is folded in and it always is.
  const uint64_t precision_mask = UINT64_C(0xFFFFFFFFFFFFFFFF) >> 55;
  if ((pr.high & precision_mask) == precision_mask) {
    TsU128 second = tsi_mul128(w, TSI_POW5[index + 1]);
    pr.low += second.high;
    if (second.high > pr.low) pr.high++;
  }
  // A low word of all ones means adding the one the approximation is short of
  // would carry, and the carry could cross the halfway point. Where 5^q fits
  // in a word the product was exact and there is nothing to be short of;
  // outside that range this cannot be settled here.
  if (pr.low == UINT64_MAX && !(q >= -27 && q <= 55)) return 0;
  int upperbit = (int)(pr.high >> 63);
  uint64_t mantissa = pr.high >> (upperbit + 9);
  int64_t power2 = (int64_t)((((152170 + 65536) * q) >> 16) + 63 + upperbit - lz + 1023);
  if (power2 <= 0) {
    // Subnormal, or below even that.
    if (-power2 + 1 >= 64) {
      *out = 0.0;
      return 1;
    }
    mantissa >>= -power2 + 1;
    mantissa += mantissa & 1;
    mantissa >>= 1;
    // Rounding up can carry a subnormal into the smallest normal, which is
    // why the exponent is decided after it rather than before.
    power2 = mantissa < (UINT64_C(1) << 52) ? 0 : 1;
    *out = tsi_bits_to_double(((uint64_t)power2 << 52) | mantissa);
    return 1;
  }
  // Exactly half way, with an even significand, rounds down. It can only
  // happen where 5^q fits in one word, which is what the exponent range here
  // is testing for.
  if (pr.low <= 1 && q >= -4 && q <= 23 && (mantissa & 3) == 1
      && (mantissa << (upperbit + 9)) == pr.high) {
    mantissa &= ~UINT64_C(1);
  }
  mantissa += mantissa & 1;
  mantissa >>= 1;
  if (mantissa >= (UINT64_C(2) << 52)) {
    mantissa = UINT64_C(1) << 52;
    power2++;
  }
  mantissa &= ~(UINT64_C(1) << 52);
  *out = power2 >= 0x7FF ? TS_INF : tsi_bits_to_double(((uint64_t)power2 << 52) | mantissa);
  return 1;
}

int tsi_dec_to_double(uint64_t sig, int64_t exp10, int truncated, double *out) {
  if (sig == 0) {
    *out = 0.0;
    return 1;
  }
  // Both ends of the format, before the table is indexed with either.
  if (exp10 < TSI_POW5_MIN) {
    *out = 0.0;
    return 1;
  }
  if (exp10 > TSI_POW5_MAX) {
    *out = TS_INF;
    return 1;
  }
  double v;
  if (!tsi_lemire(sig, exp10, &v)) return 0;
  if (truncated) {
    // The digits that were dropped put the answer somewhere in
    // [sig, sig + 1) * 10^exp10. Where both ends round to the same double, so
    // does everything between them.
    double up;
    if (sig == UINT64_MAX || !tsi_lemire(sig + 1, exp10, &up) || up != v) return 0;
  }
  *out = v;
  return 1;
}

// The properties an array has that are not elements: its `length` and what
// `Array.prototype` and `Object.prototype` hold, sorted for the search below.
static const char *const array_properties[] = {
    "__defineGetter__", "__defineSetter__", "__lookupGetter__", "__lookupSetter__", "__proto__",
    "at", "concat", "constructor", "copyWithin", "entries", "every", "fill", "filter", "find",
    "findIndex", "findLast", "findLastIndex", "flat", "flatMap", "forEach", "hasOwnProperty",
    "includes", "indexOf", "isPrototypeOf", "join", "keys", "lastIndexOf", "length", "map", "pop",
    "propertyIsEnumerable", "push", "reduce", "reduceRight", "reverse", "shift", "slice", "some",
    "sort", "splice", "toLocaleString", "toReversed", "toSorted", "toSpliced", "toString",
    "unshift", "valueOf", "values", "with",
};

/// The array index a property key names: the element where the key is the
/// canonical decimal form of an integer below 2^32 - 1, `"0"` and `"17"` and
/// not `"01"`, `"1.0"` or `"-0"`; -2 where it names a property of the array
/// that is no element, `"length"` or a method; and -1 where it names nothing.
int64_t ts_array_key_index(TsString *s) {
  const char *d = tsi_cstr(s);
  int64_t n = s->len;
  int digits = n > 0 && n <= 10;
  for (int64_t i = 0; digits && i < n; i++) digits = d[i] >= '0' && d[i] <= '9';
  if (digits) {
    if (d[0] == '0') return n == 1 ? 0 : -1;
    uint64_t v = 0;
    for (int64_t i = 0; i < n; i++) v = v * 10 + (uint64_t)(d[i] - '0');
    return v < 4294967295ULL ? (int64_t)v : -1;
  }
  size_t lo = 0, hi = sizeof array_properties / sizeof array_properties[0];
  while (lo < hi) {
    size_t mid = (lo + hi) / 2;
    int c = strcmp(d, array_properties[mid]);
    if (c == 0 && (int64_t)strlen(array_properties[mid]) == n) return -2;
    if (c < 0) hi = mid; else lo = mid + 1;
  }
  return -1;
}

/// The same for a key that is a number, which names an element exactly where
/// its string form is such an index: an integer below 2^32 - 1, `-0` being
/// written `"0"`. No number's string form is a property's name, so it is
/// never -2.
int64_t ts_array_num_index(double v) {
  return v >= 0 && v < 4294967295.0 && v == (double)(int64_t)v ? (int64_t)v : -1;
}

[[noreturn]] void ts_array_key_property(TsString *key) {
  fprintf(stderr,
          "ferrits: an array was read at the key `%s`, which names a property of the array "
          "rather than an element; JavaScript answers that property, which the element type "
          "the read is typed as cannot hold\n",
          tsi_cstr(key));
  exit(1);
}

double ts_str_to_num(TsString *s) {
  const char *d = tsi_cstr(s);
  char *end = NULL;
  while (*d && is_ws((unsigned char)*d)) d++;
  if (!*d) return 0;
  double v = strtod(d, &end);
  if (end == d) return TS_NAN;
  while (*end && is_ws((unsigned char)*end)) end++;
  return *end ? TS_NAN : v;
}

/// `parseInt` per ECMAScript: leading whitespace, optional sign, `0x` only
/// when the radix is 16 or unspecified, and never an octal interpretation of
/// a leading zero.
double ts_parse_int(TsString *s, double radix) {
  const char *d = tsi_cstr(s);
  while (*d && is_ws((unsigned char)*d)) d++;
  int sign = 1;
  if (*d == '+' || *d == '-') {
    if (*d == '-') sign = -1;
    d++;
  }
  int base = isnan(radix) ? 0 : (int)radix;
  if (base == 0 || base == 16) {
    if (d[0] == '0' && (d[1] == 'x' || d[1] == 'X')) {
      d += 2;
      base = 16;
    } else if (base == 0) {
      base = 10;
    }
  }
  if (base < 2 || base > 36) return TS_NAN;
  double acc = 0;
  int any = 0;
  for (; *d; d++) {
    int c = (unsigned char)*d;
    int digit;
    if (c >= '0' && c <= '9') digit = c - '0';
    else if (c >= 'a' && c <= 'z') digit = c - 'a' + 10;
    else if (c >= 'A' && c <= 'Z') digit = c - 'A' + 10;
    else break;
    if (digit >= base) break;
    acc = acc * base + digit;
    any = 1;
  }
  return any ? sign * acc : TS_NAN;
}

double ts_parse_float(TsString *s) {
  const char *d = tsi_cstr(s);
  char *end = NULL;
  double v = strtod(d, &end);
  return end == d ? TS_NAN : v;
}

TsString *ts_str_new_lit(const char *lit) {
  int64_t n = (int64_t)strlen(lit);
  char *b = bump((size_t)n + 1);
  memcpy(b, lit, (size_t)n + 1);
  return tsi_str_alloc(b, n);
}

// `util.parseEnv(content)`, node's own `.env` reader.
//
// Node's rules rather than `dotenv`'s, and each of them differs from at least
// one other implementation, so they are written out here and pinned by
// `tests/conformance/util_env.ts`:
//
//   a line whose first non-blank character is `#` is a comment;
//   otherwise the first `=` splits it, and a line with none is skipped;
//   the key is trimmed, a leading `export` and its whitespace dropped, and an
//     empty key skips the line;
//   the value is trimmed, and a later assignment of a name wins;
//   a value may be quoted with `"`, `'` or a backtick, and a quote lets it
//     carry newlines and `#`;
//   inside double quotes alone the two characters `\` and `n` become a
//     newline, and nothing else is an escape, so `"a\tb"` keeps its backslash;
//   a quote with no partner anywhere after it is not a quote at all: the value
//     is the rest of that line, the quote character included;
//   an unquoted value ends at a `#` wherever one appears, so `A=1#x` is `1`.
static const char *env_line_end(const char *p, const char *end) {
  while (p < end && *p != '\n') p++;
  return p;
}

static const char *env_skip_blanks(const char *p, const char *end) {
  while (p < end && (*p == ' ' || *p == '\t' || *p == '\r')) p++;
  return p;
}

// Past the newline this line ended at, or the end of the text where it ended
// there: the step every one of the parser's early exits takes.
static const char *env_next(const char *line, const char *end) {
  return line < end ? line + 1 : end;
}

static const char *env_rtrim(const char *from, const char *to) {
  while (to > from && (to[-1] == ' ' || to[-1] == '\t' || to[-1] == '\r')) to--;
  return to;
}

static TsString *env_str(const char *p, size_t n) {
  char *b = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(b, p, n);
  b[n] = '\0';
  return tsi_str_alloc(b, (int64_t)n);
}

// The one escape node honours, and only inside double quotes.
static TsString *env_unescape(const char *p, size_t n) {
  char *b = tsi_bump_k(n + 1, TS_K_STR_DATA);
  size_t out = 0;
  for (size_t i = 0; i < n; i++) {
    if (p[i] == '\\' && i + 1 < n && p[i + 1] == 'n') {
      b[out++] = '\n';
      i++;
      continue;
    }
    b[out++] = p[i];
  }
  b[out] = '\0';
  return tsi_str_alloc(b, (int64_t)out);
}

static void env_put(TsMap *m, const char *kp, size_t kn, TsString *value) {
  TsString *key = env_str(kp, kn);
  uint64_t *slot = ts_map_insert(m, 0, key);
  if (!slot) {
    ts_str_drop(key);
    ts_str_drop(value);
    return;
  }
  // A name assigned twice keeps the later value, which is node's answer.
  TsString *had = tsi_word_ptr(*slot);
  if (had) ts_str_drop(had);
  *slot = tsi_ptr_word(value);
  ts_str_drop(key);
}

TsMap *ts_parse_env(TsString *text) {
  TsMap *out = ts_map_new(1 /* keyed by string */, &ts_elem_str, &ts_elem_str);
  if (!text) return out;
  const char *p = tsi_bytes(text);
  const char *end = p + text->len;
  while (p < end) {
    const char *line = env_line_end(p, end);
    const char *k = env_skip_blanks(p, line);
    if (k == line || *k == '#') {
      p = env_next(line, end);
      continue;
    }
    const char *eq = k;
    while (eq < line && *eq != '=') eq++;
    if (eq == line) {
      p = env_next(line, end);
      continue;
    }
    const char *ke = env_rtrim(k, eq);
    // `export KEY=value`, lower case and followed by whitespace: `exportA` is
    // a name of its own, which is what makes this a prefix test and not a
    // `strncmp`.
    if ((size_t)(ke - k) > 6 && strncmp(k, "export", 6) == 0
        && (k[6] == ' ' || k[6] == '\t')) {
      k = env_skip_blanks(k + 6, ke);
    }
    if (k >= ke) {
      p = env_next(line, end);
      continue;
    }
    const char *v = env_skip_blanks(eq + 1, line);
    if (v < line && (*v == '"' || *v == '\'' || *v == '`')) {
      char q = *v;
      const char *close = v + 1;
      while (close < end && *close != q) close++;
      if (close < end) {
        TsString *value = q == '"' ? env_unescape(v + 1, (size_t)(close - v - 1))
                                   : env_str(v + 1, (size_t)(close - v - 1));
        env_put(out, k, (size_t)(ke - k), value);
        // Whatever follows the closing quote on its line is dropped, which is
        // node's answer for `A="a" trailing`.
        p = env_line_end(close + 1, end);
        p = p < end ? p + 1 : end;
        continue;
      }
      // No partner anywhere: the quote is an ordinary character and the value
      // is the rest of the line, `#` included.
      const char *ve = env_rtrim(v, line);
      env_put(out, k, (size_t)(ke - k), env_str(v, (size_t)(ve - v)));
      p = env_next(line, end);
      continue;
    }
    const char *hash = v;
    while (hash < line && *hash != '#') hash++;
    const char *ve = env_rtrim(v, hash);
    env_put(out, k, (size_t)(ke - k), env_str(v, (size_t)(ve - v)));
    p = env_next(line, end);
  }
  return out;
}

// `util.stripVTControlCharacters`: the escape sequences a terminal reads and a
// file should not keep. The set is node's own regular expression, which is CSI
// and OSC sequences and the two-character escapes.
TsString *ts_strip_vt(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  char *o = out;
  int64_t i = 0;
  while (i < n) {
    if ((unsigned char)d[i] != 0x1b || i + 1 >= n) {
      *o++ = d[i++];
      continue;
    }
    char k = d[i + 1];
    if (k == '[') {
      // CSI: parameters and intermediates, then one final byte.
      int64_t j = i + 2;
      while (j < n && (unsigned char)d[j] >= 0x20 && (unsigned char)d[j] <= 0x3f) j++;
      while (j < n && (unsigned char)d[j] >= 0x20 && (unsigned char)d[j] <= 0x2f) j++;
      if (j < n) j++;
      i = j;
    } else if (k == ']') {
      // OSC: runs to a BEL or an ST.
      int64_t j = i + 2;
      while (j < n && (unsigned char)d[j] != 0x07
             && !((unsigned char)d[j] == 0x1b && j + 1 < n && d[j + 1] == '\\')) {
        j++;
      }
      if (j < n) j += ((unsigned char)d[j] == 0x07) ? 1 : 2;
      i = j;
    } else {
      i += 2;
    }
  }
  *o = 0;
  int64_t len = o - out;
  int64_t u16 = tsi_utf8_measure(out, (size_t)len);
  if (u16 < 0) u16 = len;
  // The buffer is the input's length and the result is what is left after the
  // escapes come out, so the block goes back as itself.
  return tsi_str_from_buf(out, (size_t)n + 1, len, u16);
}

// `util.styleText(format, text[, options])`.
//
// The format is one style name or a list of them applied in order, which is
// node's rule and not a shorthand: the codes go on in the order they were
// written and come off in the reverse, so `["red", "bold"]` is red outside
// bold. Node writes them only where the destination takes colour, which is
// its `validateStream` default and what a colour code in a pipe would be
// noise for; `tsi_stdio_colorize` is that question.
//
// The format arrives as an `unknown`, there being no spelling for
// `string | string[]` in a `'static` api table, so what is not a name is found
// here and refused in node's words, as node finds it: at the call.
//
// The rows are in the order `Object.getOwnPropertyNames(util.inspect.colors)`
// answers them, the aliases after the names they stand for, because that is
// the order node's refusal lists them in.
static const struct {
  const char *name;
  const char *on;
  const char *off;
} TSI_STYLES[] = {
    {"reset", "\x1b[0m", "\x1b[0m"},
    {"bold", "\x1b[1m", "\x1b[22m"},
    {"dim", "\x1b[2m", "\x1b[22m"},
    {"italic", "\x1b[3m", "\x1b[23m"},
    {"underline", "\x1b[4m", "\x1b[24m"},
    {"blink", "\x1b[5m", "\x1b[25m"},
    {"inverse", "\x1b[7m", "\x1b[27m"},
    {"hidden", "\x1b[8m", "\x1b[28m"},
    {"strikethrough", "\x1b[9m", "\x1b[29m"},
    {"doubleunderline", "\x1b[21m", "\x1b[24m"},
    {"black", "\x1b[30m", "\x1b[39m"},
    {"red", "\x1b[31m", "\x1b[39m"},
    {"green", "\x1b[32m", "\x1b[39m"},
    {"yellow", "\x1b[33m", "\x1b[39m"},
    {"blue", "\x1b[34m", "\x1b[39m"},
    {"magenta", "\x1b[35m", "\x1b[39m"},
    {"cyan", "\x1b[36m", "\x1b[39m"},
    {"white", "\x1b[37m", "\x1b[39m"},
    {"bgBlack", "\x1b[40m", "\x1b[49m"},
    {"bgRed", "\x1b[41m", "\x1b[49m"},
    {"bgGreen", "\x1b[42m", "\x1b[49m"},
    {"bgYellow", "\x1b[43m", "\x1b[49m"},
    {"bgBlue", "\x1b[44m", "\x1b[49m"},
    {"bgMagenta", "\x1b[45m", "\x1b[49m"},
    {"bgCyan", "\x1b[46m", "\x1b[49m"},
    {"bgWhite", "\x1b[47m", "\x1b[49m"},
    {"framed", "\x1b[51m", "\x1b[54m"},
    {"overlined", "\x1b[53m", "\x1b[55m"},
    {"gray", "\x1b[90m", "\x1b[39m"},
    {"redBright", "\x1b[91m", "\x1b[39m"},
    {"greenBright", "\x1b[92m", "\x1b[39m"},
    {"yellowBright", "\x1b[93m", "\x1b[39m"},
    {"blueBright", "\x1b[94m", "\x1b[39m"},
    {"magentaBright", "\x1b[95m", "\x1b[39m"},
    {"cyanBright", "\x1b[96m", "\x1b[39m"},
    {"whiteBright", "\x1b[97m", "\x1b[39m"},
    {"bgGray", "\x1b[100m", "\x1b[49m"},
    {"bgRedBright", "\x1b[101m", "\x1b[49m"},
    {"bgGreenBright", "\x1b[102m", "\x1b[49m"},
    {"bgYellowBright", "\x1b[103m", "\x1b[49m"},
    {"bgBlueBright", "\x1b[104m", "\x1b[49m"},
    {"bgMagentaBright", "\x1b[105m", "\x1b[49m"},
    {"bgCyanBright", "\x1b[106m", "\x1b[49m"},
    {"bgWhiteBright", "\x1b[107m", "\x1b[49m"},
    {"grey", "\x1b[90m", "\x1b[39m"},
    {"blackBright", "\x1b[90m", "\x1b[39m"},
    {"bgGrey", "\x1b[100m", "\x1b[49m"},
    {"bgBlackBright", "\x1b[100m", "\x1b[49m"},
    {"faint", "\x1b[2m", "\x1b[22m"},
    {"crossedout", "\x1b[9m", "\x1b[29m"},
    {"strikeThrough", "\x1b[9m", "\x1b[29m"},
    {"crossedOut", "\x1b[9m", "\x1b[29m"},
    {"conceal", "\x1b[8m", "\x1b[28m"},
    {"swapColors", "\x1b[7m", "\x1b[27m"},
    {"swapcolors", "\x1b[7m", "\x1b[27m"},
    {"doubleUnderline", "\x1b[21m", "\x1b[24m"},
};

enum { TSI_STYLE_COUNT = sizeof TSI_STYLES / sizeof TSI_STYLES[0] };

// One style of a format. `index` is its row, or -1 for a hex colour, whose
// opening code is written into `hex` and which ends as every foreground does.
typedef struct {
  int index;
  char hex[24];
} TsiStyle;

static const char *style_on(const TsiStyle *s) {
  return s->index < 0 ? s->hex : TSI_STYLES[s->index].on;
}

static const char *style_off(const TsiStyle *s) {
  return s->index < 0 ? "\x1b[39m" : TSI_STYLES[s->index].off;
}

// Node's `keepClose`, which is the codes 1 and 2. Bold and dim end with the
// one code, 22, so an ending found inside the text may be the other one's: it
// stays where it is and this style is opened again after it.
static int style_keep(const TsiStyle *s) {
  if (s->index < 0) return 0;
  const char *on = TSI_STYLES[s->index].on;
  return (on[2] == '1' || on[2] == '2') && on[3] == 'm';
}

// `#rgb` and `#rrggbb`, which node writes as a 24-bit foreground. The
// three-digit form doubles each digit, so `#f80` is `#ff8800` and not
// `#0f0800`. Answers 0 for anything else that starts with the `#`.
static int style_hex(const char *n, size_t len, char *out, size_t cap) {
  if (len != 4 && len != 7) return 0;
  int v[6];
  for (size_t i = 1; i < len; i++) {
    char c = n[i];
    if (c >= '0' && c <= '9') v[i - 1] = c - '0';
    else if (c >= 'a' && c <= 'f') v[i - 1] = c - 'a' + 10;
    else if (c >= 'A' && c <= 'F') v[i - 1] = c - 'A' + 10;
    else return 0;
  }
  int r, g, b;
  if (len == 4) {
    r = v[0] * 17;
    g = v[1] * 17;
    b = v[2] * 17;
  } else {
    r = v[0] * 16 + v[1];
    g = v[2] * 16 + v[3];
    b = v[4] * 16 + v[5];
  }
  snprintf(out, cap, "\x1b[38;2;%d;%d;%dm", r, g, b);
  return 1;
}

enum { STYLE_NONE, STYLE_ONE, STYLE_NOT_A_NAME, STYLE_NOT_A_HEX };

// What one name of a format asks for, in the order node asks it: `none` is no
// style at all, a name starting `#` is a hex colour or nothing, and anything
// else is a row of the table or nothing.
static int style_resolve(TsString *name, TsiStyle *out) {
  const char *n = ts_str_flatten(name);
  const size_t len = (size_t)name->len;
  if (len == 4 && memcmp(n, "none", 4) == 0) return STYLE_NONE;
  if (len && n[0] == '#') {
    out->index = -1;
    return style_hex(n, len, out->hex, sizeof out->hex) ? STYLE_ONE : STYLE_NOT_A_HEX;
  }
  for (int i = 0; i < TSI_STYLE_COUNT; i++) {
    const char *row = TSI_STYLES[i].name;
    if (strlen(row) == len && memcmp(row, n, len) == 0) {
      out->index = i;
      return STYLE_ONE;
    }
  }
  return STYLE_NOT_A_NAME;
}

// The string an `unknown` holds, or NULL where it holds anything else.
static TsString *style_name(void *value) {
  const uintptr_t bits = (uintptr_t)value;
  void *bare = (void *)(bits & ~(uintptr_t)7);
  return bare && tsi_unknown_slot[bits & 7] == TSI_UNK_STR ? bare : NULL;
}

// What `util.inspect` writes for a value, which only the program's own printer
// can say of anything but a string: the walk is emitted, so the compiler hands
// it over wherever a format's type leaves room for something that is not a
// name.
typedef TsString *(*TsStyleReceived)(void *value);

// Node's `ERR_INVALID_ARG_VALUE`, which ends with the refused value as
// `util.inspect` writes it, its first 128 code units where there are more.
// Takes `shown`.
[[noreturn]] static void style_refuse(TsString *shown, int how) {
  const int cut = shown->u16len > 128;
  if (cut) {
    TsString *head = ts_str_slice(shown, 0, 128, 1);
    ts_str_drop(shown);
    shown = head;
  }
  // The longest this gets is the 56 names, under 800 bytes with their quotes
  // and commas, and 128 code units of the value at three bytes each.
  char msg[1536];
  size_t at = (size_t)snprintf(msg, sizeof msg, "The argument 'format' must be ");
  if (how == STYLE_NOT_A_HEX) {
    at += (size_t)snprintf(msg + at, sizeof msg - at, "a valid hex color (#RGB or #RRGGBB)");
  } else {
    at += (size_t)snprintf(msg + at, sizeof msg - at, "one of: ");
    for (int i = 0; i < TSI_STYLE_COUNT; i++) {
      at += (size_t)snprintf(msg + at, sizeof msg - at, "%s'%s'", i ? ", " : "",
                             TSI_STYLES[i].name);
    }
  }
  snprintf(msg + at, sizeof msg - at, ". Received %s%s", tsi_cstr(shown), cut ? "..." : "");
  ts_str_drop(shown);
  tsi_throw_coded("TypeError", "ERR_INVALID_ARG_VALUE", msg);
}

// Node's `replaceCloseCode`. Text that already ends this style part of the way
// through would leave everything after that point unstyled, so each ending
// that is not the text's last bytes has the opening code written after it, or
// in place of it where the two do not share an ending. Answers NULL where
// there is none to rewrite, which is nearly always, and a `malloc` block of
// `*out_n` bytes otherwise.
static char *style_reopen(const char *s, int64_t n, const TsiStyle *style, int64_t *out_n) {
  const char *off = style_off(style);
  const char *on = style_on(style);
  const int64_t off_n = (int64_t)strlen(off);
  const int64_t on_n = (int64_t)strlen(on);
  const int keep = style_keep(style);
  int64_t count = 0;
  for (int64_t i = tsi_find_sub(s, n, off, off_n, 0); i >= 0 && i + off_n < n;
       i = tsi_find_sub(s, n, off, off_n, i + off_n)) {
    count++;
  }
  if (!count) return NULL;

  *out_n = n + count * (keep ? on_n : on_n - off_n);
  char *out = malloc((size_t)*out_n);
  if (!out) trap("out of memory styling text");
  char *o = out;
  int64_t last = 0;
  for (int64_t i = tsi_find_sub(s, n, off, off_n, 0); i >= 0 && i + off_n < n;
       i = tsi_find_sub(s, n, off, off_n, last)) {
    const int64_t kept = i - last + (keep ? off_n : 0);
    memcpy(o, s + last, (size_t)kept);
    o += kept;
    memcpy(o, on, (size_t)on_n);
    o += on_n;
    last = i + off_n;
  }
  memcpy(o, s + last, (size_t)(n - last));
  return out;
}

int64_t ts_array_unknown_next(void *value, int64_t position, uint64_t *out);

TsString *ts_style_text(void *fmt, TsString *text, int32_t validate, TsStdio *stream,
                        TsStyleReceived received) {
  const int plain = validate && !tsi_stdio_colorize(stream);

  // Every name is read before anything is built, because node refuses a name
  // it has no style for even where it is about to write no colour at all.
  TsiStyle few[8];
  TsiStyle *styles = few;
  int64_t n = 0;
  const uintptr_t bits = (uintptr_t)fmt;
  TsArray *list = (void *)(bits & ~(uintptr_t)7);
  if (!list || tsi_unknown_slot[bits & 7] != TSI_UNK_ARR) list = NULL;
  if (list && list->len > (int64_t)(sizeof few / sizeof few[0])) {
    styles = malloc((size_t)list->len * sizeof *styles);
    if (!styles) trap("out of memory styling text");
  }
  // The list may be a `string[]` that crossed into the `unknown` or an array
  // of `unknown`s; the descriptor says which, and under any other a slot is
  // not a name whatever it holds.
  const int32_t held = list && list->eops ? list->eops->any : TSI_ANY_NONE;
  for (int64_t i = 0; i < (list ? list->len : 1); i++) {
    TsString *name = list ? NULL : style_name(fmt);
    if (held == TSI_ANY_STR || held == TSI_ANY_UNKNOWN) {
      void *slot;
      memcpy(&slot, list->data + i * list->elem_size, sizeof slot);
      name = held == TSI_ANY_UNKNOWN ? style_name(slot) : slot == tsi_null ? NULL : slot;
    }
    const int how = name ? style_resolve(name, &styles[n]) : STYLE_NOT_A_NAME;
    if (how == STYLE_ONE) n++;
    if (how == STYLE_ONE || how == STYLE_NONE) continue;
    if (styles != few) free(styles);
    if (name) style_refuse(tsi_inspect_str(name), how);
    // The refused slot as an `unknown`, whatever the list holds its slots as,
    // which is a reference of its own where it came out of the list.
    uint64_t word = bits;
    if (list) ts_array_unknown_next(list, i, &word);
    void *value = tsi_word_ptr(word);
    // A list typed as names comes with no printer, and the one thing it can
    // hold that is not a name is a slot nothing was written to.
    if (!received && value && value != tsi_null) {
      trap("styleText was handed a format its type ruled out");
    }
    TsString *shown =
        received ? received(value) : ts_str_new_lit(value ? "null" : "undefined");
    if (list && tsi_unknown_ops->drop) tsi_unknown_ops->drop(value);
    style_refuse(shown, how);
  }

  // The convention is that a helper borrows its arguments and the value it
  // hands back belongs to the caller, so the paths that answer with the text
  // unchanged take a reference to it. Without that the caller released a
  // string it had never been given, and the block went back to the allocator
  // while the array that held it still pointed at it: a help heading came out
  // as whatever was written there next.
  if (plain || n == 0) {
    if (styles != few) free(styles);
    ts_str_dup(text);
    return text;
  }

  const char *body = ts_str_flatten(text);
  int64_t body_n = text->len;
  char *rewritten = NULL;
  int64_t on = 0, off = 0;
  for (int64_t i = 0; i < n; i++) {
    on += (int64_t)strlen(style_on(&styles[i]));
    off += (int64_t)strlen(style_off(&styles[i]));
    int64_t next_n;
    char *next = style_reopen(body, body_n, &styles[i], &next_n);
    if (!next) continue;
    free(rewritten);
    rewritten = next;
    body = next;
    body_n = next_n;
  }

  const int64_t len = on + body_n + off;
  char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  char *o = out;
  for (int64_t i = 0; i < n; i++) {
    const char *code = style_on(&styles[i]);
    const size_t k = strlen(code);
    memcpy(o, code, k);
    o += k;
  }
  memcpy(o, body, (size_t)body_n);
  o += body_n;
  // Off in the reverse order, so the innermost style is the first to end.
  for (int64_t i = n - 1; i >= 0; i--) {
    const char *code = style_off(&styles[i]);
    const size_t k = strlen(code);
    memcpy(o, code, k);
    o += k;
  }
  *o = 0;
  free(rewritten);
  if (styles != few) free(styles);
  // Every byte added is an escape sequence's, so the two lengths grow alike.
  return tsi_str_known(out, len, text->u16len + (len - text->len));
}

static const char B64A[] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// Base64 of a run of bytes, with padding, into a buffer the caller sized at
// four thirds and one. `ts_base64_encode` is `btoa` over a string of octets;
// a WebSocket key, a digest and an `Authorization` field are bytes.
size_t tsi_base64_bytes(const unsigned char *in, size_t n, char *out) {
  size_t o = 0;
  size_t i = 0;
  for (; i + 3 <= n; i += 3) {
    uint32_t v = (uint32_t)in[i] << 16 | (uint32_t)in[i + 1] << 8 | in[i + 2];
    out[o++] = B64A[v >> 18 & 63];
    out[o++] = B64A[v >> 12 & 63];
    out[o++] = B64A[v >> 6 & 63];
    out[o++] = B64A[v & 63];
  }
  size_t rest = n - i;
  if (rest) {
    uint32_t v = (uint32_t)in[i] << 16;
    if (rest == 2) v |= (uint32_t)in[i + 1] << 8;
    out[o++] = B64A[v >> 18 & 63];
    out[o++] = B64A[v >> 12 & 63];
    out[o++] = rest == 2 ? B64A[v >> 6 & 63] : '=';
    out[o++] = '=';
  }
  out[o] = '\0';
  return o;
}

// `String.raw(template, ...substitutions)` for an array-like `.raw` sequence.
TsString *ts_str_raw(TsArray *raw, TsArray *subs) {
  int64_t n = raw ? raw->len : 0;
  if (n <= 0) return ts_str_new_lit("");
  int64_t sub_n = subs ? subs->len : 0;
  int64_t cap = n + (n - 1 < sub_n ? n - 1 : sub_n);
  TsString *stack_parts[64];
  TsString **parts = cap <= 64 ? stack_parts : (TsString **)malloc((size_t)cap * sizeof(TsString *));
  if (!parts) abort();
  int64_t count = 0;
  for (int64_t i = 0; i < n; i++) {
    TsString *seg = (TsString *)ts_load_ptr(raw->data + i * TS_PTR);
    if (seg) parts[count++] = seg;
    if (i + 1 < n && i < sub_n) {
      TsString *sub = (TsString *)ts_load_ptr(subs->data + i * TS_PTR);
      if (sub) parts[count++] = sub;
    }
  }
  TsString *res = count > 0 ? ts_str_concat_n(parts, count) : ts_str_new_lit("");
  if (parts != stack_parts) free(parts);
  return res;
}

// `String.raw({ raw: "str" }, ...substitutions)` where `.raw` is a string.
TsString *ts_str_raw_str(TsString *raw, TsArray *subs) {
  if (!raw) return ts_str_new_lit("");
  ts_str_flatten(raw);
  int64_t n = raw->u16len;
  if (n <= 0) return ts_str_new_lit("");
  int64_t sub_n = subs ? subs->len : 0;
  int64_t cap = n + (n - 1 < sub_n ? n - 1 : sub_n);
  TsString *stack_parts[64];
  TsString *stack_owned[64];
  TsString **parts = cap <= 64 ? stack_parts : (TsString **)malloc((size_t)cap * sizeof(TsString *));
  TsString **owned = n <= 64 ? stack_owned : (TsString **)malloc((size_t)n * sizeof(TsString *));
  if (!parts || !owned) abort();
  int64_t count = 0;
  for (int64_t i = 0; i < n; i++) {
    TsString *ch = str_units(raw, i, i + 1);
    owned[i] = ch;
    parts[count++] = ch;
    if (i + 1 < n && i < sub_n) {
      TsString *sub = (TsString *)ts_load_ptr(subs->data + i * TS_PTR);
      if (sub) parts[count++] = sub;
    }
  }
  TsString *res = count > 0 ? ts_str_concat_n(parts, count) : ts_str_new_lit("");
  for (int64_t i = 0; i < n; i++) ts_str_drop(owned[i]);
  if (parts != stack_parts) free(parts);
  if (owned != stack_owned) free(owned);
  return res;
}

// ECMA-262 Annex B CreateHTML(string, tag, attribute, value).
TsString *ts_str_html(TsString *s, TsString *tag, TsString *attr, TsString *val) {
  const char *sb = s ? tsi_bytes(s) : "";
  int64_t slen = s ? s->len : 0;
  int64_t su16 = s ? s->u16len : 0;
  const char *tb = tag ? tsi_bytes(tag) : "";
  int64_t tlen = tag ? tag->len : 0;
  const char *ab = attr ? tsi_bytes(attr) : "";
  int64_t alen = attr ? attr->len : 0;
  const char *vb = val ? tsi_bytes(val) : "";
  int64_t vlen = val ? val->len : 0;
  int64_t vu16 = val ? val->u16len : 0;
  int64_t quotes = 0;
  if (alen > 0) {
    for (int64_t i = 0; i < vlen; i++) {
      if (vb[i] == '"') quotes++;
    }
  }
  // "<" + tag + (" " + attr + "=\"" + escaped_val + "\"")? + ">" + s + "</" + tag + ">"
  int64_t extra = alen > 0 ? (1 + alen + 2 + vlen + quotes * 5 + 1) : 0;
  int64_t total_bytes = 1 + tlen + extra + 1 + slen + 2 + tlen + 1;
  int64_t total_u16 = 1 + tlen + (alen > 0 ? (1 + alen + 2 + vu16 + quotes * 5 + 1) : 0) + 1 + su16 + 2 + tlen + 1;
  char *buf = tsi_bump_k((size_t)total_bytes + 1, TS_K_STR_DATA);
  char *p = buf;
  *p++ = '<';
  memcpy(p, tb, (size_t)tlen); p += tlen;
  if (alen > 0) {
    *p++ = ' ';
    memcpy(p, ab, (size_t)alen); p += alen;
    *p++ = '=';
    *p++ = '"';
    for (int64_t i = 0; i < vlen; i++) {
      if (vb[i] == '"') {
        memcpy(p, "&quot;", 6);
        p += 6;
      } else {
        *p++ = vb[i];
      }
    }
    *p++ = '"';
  }
  *p++ = '>';
  if (slen > 0) {
    memcpy(p, sb, (size_t)slen);
    p += slen;
  }
  *p++ = '<';
  *p++ = '/';
  memcpy(p, tb, (size_t)tlen); p += tlen;
  *p++ = '>';
  *p = '\0';
  return tsi_str_known(buf, total_bytes, total_u16);
}
