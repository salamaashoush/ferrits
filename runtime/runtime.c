// Minimal runtime for the tsllvm subset: strings, arrays, console.log.
// Nothing here is freed. A real implementation needs a GC; see README.
#include <math.h>
// Cancellation's flag is set by a thread other than the one that reads it once
// the scheduler runs tasks in parallel, so it is atomic from the start rather
// than converted later.
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unwind.h>
#include <ctype.h>
#include <locale.h>
#include <wchar.h>
#include <wctype.h>
#include <dirent.h>
#include <errno.h>
#include <sys/stat.h>
#include <unistd.h>

// A string is either flat (`data` set) or an unflattened concatenation of
// `left` and `right`. Building a string with `s = s + x` in a loop is O(n^2)
// with flat strings because every step copies the whole prefix; a rope makes
// each concatenation O(1) and pays the copy once, when the bytes are actually
// needed. This is what V8's ConsString and JSC's rope strings do.
// Every heap object starts with a reference count using Lean 4's encoding:
// positive is a thread-local count updated without atomics, negative is a
// count shared across threads and updated atomically, and zero means the
// object is persistent and refcounting skips it entirely. String literals are
// emitted as LLVM constants in read-only memory and must be zero, because a
// write to one would fault.
#define TS_RC_PERSISTENT 0

// The `kind` word every counted object carries after its count. A block on the
// free list is poisoned with 0xDD under `-DTS_RC_CHECK`, so a count that has
// gone wrong shows up as a kind outside the range its type allows, at the drop
// that made the mistake rather than several seconds later. Strings predate
// this and use `kind` for their representation instead, so their tags start
// below anything here.
// A compiler-laid-out object that is a member of a discriminated union puts
// its layout index in the high bits of `kind`, so which member a union holds
// is one load rather than a field with no shared offset. Every test of `kind`
// on such an object therefore masks first.
#define TS_KIND_MASK 0xFF
#define TS_KIND_TAG(k) ((int32_t)(((uint32_t)(k)) >> 8))

enum {
  TS_OBJ_ARRAY = 0x41,
  TS_OBJ_ITER = 0x49,
  TS_OBJ_PROMISE = 0x50,
  TS_OBJ_GEN = 0x47,
  TS_OBJ_AGEN = 0x53,
  TS_OBJ_SIGNAL = 0x43,
  TS_OBJ_GROUP = 0x52,
  TS_OBJ_MAP = 0x4D,
  TS_OBJ_PLAIN = 0x4F,
};

// A value the compiler lays out carries its count in the eight bytes *before*
// the pointer rather than as field zero.
//
// Two things make that worth the unusual shape. Every field index, struct size
// and `getelementptr` in the emitter stays exactly as it was, so adding counts
// to classes and objects changes no offsets. And an object the escape analysis
// put on the stack can carry one too: the `alloca` reserves the same eight
// bytes, zero-initialised, and a count of zero already means persistent, so
// releasing a stack object does nothing rather than freeing the frame.
#define TS_HDR 8
typedef struct TsHeader {
  int32_t rc;
  int32_t kind;
} TsHeader;

static_assert(sizeof(TsHeader) == TS_HDR, "the header must fill the eight bytes before a payload");
static_assert(alignof(TsHeader) <= TS_HDR, "a payload eight bytes past a block must leave the header aligned");

// The count and kind of a compiler-laid-out value sit in the eight bytes
// before the pointer, so reaching them is arithmetic on a `char *` and the
// compiler cannot see that the result is aligned. Every block leaves the bump
// allocator on a sixteen-byte boundary and the payload is eight past that, so
// it is; saying so here keeps the loads aligned at -O3 and keeps the one
// pointer pun the whole layout rests on in a single place.
static inline TsHeader *ts_header(void *payload) {
  return (TsHeader *)__builtin_assume_aligned((char *)payload - TS_HDR, TS_HDR);
}

// Reading a value out of a payload goes through `memcpy`. The buffer is a
// `char *`, so a typed load through it is a strict-aliasing violation that -O3
// is entitled to reorder, and the copy is one machine word that folds to a
// single load.
static inline void *ts_load_ptr(const char *at) {
  void *v;
  memcpy(&v, at, sizeof v);
  return v;
}

static inline void ts_store_ptr(char *at, void *v) {
  memcpy(at, &v, sizeof v);
}

// A flat string owns the buffer `data` points at, and that buffer came from
// the allocator as writable. The field is `const` because a literal's bytes
// live in read-only memory and nothing may write through it; only the owning
// case reaches here, so recovering the writable pointer is sound. This is the
// only place that does it.
static inline void *ts_owned(const char *p) {
  return (void *)(uintptr_t)p;
}

// `NAN` is a `float`, and every number here is a `double`, so returning it
// promotes. The value is the same; keeping the warning on is what would catch
// a real `float` creeping into an arithmetic path.
#define TS_NAN ((double)NAN)

// Which of a TsString's pointer fields are live. A view borrows another
// string's buffer instead of copying it, which is what makes split() cheap,
// and it has to keep that string alive: `left` is unused for a view, so the
// owner goes there rather than costing another word.
enum { TS_STR_FLAT = 0, TS_STR_VIEW = 1, TS_STR_ROPE = 2 };

typedef struct TsString {
  int32_t rc;
  int32_t kind;  // TS_STR_FLAT, TS_STR_VIEW or TS_STR_ROPE
  int64_t len;  // bytes
  const char *data;
  struct TsString *left;   // ROPE: left child.  VIEW: the string owning `data`.
  struct TsString *right;  // ROPE: right child.
  // JavaScript indexes strings by UTF-16 code unit, not by byte. For ASCII
  // the two coincide and `u16len == len`, which is the fast path every
  // indexing operation checks first.
  int64_t u16len;
} TsString;

static int utf8_adv(unsigned char c) {
  return c < 0x80 ? 1 : (c < 0xE0 ? 2 : (c < 0xF0 ? 3 : 4));
}

static int64_t u16_len_of(const char *d, int64_t n) {
  int64_t u = 0;
  for (int64_t i = 0; i < n;) {
    int adv = utf8_adv((unsigned char)d[i]);
    u += adv == 4 ? 2 : 1;
    i += adv;
  }
  return u;
}

// An array's payload is uniform and the compiler does not lay it out, so its
// release cannot be specialised at the site the way a class's can. `eops` is
// how it walks the payload instead: one static constant per element type,
// holding that type's pair of counting operations, or NULL when the elements
// are not counted at all.
//
// Whoever builds the array decides. That is what keeps a borrowed payload
// (`Map.keys()` hands back the map's own keys) from being released by an array
// that never took a reference to it.
typedef struct TsElemOps {
  void (*dup)(void *);
  void (*drop)(void *);
} TsElemOps;

typedef struct TsArray {
  int32_t rc;
  int32_t kind;
  int64_t len;
  int64_t cap;
  int64_t elem_size;
  char *data;
  const TsElemOps *eops;
} TsArray;

[[noreturn]] void ts_oob(int64_t index, int64_t len) {
  fprintf(stderr, "tsllvm: array index %lld out of range (length %lld)\n",
          (long long)index, (long long)len);
  exit(1);
}

// ------------------------------------------------------------- statistics
//
// `bytes` is what the program asked for and `reserved` is what was taken from
// the OS; bump chunks make the second much larger than the first for small
// objects, which is the number a peak-RSS comparison actually reflects.
// `live` and `peak` only diverge from `bytes` once something is released, so
// today they are a baseline to measure the memory system against rather than
// a measurement of it.
//
// Everything here is behind `-DTS_STATS`, which the driver passes only for
// `--stats`, so an ordinary build allocates exactly as it did before.
// What each allocation was for. Knowing that a workload is 90% string
// headers and 10% array payload decides which one is worth fixing first.
enum TsAllocKind {
  TS_K_OBJECT, TS_K_STR_HDR, TS_K_STR_DATA, TS_K_ARRAY_HDR, TS_K_ARRAY_DATA,
  TS_K_MAP, TS_K_TASK, TS_K_MISC, TS_K__N
};
#ifdef TS_STATS
static const char *const ts_kind_name[TS_K__N] = {
  "object", "str.hdr", "str.data", "arr.hdr", "arr.data", "map", "task", "misc"
};
static struct {
  uint64_t allocs;
  uint64_t bytes;
  uint64_t reserved;
  uint64_t live;
  uint64_t peak;
  uint64_t k_allocs[TS_K__N];
  uint64_t k_bytes[TS_K__N];
} ts_stats;

static void stat_req_k(size_t n, enum TsAllocKind k) {
  ts_stats.allocs++;
  ts_stats.bytes += n;
  ts_stats.live += n;
  if (ts_stats.live > ts_stats.peak) ts_stats.peak = ts_stats.live;
  ts_stats.k_allocs[k]++;
  ts_stats.k_bytes[k] += n;
}
static void stat_reserve(size_t n) { ts_stats.reserved += n; }
static void stat_release(size_t n) { ts_stats.live -= n; }

static void ts_stats_dump(void) {
  fprintf(stderr,
          "tsllvm-stats allocs=%llu bytes=%llu reserved=%llu peak=%llu live=%llu\n",
          (unsigned long long)ts_stats.allocs, (unsigned long long)ts_stats.bytes,
          (unsigned long long)ts_stats.reserved, (unsigned long long)ts_stats.peak,
          (unsigned long long)ts_stats.live);
  for (int i = 0; i < TS_K__N; i++) {
    if (!ts_stats.k_allocs[i]) continue;
    fprintf(stderr, "tsllvm-stats   %-9s allocs=%-10llu bytes=%llu\n",
            ts_kind_name[i], (unsigned long long)ts_stats.k_allocs[i],
            (unsigned long long)ts_stats.k_bytes[i]);
  }
}
__attribute__((constructor)) static void ts_stats_install(void) {
  atexit(ts_stats_dump);
}
uint64_t ts_stats_live(void) { return ts_stats.live; }
#else
uint64_t ts_stats_live(void) { return 0; }
#define stat_req_k(n, k) ((void)0)
#define stat_reserve(n)  ((void)0)
#define stat_release(n)  ((void)0)
#endif

static void *xalloc_k(size_t n, [[maybe_unused]] enum TsAllocKind k) {
  void *p = calloc(1, n ? n : 1);
  if (!p) {
    fputs("tsllvm: out of memory\n", stderr);
    exit(1);
  }
  stat_req_k(n ? n : 1, k);
  stat_reserve(n ? n : 1);
  return p;
}
#define xalloc(n) xalloc_k((n), TS_K_MISC)

// Nothing is ever freed (there is no GC yet), so object allocation is a
// pointer bump inside 1 MiB chunks rather than a malloc call. Escaping objects
// and rope nodes both come from here.
#define TS_CHUNK (1u << 20)
static char *bump_ptr = NULL;
static size_t bump_left = 0;

// Segregated free lists over the bump chunks.
//
// A pointer bump cannot hand anything back, which is the whole reason nothing
// was ever freed. Recycling through a per-size-class list keeps allocation at
// a load and a store on the hot path, which is what Perceus's reuse analysis
// needs: freeing a value and immediately allocating one the same size has to
// hit the same address rather than walking a general-purpose allocator.
//
// Sizes above the small limit go straight to malloc so a large buffer can be
// returned to the OS instead of pinning a chunk forever.
#define TS_SMALL_MAX 1024
#define TS_NCLASS    (TS_SMALL_MAX / 16 + 1)
static void *ts_free_list[TS_NCLASS];

// The tail of a retired chunk would otherwise be stranded. Cutting it into
// the free list for its own size class costs one push and reclaims what a
// large allocation arriving at an awkward moment used to waste.
static void bump_retire_tail(void) {
  size_t left = bump_left & ~(size_t)15;
  if (left < 16 || left >= TS_SMALL_MAX) return;
  size_t c = left >> 4;
  ts_store_ptr(bump_ptr, ts_free_list[c]);
  ts_free_list[c] = bump_ptr;
}

static void *raw_alloc(size_t n) {  // `n` is already a multiple of 16
  size_t c = n >> 4;
  if (c < TS_NCLASS) {
    void *p = ts_free_list[c];
    if (p) {
      ts_free_list[c] = ts_load_ptr(p);
      return p;
    }
  } else {
    void *p = malloc(n);
    if (!p) {
      fputs("tsllvm: out of memory\n", stderr);
      exit(1);
    }
    stat_reserve(n);
    return p;
  }
  if (n > bump_left) {
    bump_retire_tail();
    size_t chunk = n > TS_CHUNK ? n : TS_CHUNK;
    bump_ptr = malloc(chunk);
    if (!bump_ptr) {
      fputs("tsllvm: out of memory\n", stderr);
      exit(1);
    }
    bump_left = chunk;
    stat_reserve(chunk);
  }
  void *p = bump_ptr;
  bump_ptr += n;
  bump_left -= n;
  return p;
}

// Under -DTS_RC_CHECK a freed block is filled with a pattern before it goes
// back on the list, so a read through a stale pointer returns something that
// cannot be mistaken for a live value, and the count is checked for going
// negative. Emitting dup and drop from the compiler is the part most likely to
// be wrong, and without this a mistake is silent corruption rather than a
// failing test.
#ifdef TS_RC_CHECK
#define TS_POISON 0xDD
[[noreturn]] static void rc_fail(const char *what, const void *p) {
  fprintf(stderr, "tsllvm: reference counting bug: %s (%p)\n", what, p);
  abort();
}
#endif

static void raw_free(void *p, size_t n) {
  n = (n + 15) & ~(size_t)15;
#ifdef TS_RC_CHECK
  memset(p, TS_POISON, n);
#endif
  size_t c = n >> 4;
  if (c < TS_NCLASS) {
    ts_store_ptr(p, ts_free_list[c]);
    ts_free_list[c] = p;
    return;
  }
  free(p);
}

static void *bump_k(size_t n, [[maybe_unused]] enum TsAllocKind k) {
  n = (n + 15) & ~(size_t)15;
  void *p = raw_alloc(n);
  stat_req_k(n, k);
  return p;
}
#define bump(n) bump_k((n), TS_K_MISC)

// Paired with bump_k: releases an allocation back to its size class.
static void bump_free(void *p, size_t n) {
  n = (n + 15) & ~(size_t)15;
  stat_release(n);
  raw_free(p, n);
}

[[noreturn]] static void trap(const char *msg) {
  fprintf(stderr, "tsllvm: %s\n", msg);
  exit(1);
}

const char *ts_str_flatten(TsString *s);
void ts_str_drop(TsString *s);
void ts_str_dup(TsString *s);
typedef struct TsIter TsIter;

void *ts_alloc(int64_t size) {
  char *raw = bump_k((size_t)size + TS_HDR, TS_K_OBJECT);
  memset(raw, 0, (size_t)size + TS_HDR);
  TsHeader *h = ts_header(raw + TS_HDR);
  h->rc = 1;
  h->kind = TS_OBJ_PLAIN;
  return raw + TS_HDR;
}

void ts_obj_dup(void *p) {
  if (!p) return;
  TsHeader *h = ts_header(p);
  if (h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("dup of an object whose count is already negative", p);
  if ((h->kind & TS_KIND_MASK) != TS_OBJ_PLAIN)
    rc_fail("dup of an object with a corrupt kind, probably already freed", p);
#endif
  h->rc++;
}

/// Drops one reference and answers whether that was the last one. The fields a
/// layout has to release before it goes back are emitted by the compiler,
/// which knows them; only the count lives here.
int32_t ts_obj_release(void *p) {
  if (!p) return 0;
  TsHeader *h = ts_header(p);
  if (h->rc == TS_RC_PERSISTENT) return 0;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("drop of an object whose count is already negative", p);
  if ((h->kind & TS_KIND_MASK) != TS_OBJ_PLAIN)
    rc_fail("drop of an object with a corrupt kind, probably already freed", p);
#endif
  return --h->rc == 0;
}

void ts_free(void *p, int64_t size) {
  if (!p) return;
  bump_free((char *)p - TS_HDR, (size_t)size + TS_HDR);
}

// ---------------------------------------------------------------- strings

static TsString *str_alloc(char *data, int64_t len) {
  TsString *s = bump_k(sizeof(TsString), TS_K_STR_HDR);
  s->rc = 1;
  s->kind = TS_STR_FLAT;
  s->len = len;
  s->data = data;
  s->left = NULL;
  s->right = NULL;
  s->u16len = u16_len_of(data, len);
  return s;
}

/// Byte offset of a UTF-16 index. Landing inside a surrogate pair yields the
/// start of that code point.
static int64_t byte_at(const TsString *s, int64_t idx) {
  const char *d = s->data;
  if (s->u16len == s->len) return idx < 0 ? 0 : (idx > s->len ? s->len : idx);
  int64_t u = 0;
  for (int64_t i = 0; i < s->len;) {
    if (u >= idx) return i;
    int adv = utf8_adv((unsigned char)d[i]);
    u += adv == 4 ? 2 : 1;
    i += adv;
  }
  return s->len;
}

static int64_t u16_at(const TsString *s, int64_t byte) {
  if (s->u16len == s->len) return byte;
  return u16_len_of(s->data, byte);
}

// Releasing a string releases whatever it borrows: a view holds its owner
// alive, a rope holds both children, and a flat string owns its bytes.
//
// The walk is iterative along the left spine. `s = s + x` in a loop builds a
// rope whose depth is the iteration count and split() chains views, so
// recursing on those would overflow the stack on exactly the inputs this is
// meant to handle. Right children of a rope are shallow, so they recurse.
void ts_str_drop(TsString *s) {
  while (s) {
    if (s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
    if (s->rc < 0) rc_fail("drop of a string whose count is already negative", s);
    if (s->kind < TS_STR_FLAT || s->kind > TS_STR_ROPE)
      rc_fail("drop of a string with a corrupt kind, probably already freed", s);
#endif
    if (--s->rc > 0) return;
    TsString *next = NULL;
    switch (s->kind) {
      case TS_STR_VIEW:
        next = s->left;
        break;
      case TS_STR_ROPE:
        ts_str_drop(s->right);
        next = s->left;
        break;
      default:  // TS_STR_FLAT owns its buffer
        if (s->data) bump_free(ts_owned(s->data), (size_t)s->len + 1);
        break;
    }
    bump_free(s, sizeof(TsString));
    s = next;
  }
}

void ts_str_dup(TsString *s) {
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a string whose count is already negative", s);
  if (s->kind < TS_STR_FLAT || s->kind > TS_STR_ROPE)
    rc_fail("dup of a string with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

int64_t ts_str_u16_len(TsString *s) {
  ts_str_flatten(s);
  return s->u16len;
}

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

const char *ts_str_flatten(TsString *s) {
  if (s->data) return s->data;
  char *buf = bump_k((size_t)s->len + 1, TS_K_STR_DATA);
  char *out = buf;
  rope_copy(s, &out);
  *out = 0;
  s->data = buf;
  // The children have been copied out and the node now owns its bytes, so the
  // references it held have to go. Clearing the fields without releasing them
  // is what would strand the whole left spine of a concatenation loop.
  TsString *l = s->left, *r = s->right;
  s->kind = TS_STR_FLAT;
  s->left = NULL;
  s->right = NULL;
  ts_str_drop(l);
  ts_str_drop(r);
  return buf;
}

// Short results are flattened eagerly: a rope node costs more than the copy.
#define TS_ROPE_MIN 32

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
TsString *ts_str_concat(TsString *a, TsString *b) {
  int64_t n = a->len + b->len;
  if (n == a->len) {
    ts_str_dup(a);
    return a;
  }
  if (n == b->len) {
    ts_str_dup(b);
    return b;
  }
  if (n < TS_ROPE_MIN) {
    char *buf = bump_k((size_t)n + 1, TS_K_STR_DATA);
    memcpy(buf, ts_str_flatten(a), (size_t)a->len);
    memcpy(buf + a->len, ts_str_flatten(b), (size_t)b->len);
    buf[n] = 0;
    return str_alloc(buf, n);
  }
  TsString *s = bump_k(sizeof(TsString), TS_K_STR_HDR);
  s->rc = 1;
  s->len = n;
  s->data = NULL;
  s->kind = TS_STR_ROPE;
  s->left = a;
  s->right = b;
  ts_str_dup(a);
  ts_str_dup(b);
  s->u16len = a->u16len + b->u16len;
  return s;
}

int32_t ts_str_eq(TsString *a, TsString *b) {
  if (a->len != b->len) return 0;
  return memcmp(ts_str_flatten(a), ts_str_flatten(b), (size_t)a->len) == 0;
}

// ECMAScript Number::toString(10), spec section "Number::toString".
// Step 1 finds the shortest decimal that round-trips; steps 2+ apply the
// spec's fixed-vs-exponential formatting rules, which %g does not match.
TsString *ts_num_to_str(double x) {
  char buf[64], out[64];
  if (isnan(x)) return str_alloc(strcpy(bump_k(4, TS_K_STR_DATA), "NaN"), 3);
  if (isinf(x)) {
    const char *s = x > 0 ? "Infinity" : "-Infinity";
    int64_t n = (int64_t)strlen(s);
    return str_alloc(memcpy(bump_k((size_t)n + 1, TS_K_STR_DATA), s, (size_t)n + 1), n);
  }
  if (x == 0) return str_alloc(strcpy(bump_k(2, TS_K_STR_DATA), "0"), 1);

  for (int prec = 0; prec <= 17; prec++) {
    snprintf(buf, sizeof buf, "%.*e", prec, x);
    if (strtod(buf, NULL) == x) break;
  }

  const char *p = buf;
  int neg = 0;
  if (*p == '-') { neg = 1; p++; }
  char digits[32];
  int k = 0;
  for (; *p && *p != 'e'; p++)
    if (*p != '.') digits[k++] = *p;
  int n = atoi(p + 1) + 1;  // value == 0.digits * 10^n
  while (k > 1 && digits[k - 1] == '0') k--;
  digits[k] = 0;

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
    o += snprintf(o, 12, "e%c%d", n - 1 >= 0 ? '+' : '-', abs(n - 1));
  }
  *o = 0;
  int64_t len = o - out;
  return str_alloc(memcpy(bump_k((size_t)len + 1, TS_K_STR_DATA), out, (size_t)len + 1), len);
}

// Integers skip the shortest-round-trip search entirely.
TsString *ts_int_to_str(int64_t v) {
  char buf[24];
  int n = snprintf(buf, sizeof buf, "%lld", (long long)v);
  return str_alloc(memcpy(bump_k((size_t)n + 1, TS_K_STR_DATA), buf, (size_t)n + 1), n);
}

TsString *ts_bool_to_str(int32_t b) {
  const char *s = b ? "true" : "false";
  int64_t n = (int64_t)strlen(s);
  return str_alloc(memcpy(bump_k((size_t)n + 1, TS_K_STR_DATA), s, (size_t)n + 1), n);
}

// ----------------------------------------------------------------- arrays

TsArray *ts_array_new(int64_t elem_size, int64_t len, const TsElemOps *eops) {
  // The header stays on the general allocator rather than the bump chunks.
  // Recycling it through a size class is faster on a workload that churns
  // small arrays (300k three-element arrays: 9 ms against 13 ms), and slower
  // on one that keeps a single large one (`03_array_write`: 4 ms against 2 ms,
  // reproducibly, with the emitted code identical either way). Header reuse
  // belongs with Perceus's reuse analysis, where the allocator can be measured
  // as a whole rather than one object at a time.
  TsArray *a = xalloc_k(sizeof(TsArray), TS_K_ARRAY_HDR);
  a->rc = 1;
  a->kind = TS_OBJ_ARRAY;
  a->len = len;
  a->cap = len < 8 ? 8 : len;
  a->elem_size = elem_size;
  // The payload has to arrive zeroed: a slot past `len` is read as a hole and
  // a counted one is released, and neither survives reading uninitialised
  // memory. It also comes from malloc rather than the bump chunks, so a large
  // one goes back to the OS instead of pinning a chunk.
  a->data = xalloc_k((size_t)(a->cap * elem_size), TS_K_ARRAY_DATA);
  a->eops = eops;
  return a;
}

void ts_array_dup(TsArray *a) {
  if (!a || a->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (a->rc < 0) rc_fail("dup of an array whose count is already negative", a);
  if (a->kind != TS_OBJ_ARRAY)
    rc_fail("dup of an array with a corrupt kind, probably already freed", a);
#endif
  a->rc++;
}

void ts_array_drop(TsArray *a) {
  if (!a || a->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (a->rc < 0) rc_fail("drop of an array whose count is already negative", a);
  if (a->kind != TS_OBJ_ARRAY)
    rc_fail("drop of an array with a corrupt kind, probably already freed", a);
#endif
  if (--a->rc > 0) return;
  if (a->eops) {
    for (int64_t i = 0; i < a->len; i++)
      a->eops->drop(ts_load_ptr(a->data + i * a->elem_size));
  }
  stat_release((size_t)(a->cap * a->elem_size));
#ifdef TS_RC_CHECK
  memset(a->data, TS_POISON, (size_t)(a->cap * a->elem_size));
#endif
  free(a->data);
  a->data = NULL;
  stat_release(sizeof(TsArray));
#ifdef TS_RC_CHECK
  memset(a, TS_POISON, sizeof(TsArray));
#endif
  free(a);
}

/// Every element a new array copied out of an existing one is a second
/// reference to the same value, so it needs a count of its own. The
/// destination's own `eops` decides, not the source's: an array that will not
/// release its payload must not retain it either, and one that will must,
/// whichever array the bytes were copied from.
static void array_retain_all(TsArray *r) {
  if (!r->eops) return;
  for (int64_t i = 0; i < r->len; i++)
    r->eops->dup(ts_load_ptr(r->data + i * r->elem_size));
}

// The element operations for the types the runtime itself builds arrays of.
// The compiler names these directly; a class gets one emitted alongside its
// release function.
// A table holds `void (*)(void *)`, and the counting functions take their own
// pointer type. Casting between the two is undefined even where every ABI
// passes pointers the same way, and it is what control-flow integrity checks
// for, so each entry gets a shim the optimiser inlines rather than a cast.
#define TS_ELEM_OPS(table, type, dup, drop)              \
  static void table##_dup(void *p) { dup((type *)p); }   \
  static void table##_drop(void *p) { drop((type *)p); } \
  extern const TsElemOps table;                          \
  const TsElemOps table = { table##_dup, table##_drop }

TS_ELEM_OPS(ts_elem_str, TsString, ts_str_dup, ts_str_drop);
TS_ELEM_OPS(ts_elem_array, TsArray, ts_array_dup, ts_array_drop);
void ts_iter_dup(TsIter *it);
void ts_iter_drop(TsIter *it);
TS_ELEM_OPS(ts_elem_iter, TsIter, ts_iter_dup, ts_iter_drop);

// The memset looks like waste for a push, which overwrites its slot straight
// away, but taking it out measured slower: it faults the new pages in one
// sequential sweep instead of one at a time under the fill loop.
static void grow_to(TsArray *a, int64_t cap) {
  int64_t n = a->cap ? a->cap : 8;
  while (n < cap) n *= 2;
  char *d = realloc(a->data, (size_t)(n * a->elem_size));
  if (!d) trap("out of memory");
  stat_req_k((size_t)((n - a->cap) * a->elem_size), TS_K_ARRAY_DATA);
  stat_reserve((size_t)((n - a->cap) * a->elem_size));
  memset(d + a->cap * a->elem_size, 0, (size_t)((n - a->cap) * a->elem_size));
  a->data = d;
  a->cap = n;
}

// Called only on the slow path of a store: `index` is at or past `len`.
// Assigning past the end of a JS array extends it; the gap is zero-filled
// rather than left as holes, since this subset has no `undefined`.
char *ts_array_ensure(TsArray *a, int64_t index) {
  if (index < 0) ts_oob(index, a->len);
  if (index >= a->cap) grow_to(a, index + 1);
  if (index >= a->len) {
    memset(a->data + a->len * a->elem_size, 0,
           (size_t)((index + 1 - a->len) * a->elem_size));
    a->len = index + 1;
  }
  return a->data;
}

void *ts_array_push_slot(TsArray *a) {
  if (a->len == a->cap) grow_to(a, a->cap + 1);
  return a->data + a->len++ * a->elem_size;
}

// --------------------------------------------------------------- exceptions
//
// Table driven, the way clang, gcc, rustc and swiftc all do it. `throw` raises
// an `_Unwind_Exception` carrying our own class word; the unwinder walks DWARF
// CFI, runs the cleanup pads `emit.rs` puts on every frame that owns a counted
// value, and stops at the first catch-all. Nothing is written before a call
// and there is no handler stack, so a `try` that never throws costs nothing.
//
// `__gxx_personality_v0` does the walking. A foreign exception needs no LSDA
// parsed and no type matching, because JavaScript's `catch` takes everything;
// `runtime/probes/foreign_unwind.sh` is the proof and wants re-running on any
// new platform.

typedef struct TsExc {
  struct _Unwind_Exception hdr;
} TsExc;

// "TSLLVM\0\0": not C++'s class word, so the personality treats it as foreign.
#define TS_EXC_CLASS 0x54534C4C564D0000ULL

// The thrown value itself never lives in the header. A catch reads it here
// before anything else can raise, which is what lets the header be freed the
// moment a handler takes control.
static void *ts_exc = NULL;
// How to count what was thrown, from the type at the `throw` site. A value
// thrown once and caught once needs none of this, and neither does a value
// that is not counted. It exists because a rejected promise hands the same
// value to every `await` of it, and each of those takes ownership of it.
static const TsElemOps *ts_exc_ops = NULL;

static void exc_cleanup(_Unwind_Reason_Code r, struct _Unwind_Exception *e) {
  (void)r;
  bump_free(e, sizeof(TsExc));
}

void *ts_current_exc(void) { return ts_exc; }

// A catch pad's first act, and the reason libc++abi's own handler stack is
// deliberately not involved. `__cxa_begin_catch` held across a handler body
// calls `std::terminate` as soon as that body raises again, and
// `catch (e) { throw e }` does exactly that. Deleting the exception here
// keeps the accounting ours and costs one call.
// `runtime/probes/nested_foreign_catch.sh` is the measurement.
void ts_exc_release(void *hdr) {
  _Unwind_DeleteException((struct _Unwind_Exception *)hdr);
}

// Where `message` sits inside an Error, in bytes. Subclassing `Error` makes it
// polymorphic and puts the vtable pointer in slot zero, moving the message
// along; only the compiler knows which, so it says so once at startup. Reading
// offset zero unconditionally printed the vtable pointer as a string, which on
// a thrown subclass wrote whatever followed it in memory to stderr.
static size_t error_msg_off = 0;
static size_t error_size = 0;
static void *error_vtable = NULL;
static const TsElemOps *error_ops = NULL;

void ts_set_error_layout(int64_t off, int64_t size, void *vtable,
                         const TsElemOps *ops) {
  error_msg_off = (size_t)off;
  error_size = (size_t)size;
  error_vtable = vtable;
  error_ops = ops;
}

// The message of a thrown Error, or NULL when there is none to print. Read
// through memcpy: the offset is a multiple of eight and the object is aligned,
// but nothing in the types says so and a cast asserts an alignment the
// compiler cannot check.
static TsString *error_message(void *exc) {
  if (!exc) return NULL;
  TsString *msg;
  memcpy(&msg, (const char *)exc + error_msg_off, sizeof msg);
  return msg;
}

static void print_error(const char *what, void *exc) {
  TsString *msg = error_message(exc);
  fputs(what, stderr);
  if (msg) {
    fputs(": ", stderr);
    fwrite(ts_str_flatten(msg), 1, (size_t)msg->len, stderr);
  }
  fputc('\n', stderr);
}

[[noreturn]] void ts_throw(void *exc, const TsElemOps *ops) {
  ts_exc = exc;
  ts_exc_ops = ops;
  TsExc *e = bump_k(sizeof(TsExc), TS_K_MISC);
  e->hdr.exception_class = TS_EXC_CLASS;
  e->hdr.exception_cleanup = exc_cleanup;
  _Unwind_RaiseException(&e->hdr);
  // Phase one found no catch-all anywhere on the stack, so nothing has been
  // unwound yet and this is still the throwing frame. That makes it the one
  // place an uncaught throw can be reported from.
  print_error("Uncaught Error", exc);
  exit(1);
}

// -------------------------------------------------------------------- time

int64_t ts_now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

// ------------------------------------------------------------- console.log

static int log_first = 1;
static FILE *log_out = NULL;

void ts_log_begin(void) {
  log_first = 1;
  log_out = stdout;
}
void ts_err_begin(void) {
  log_first = 1;
  log_out = stderr;
}
void ts_log_end(void) { fputc('\n', log_out ? log_out : stdout); }
void ts_err_end(void) { ts_log_end(); }

static void sep(void) {
  if (!log_out) log_out = stdout;
  if (!log_first) fputc(' ', log_out);
  log_first = 0;
}

void ts_log_str(TsString *s) {
  sep();
  fwrite(ts_str_flatten(s), 1, (size_t)s->len, log_out);
}

void ts_log_num(double x) {
  sep();
  // `console.log(-0)` shows the sign; `String(-0)` does not. Both are JS.
  if (x == 0 && signbit(x)) {
    fputs("-0", log_out);
    return;
  }
  TsString *s = ts_num_to_str(x);
  fwrite(ts_str_flatten(s), 1, (size_t)s->len, log_out);
}

void ts_log_int(int64_t v) {
  char buf[24];
  int n = snprintf(buf, sizeof buf, "%lld", (long long)v);
  sep();
  fwrite(buf, 1, (size_t)n, log_out);
}

void ts_log_bool(int32_t b) {
  sep();
  fputs(b ? "true" : "false", log_out);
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

static int64_t clamp_index(double v, int64_t len) {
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
/// `cstr` below relies on to decide whether a copy is needed.
static TsString *str_sub(TsString *s, int64_t from, int64_t to) {
  if (to < from) to = from;
  const char *base = ts_str_flatten(s);
  int64_t n = to - from;
  TsString *v = bump_k(sizeof(TsString), TS_K_STR_HDR);
  v->rc = 1;
  v->kind = TS_STR_VIEW;
  v->len = n;
  v->data = base + from;
  v->left = s;  // the owner of `data`, kept alive for as long as the view is
  ts_str_dup(s);
  v->right = NULL;
  // An all-ASCII parent has all-ASCII slices, so the scan is skipped.
  v->u16len = (s->u16len == s->len) ? n : u16_len_of(base + from, n);
  return v;
}

/// A NUL-terminated view of the bytes, for the C library. Slices usually
/// already end at a terminator or at a byte that happens to be zero; only the
/// remaining cases copy.
static const char *cstr(TsString *s) {
  const char *d = ts_str_flatten(s);
  if (d[s->len] == 0) return d;
  char *buf = bump((size_t)s->len + 1);
  memcpy(buf, d, (size_t)s->len);
  buf[s->len] = 0;
  return buf;
}

TsString *ts_str_slice(TsString *s, double a, double b, int32_t has_b) {
  ts_str_flatten(s);
  int64_t from = clamp_index(a, s->u16len);
  int64_t to = has_b ? clamp_index(b, s->u16len) : s->u16len;
  return str_sub(s, byte_at(s, from), byte_at(s, to));
}

TsString *ts_str_substring(TsString *s, double a, double b, int32_t has_b) {
  ts_str_flatten(s);
  int64_t from = clamp_index(a < 0 ? 0 : a, s->u16len);
  int64_t to = has_b ? clamp_index(b < 0 ? 0 : b, s->u16len) : s->u16len;
  if (from > to) {
    int64_t t = from;
    from = to;
    to = t;
  }
  return str_sub(s, byte_at(s, from), byte_at(s, to));
}

/// Searching byte by byte with `memcmp` costs a call per position. Anchoring
/// on the needle's first byte with `memchr` lets the C library use its vector
/// path, which is most of the difference on multi-megabyte inputs.
static int64_t find_sub(const char *h, int64_t hn, const char *n, int64_t nn, int64_t from) {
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

double ts_str_index_of(TsString *s, TsString *n, double from) {
  ts_str_flatten(s);
  int64_t f = byte_at(s, clamp_index(from < 0 ? 0 : from, s->u16len));
  int64_t at = find_sub(s->data, s->len, ts_str_flatten(n), n->len, f);
  return at < 0 ? -1 : (double)u16_at(s, at);
}

double ts_str_last_index_of(TsString *s, TsString *n) {
  const char *h = ts_str_flatten(s);
  const char *nd = ts_str_flatten(n);
  for (int64_t i = s->len - n->len; i >= 0; i--)
    if (memcmp(h + i, nd, (size_t)n->len) == 0) return (double)u16_at(s, i);
  return -1;
}

int32_t ts_str_starts_with(TsString *s, TsString *p) {
  return s->len >= p->len && memcmp(ts_str_flatten(s), ts_str_flatten(p), (size_t)p->len) == 0;
}

int32_t ts_str_ends_with(TsString *s, TsString *p) {
  return s->len >= p->len &&
         memcmp(ts_str_flatten(s) + s->len - p->len, ts_str_flatten(p), (size_t)p->len) == 0;
}

int32_t ts_str_includes(TsString *s, TsString *n) {
  return find_sub(ts_str_flatten(s), s->len, ts_str_flatten(n), n->len, 0) >= 0;
}

static uint32_t utf8_decode(const char *d, int adv) {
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

static int utf8_encode(uint32_t cp, char *out) {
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

/// Case mapping goes through the C library's wide-character tables, so
/// accented Latin, Greek and Cyrillic map the way JavaScript maps them rather
/// than being left alone by a byte-wise `toupper`.
static TsString *map_case(TsString *s, int up) {
  const char *d = ts_str_flatten(s);
  if (s->u16len == s->len) {  // ASCII fast path
    char *buf = bump((size_t)s->len + 1);
    for (int64_t i = 0; i < s->len; i++) {
      unsigned char c = (unsigned char)d[i];
      buf[i] = (char)(up ? toupper(c) : tolower(c));
    }
    buf[s->len] = 0;
    return str_alloc(buf, s->len);
  }
  char *buf = bump((size_t)s->len * 4 + 8);
  int64_t n = 0;
  for (int64_t i = 0; i < s->len;) {
    int adv = utf8_adv((unsigned char)d[i]);
    uint32_t cp = utf8_decode(d + i, adv);
    const uint32_t *sp = up ? special_upper_of(cp) : NULL;
    if (sp) {
      for (int k = 0; k < 3 && sp[k]; k++) n += utf8_encode(sp[k], buf + n);
    } else {
      wint_t m = up ? towupper((wint_t)cp) : towlower((wint_t)cp);
      n += utf8_encode((uint32_t)m, buf + n);
    }
    i += adv;
  }
  buf[n] = 0;
  return str_alloc(buf, n);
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
  return str_sub(s, a, b);
}

TsString *ts_str_repeat(TsString *s, double n) {
  int64_t k = to_integer(n);
  if (k < 0) trap("repeat count must not be negative");
  // `"x".repeat(Infinity)` saturates to the largest integer, and the length
  // would overflow before anything tried to allocate it.
  if (k > 0 && s->len > 0 && k > (INT64_MAX - 1) / s->len) {
    trap("repeated string is too long");
  }
  int64_t total = s->len * k;
  char *buf = bump((size_t)total + 1);
  const char *d = ts_str_flatten(s);
  for (int64_t i = 0; i < k; i++) memcpy(buf + i * s->len, d, (size_t)s->len);
  buf[total] = 0;
  return str_alloc(buf, total);
}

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
    if (produced + units > fill) break;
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
  bump_free(fillbuf, (size_t)(fill + 2) * 4);
  return str_alloc(buf, total);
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

  int64_t hits = 0;
  for (int64_t i = 0; i + from->len <= s->len;) {
    int64_t at = find_sub(h, s->len, f, from->len, i);
    if (at < 0) break;
    hits++;
    i = at + from->len;
    if (!all) break;
  }
  if (hits == 0) {
    ts_str_dup(s);
    return s;
  }

  int64_t total = s->len + hits * (to->len - from->len);
  char *buf = bump((size_t)total + 1);
  int64_t n = 0, i = 0, left = hits;
  while (i < s->len) {
    int64_t at = left > 0 ? find_sub(h, s->len, f, from->len, i) : -1;
    if (at < 0) {
      memcpy(buf + n, h + i, (size_t)(s->len - i));
      n += s->len - i;
      break;
    }
    memcpy(buf + n, h + i, (size_t)(at - i));
    n += at - i;
    memcpy(buf + n, t, (size_t)to->len);
    n += to->len;
    i = at + from->len;
    left--;
  }
  buf[n] = 0;
  return str_alloc(buf, n);
}

/// The UTF-16 code unit at `i`, including the surrogate halves of an
/// astral code point.
double ts_str_char_code_at(TsString *s, double i) {
  ts_str_flatten(s);
  int64_t k = to_integer(i);
  if (k < 0 || k >= s->u16len) return TS_NAN;
  if (s->u16len == s->len) return (double)(unsigned char)s->data[k];
  const char *d = s->data;
  int64_t u = 0;
  for (int64_t b = 0; b < s->len;) {
    int adv = utf8_adv((unsigned char)d[b]);
    int64_t units = adv == 4 ? 2 : 1;
    if (k < u + units) {
      uint32_t cp = 0;
      switch (adv) {
        case 1: cp = (unsigned char)d[b]; break;
        case 2: cp = ((uint32_t)(unsigned char)d[b] & 0x1Fu) << 6 | ((uint32_t)(unsigned char)d[b + 1] & 0x3Fu); break;
        case 3:
          cp = ((uint32_t)(unsigned char)d[b] & 0x0Fu) << 12 | ((uint32_t)(unsigned char)d[b + 1] & 0x3Fu) << 6 |
               ((unsigned char)d[b + 2] & 0x3F);
          break;
        default:
          cp = ((uint32_t)(unsigned char)d[b] & 0x07u) << 18 | ((uint32_t)(unsigned char)d[b + 1] & 0x3Fu) << 12 |
               ((uint32_t)(unsigned char)d[b + 2] & 0x3Fu) << 6 | ((uint32_t)(unsigned char)d[b + 3] & 0x3Fu);
          break;
      }
      if (units == 2) {
        cp -= 0x10000;
        return (double)(k == u ? 0xD800 + (cp >> 10) : 0xDC00 + (cp & 0x3FF));
      }
      return (double)cp;
    }
    u += units;
    b += adv;
  }
  return TS_NAN;
}

TsString *ts_str_char_at(TsString *s, double i) {
  ts_str_flatten(s);
  int64_t k = to_integer(i);
  if (k < 0 || k >= s->u16len) return str_alloc(bump(1), 0);
  return str_sub(s, byte_at(s, k), byte_at(s, k + 1));
}

// `String.fromCharCode`, finished but not yet reachable: nothing in
// `builtins.rs` exposes it, so no emitted call names it. Kept rather than
// deleted because the code is complete and the missing half is one line.
[[maybe_unused]] static TsString *ts_str_from_char_code(double c) {
  char *b = bump(2);
  b[0] = (char)(int)c;
  b[1] = 0;
  return str_alloc(b, 1);
}

int32_t ts_str_cmp(TsString *a, TsString *b) {
  int64_t n = a->len < b->len ? a->len : b->len;
  int r = memcmp(ts_str_flatten(a), ts_str_flatten(b), (size_t)n);
  if (r) return r < 0 ? -1 : 1;
  return a->len == b->len ? 0 : (a->len < b->len ? -1 : 1);
}

double ts_str_to_num(TsString *s) {
  const char *d = cstr(s);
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
  const char *d = cstr(s);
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
  const char *d = cstr(s);
  char *end = NULL;
  double v = strtod(d, &end);
  return end == d ? TS_NAN : v;
}

// -------------------------------------------------------- array methods
//
// `kind` describes the element so one C implementation can serve every
// element type: 0 = double, 1 = string, 2 = pointer, 3 = bool, 4 = i64.
enum { K_F64 = 0, K_STR = 1, K_PTR = 2, K_BOOL = 3, K_I64 = 4 };

TsString *ts_str_new_lit(const char *lit);

static TsString *elem_to_str(const char *p, int32_t kind) {
  switch (kind) {
    case K_F64: {
      double v;
      memcpy(&v, p, sizeof v);
      return ts_num_to_str(v);
    }
    case K_STR: return ts_load_ptr(p);
    case K_BOOL: return ts_bool_to_str(*(const int8_t *)p);
    case K_I64: {
      int64_t v;
      memcpy(&v, p, sizeof v);
      return ts_int_to_str(v);
    }
    default: return ts_str_new_lit("[object]");
  }
}

TsString *ts_str_new_lit(const char *lit) {
  int64_t n = (int64_t)strlen(lit);
  char *b = bump((size_t)n + 1);
  memcpy(b, lit, (size_t)n + 1);
  return str_alloc(b, n);
}

/// `elem_to_str` hands back the array's own element for a string array and a
/// freshly built one for every other kind, so which of the two the fold owns
/// depends on `kind`. Both have to end up owned here, because the fold drops
/// each intermediate it produces: without that the whole left spine of the
/// concatenation stays alive, which is a leak proportional to the array.
TsString *ts_array_join(TsArray *a, TsString *sep, int32_t kind) {
  if (a->len == 0) return ts_str_new_lit("");
  TsString *acc = elem_to_str(a->data, kind);
  if (kind == K_STR) ts_str_dup(acc);
  for (int64_t i = 1; i < a->len; i++) {
    TsString *joined = ts_str_concat(acc, sep);
    ts_str_drop(acc);
    TsString *e = elem_to_str(a->data + i * a->elem_size, kind);
    acc = ts_str_concat(joined, e);
    ts_str_drop(joined);
    if (kind != K_STR) ts_str_drop(e);
  }
  return acc;
}

TsArray *ts_array_slice(TsArray *a, double from, double to, int32_t has_to) {
  int64_t f = clamp_index(from, a->len);
  int64_t t = has_to ? clamp_index(to, a->len) : a->len;
  if (t < f) t = f;
  TsArray *r = ts_array_new(a->elem_size, t - f, a->eops);
  memcpy(r->data, a->data + f * a->elem_size, (size_t)((t - f) * a->elem_size));
  array_retain_all(r);
  return r;
}

TsArray *ts_array_concat(TsArray *a, TsArray *b) {
  // Either source may be the one carrying counted elements; taking whichever
  // does makes the result retain and release the whole payload, which is right
  // whether the bytes came from an owning array or a borrowing one.
  TsArray *r = ts_array_new(a->elem_size, a->len + b->len, a->eops ? a->eops : b->eops);
  memcpy(r->data, a->data, (size_t)(a->len * a->elem_size));
  memcpy(r->data + a->len * a->elem_size, b->data, (size_t)(b->len * b->elem_size));
  array_retain_all(r);
  return r;
}

void ts_array_reverse(TsArray *a) {
  char tmp[16];
  int64_t es = a->elem_size;
  for (int64_t i = 0, j = a->len - 1; i < j; i++, j--) {
    memcpy(tmp, a->data + i * es, (size_t)es);
    memcpy(a->data + i * es, a->data + j * es, (size_t)es);
    memcpy(a->data + j * es, tmp, (size_t)es);
  }
}

void *ts_array_pop_slot(TsArray *a) {
  if (a->len == 0) return a->data;  // caller checks the length first
  a->len--;
  return a->data + a->len * a->elem_size;
}

void *ts_array_shift_slot(TsArray *a) {
  if (a->len == 0) return a->data;
  static char held[16];
  memcpy(held, a->data, (size_t)a->elem_size);
  memmove(a->data, a->data + a->elem_size, (size_t)((a->len - 1) * a->elem_size));
  a->len--;
  return held;
}

void *ts_array_unshift_slot(TsArray *a) {
  ts_array_push_slot(a);  // grow by one
  memmove(a->data + a->elem_size, a->data, (size_t)((a->len - 1) * a->elem_size));
  return a->data;
}

// A closure carries the release for the environment it captured, because the
// function type says nothing about what a lambda closed over. NULL means the
// environment belongs to someone else, which is how `new Promise` hands its
// `resolve` the promise itself.
typedef struct {
  void *code;
  void *env;
  void (*edrop)(void *);
} TsClosureRef;

void ts_closure_drop(void *p) {
  if (!ts_obj_release(p)) return;
  TsClosureRef *c = p;
  if (c->edrop) c->edrop(c->env);
  ts_free(p, (int64_t)sizeof(TsClosureRef));
}

TS_ELEM_OPS(ts_elem_closure, void, ts_obj_dup, ts_closure_drop);

/// `number | undefined` is a pointer to a boxed double. There is nothing
/// inside it to release, but the block itself is an allocation like any other.
void ts_box_drop(void *p) {
  if (!ts_obj_release(p)) return;
  ts_free(p, 8);
}

TS_ELEM_OPS(ts_elem_box, void, ts_obj_dup, ts_box_drop);

/// A closure value built by the runtime rather than laid out by the compiler,
/// which is what `new Promise` needs: its `resolve` is a runtime function
/// whose environment is the promise itself.
void *ts_closure_new(void *code, void *env) {
  TsClosureRef *c = ts_alloc(sizeof(TsClosureRef));
  c->code = code;
  c->env = env;
  c->edrop = NULL;
  return c;
}


static int32_t sort_kind;
static TsClosureRef sort_cmp;

// `Array.prototype.sort` with no comparator compares the *string* forms of
// the elements. That surprises people with numbers ([1,10,2]), but matching
// it is the whole point.
// The string forms are built for the comparison and belong to nobody
// afterwards, so each one is released before the answer is returned. A sort of
// n numbers makes O(n log n) of them.
static int cmp_via_str(TsString *a, TsString *b) {
  int r = ts_str_cmp(a, b);
  ts_str_drop(a);
  ts_str_drop(b);
  return r;
}

static int cmp_default(const void *x, const void *y) {
  switch (sort_kind) {
    case K_F64:
      return cmp_via_str(ts_num_to_str(*(const double *)x), ts_num_to_str(*(const double *)y));
    case K_I64:
      return cmp_via_str(ts_int_to_str(*(const int64_t *)x), ts_int_to_str(*(const int64_t *)y));
    case K_BOOL:
      return cmp_via_str(ts_bool_to_str(*(const int8_t *)x), ts_bool_to_str(*(const int8_t *)y));
    case K_STR:
      return ts_str_cmp(*(TsString *const *)x, *(TsString *const *)y);
    default:
      return 0;
  }
}

static int cmp_closure(const void *x, const void *y) {
  double r;
  if (sort_kind == K_F64) {
    double (*f)(void *, double, double) = (double (*)(void *, double, double))sort_cmp.code;
    r = f(sort_cmp.env, *(const double *)x, *(const double *)y);
  } else {
    double (*f)(void *, void *, void *) = (double (*)(void *, void *, void *))sort_cmp.code;
    r = f(sort_cmp.env, *(void *const *)x, *(void *const *)y);
  }
  return r < 0 ? -1 : (r > 0 ? 1 : 0);
}

void ts_array_sort(TsArray *a, void *closure, int32_t kind) {
  sort_kind = kind;
  if (closure) {
    sort_cmp = *(TsClosureRef *)closure;
    qsort(a->data, (size_t)a->len, (size_t)a->elem_size, cmp_closure);
  } else {
    qsort(a->data, (size_t)a->len, (size_t)a->elem_size, cmp_default);
  }
}

// ------------------------------------------------------------ Map / Set
//
// Open addressing over an index table, with the entries themselves kept in a
// dense insertion-ordered array. JavaScript guarantees iteration order, and a
// dense entry array also makes `keys`/`values`/`for...of` a linear scan.

typedef struct {
  double kn;
  TsString *ks;
  uint64_t val;
  uint32_t hash;
  int32_t live;
} MapEntry;

// A map keeps its keys and its values, so it holds a reference to each. The
// key is a string or a number and the runtime already knows which; the value
// is whatever the program put there, so `vops` names its counting operations
// the same way an array's `eops` does.
typedef struct TsMap {
  int32_t rc;
  int32_t kind;
  int32_t key_is_string;
  int64_t len;       // live entries
  int64_t used;      // entries array occupancy, including tombstones
  int64_t cap;
  MapEntry *entries;
  int64_t *index;    // open-addressed: entry index + 1, or 0 for empty
  int64_t index_cap;
  const TsElemOps *vops;
} TsMap;

static void map_release_entry(TsMap *m, MapEntry *e) {
  if (m->key_is_string) ts_str_drop(e->ks);
  if (m->vops) {
    void *v;
    memcpy(&v, &e->val, 8);
    m->vops->drop(v);
  }
}

static uint32_t hash_bytes(const char *p, int64_t n) {
  uint32_t h = 2166136261u;
  for (int64_t i = 0; i < n; i++) {
    h ^= (unsigned char)p[i];
    h *= 16777619u;
  }
  return h ? h : 1;
}

static uint32_t map_hash(TsMap *m, double kn, TsString *ks) {
  if (m->key_is_string) return hash_bytes(ts_str_flatten(ks), ks->len);
  double d = kn == 0 ? 0 : kn;  // -0 and 0 are the same key
  uint64_t bits;
  memcpy(&bits, &d, 8);
  uint32_t h = (uint32_t)(bits ^ (bits >> 32));
  return h ? h : 1;
}

static int map_eq(TsMap *m, MapEntry *e, double kn, TsString *ks) {
  if (m->key_is_string) return ts_str_eq(e->ks, ks);
  return e->kn == kn || (isnan(e->kn) && isnan(kn));
}

TsMap *ts_map_new(int32_t key_is_string, const TsElemOps *vops) {
  TsMap *m = xalloc_k(sizeof(TsMap), TS_K_MAP);
  m->rc = 1;
  m->kind = TS_OBJ_MAP;
  m->key_is_string = key_is_string;
  m->vops = vops;
  m->cap = 8;
  m->entries = xalloc_k(sizeof(MapEntry) * (size_t)m->cap, TS_K_MAP);
  m->index_cap = 16;
  m->index = xalloc_k(sizeof(int64_t) * (size_t)m->index_cap, TS_K_MAP);
  return m;
}

static void map_reindex(TsMap *m, int64_t new_cap) {
  stat_release(sizeof(int64_t) * (size_t)m->index_cap);
  free(m->index);
  m->index_cap = new_cap;
  m->index = xalloc_k(sizeof(int64_t) * (size_t)new_cap, TS_K_MAP);
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live) continue;
    uint64_t slot = m->entries[i].hash & (uint64_t)(new_cap - 1);
    while (m->index[slot]) slot = (slot + 1) & (uint64_t)(new_cap - 1);
    m->index[slot] = i + 1;
  }
}

static void map_compact(TsMap *m) {
  int64_t w = 0;
  for (int64_t i = 0; i < m->used; i++)
    if (m->entries[i].live) m->entries[w++] = m->entries[i];
  m->used = w;
}

uint64_t *ts_map_slot(TsMap *m, double kn, TsString *ks) {
  uint32_t h = map_hash(m, kn, ks);
  uint64_t slot = h & (uint64_t)(m->index_cap - 1);
  while (m->index[slot]) {
    MapEntry *e = &m->entries[m->index[slot] - 1];
    if (e->live && e->hash == h && map_eq(m, e, kn, ks)) return &e->val;
    slot = (slot + 1) & (uint64_t)(m->index_cap - 1);
  }
  return NULL;
}

uint64_t *ts_map_insert(TsMap *m, double kn, TsString *ks) {
  uint64_t *found = ts_map_slot(m, kn, ks);
  if (found) {
    // The entry keeps its original key, and the caller is about to overwrite
    // the value through this slot, so the one already there is let go here.
    if (m->vops) {
      void *v;
      memcpy(&v, found, 8);
      m->vops->drop(v);
      *found = 0;
    }
    return found;
  }
  if (m->used == m->cap) {
    map_compact(m);
    if (m->used * 2 > m->cap) {
      m->cap *= 2;
      m->entries = realloc(m->entries, sizeof(MapEntry) * (size_t)m->cap);
      if (!m->entries) trap("out of memory");
      stat_req_k(sizeof(MapEntry) * (size_t)m->cap / 2, TS_K_MAP);
      stat_reserve(sizeof(MapEntry) * (size_t)m->cap / 2);
    }
    map_reindex(m, m->index_cap);
  }
  if ((m->len + 1) * 4 > m->index_cap * 3) map_reindex(m, m->index_cap * 2);
  uint32_t h = map_hash(m, kn, ks);
  if (m->key_is_string) ts_str_dup(ks);
  MapEntry *e = &m->entries[m->used];
  e->kn = kn;
  e->ks = ks;
  e->val = 0;
  e->hash = h;
  e->live = 1;
  uint64_t slot = h & (uint64_t)(m->index_cap - 1);
  while (m->index[slot]) slot = (slot + 1) & (uint64_t)(m->index_cap - 1);
  m->index[slot] = m->used + 1;
  m->used++;
  m->len++;
  return &e->val;
}

int32_t ts_map_delete(TsMap *m, double kn, TsString *ks) {
  uint32_t h = map_hash(m, kn, ks);
  uint64_t slot = h & (uint64_t)(m->index_cap - 1);
  while (m->index[slot]) {
    MapEntry *e = &m->entries[m->index[slot] - 1];
    if (e->live && e->hash == h && map_eq(m, e, kn, ks)) {
      map_release_entry(m, e);
      e->live = 0;
      m->index[slot] = 0;
      m->len--;
      map_reindex(m, m->index_cap);
      return 1;
    }
    slot = (slot + 1) & (uint64_t)(m->index_cap - 1);
  }
  return 0;
}

void ts_map_clear(TsMap *m) {
  for (int64_t i = 0; i < m->used; i++)
    if (m->entries[i].live) map_release_entry(m, &m->entries[i]);
  m->len = 0;
  m->used = 0;
  memset(m->index, 0, sizeof(int64_t) * (size_t)m->index_cap);
}

double ts_map_size(TsMap *m) { return (double)m->len; }

void ts_map_dup(TsMap *m) {
  if (!m || m->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (m->rc < 0) rc_fail("dup of a map whose count is already negative", m);
  if (m->kind != TS_OBJ_MAP)
    rc_fail("dup of a map with a corrupt kind, probably already freed", m);
#endif
  m->rc++;
}

void ts_map_drop(TsMap *m) {
  if (!m || m->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (m->rc < 0) rc_fail("drop of a map whose count is already negative", m);
  if (m->kind != TS_OBJ_MAP)
    rc_fail("drop of a map with a corrupt kind, probably already freed", m);
#endif
  if (--m->rc > 0) return;
  for (int64_t i = 0; i < m->used; i++)
    if (m->entries[i].live) map_release_entry(m, &m->entries[i]);
  stat_release(sizeof(MapEntry) * (size_t)m->cap);
  stat_release(sizeof(int64_t) * (size_t)m->index_cap);
  free(m->entries);
  free(m->index);
  m->entries = NULL;
  m->index = NULL;
  stat_release(sizeof(TsMap));
#ifdef TS_RC_CHECK
  memset(m, TS_POISON, sizeof(TsMap));
#endif
  free(m);
}

TS_ELEM_OPS(ts_elem_map, TsMap, ts_map_dup, ts_map_drop);

/// Dense snapshot of the live entries, so iteration is a plain array walk.
///
/// The snapshot outlives the map it came from: `for (const k of m.keys())`
/// reads the map for the last time when it builds this, so the map is released
/// while the array is still being walked. The array therefore owns what it
/// holds rather than borrowing it.
TsArray *ts_map_keys(TsMap *m) {
  TsArray *a = ts_array_new(8, 0, m->key_is_string ? &ts_elem_str : NULL);
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live) continue;
    void *slot = ts_array_push_slot(a);
    if (m->key_is_string) memcpy(slot, &m->entries[i].ks, 8);
    else memcpy(slot, &m->entries[i].kn, 8);
  }
  array_retain_all(a);
  return a;
}

TsArray *ts_map_values(TsMap *m) {
  TsArray *a = ts_array_new(8, 0, m->vops);
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live) continue;
    memcpy(ts_array_push_slot(a), &m->entries[i].val, 8);
  }
  array_retain_all(a);
  return a;
}

TsArray *ts_str_chars(TsString *s);
static TsArray *ts_str_units(TsString *s);

TsArray *ts_str_split(TsString *s, TsString *sep) {
  const char *d = ts_str_flatten(s);
  if (sep->len == 0) return ts_str_units(s);
  const char *sd = ts_str_flatten(sep);

  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  int64_t start = 0;
  for (int64_t i = 0; i + sep->len <= s->len;) {
    int64_t at = find_sub(d, s->len, sd, sep->len, i);
    if (at < 0) break;
    TsString *piece = str_sub(s, start, at);
    memcpy(ts_array_push_slot(out), &piece, 8);
    i = at + sep->len;
    start = i;
  }
  TsString *last = str_sub(s, start, s->len);
  memcpy(ts_array_push_slot(out), &last, 8);
  return out;
}

TsString *ts_num_to_fixed(double v, double digits) {
  char buf[64];
  int d = (int)digits;
  if (d < 0 || d > 100) trap("toFixed digits out of range");
  if (isnan(v)) return ts_str_new_lit("NaN");
  if (isinf(v)) return ts_str_new_lit(v > 0 ? "Infinity" : "-Infinity");
  // ECMAScript rounds ties away from zero; printf rounds ties to even.
  // Nudge the value onto the correct side of the tie when it sits exactly
  // halfway at the requested precision.
  double scale = pow(10, d);
  double scaled = v * scale;
  if (fabs(scaled) < 1e15 && fabs(scaled - trunc(scaled)) == 0.5) {
    scaled = scaled > 0 ? trunc(scaled) + 1 : trunc(scaled) - 1;
    v = scaled / scale;
  }
  int n = snprintf(buf, sizeof buf, "%.*f", d, v);
  char *b = bump((size_t)n + 1);
  memcpy(b, buf, (size_t)n + 1);
  return str_alloc(b, n);
}

// ------------------------------------------------------------ node surface

static TsArray *argv_cache = NULL;
static TsMap *env_cache = NULL;
extern char **environ;

void ts_init_argv(int argc, char **argv) {
  setlocale(LC_ALL, "");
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
  env_cache = ts_map_new(1, NULL);
  env_cache->rc = TS_RC_PERSISTENT;
  for (char **e = environ; e && *e; e++) {
    const char *eq = strchr(*e, '=');
    if (!eq) continue;
    int64_t kn = eq - *e;
    char *kb = bump((size_t)kn + 1);
    memcpy(kb, *e, (size_t)kn);
    kb[kn] = 0;
    TsString *k = str_alloc(kb, kn);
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
  if (!error_size) {
    // No `Error` of the shape this knows how to fill in, so there is nothing
    // the program could usefully catch. Report it and stop.
    fputs("Uncaught Error: ", stderr);
    fwrite(ts_str_flatten(msg), 1, (size_t)msg->len, stderr);
    fputc('\n', stderr);
    exit(1);
  }
  void *err = ts_alloc((int64_t)error_size);
  if (error_vtable) memcpy(err, &error_vtable, sizeof error_vtable);
  memcpy((char *)err + error_msg_off, &msg, sizeof msg);
  ts_throw(err, error_ops);
}

TsString *ts_read_file(TsString *path) {
  FILE *f = fopen(cstr(path), "rb");
  if (!f) throw_errno("ENOENT: cannot open", path);
  fseek(f, 0, SEEK_END);
  long n = ftell(f);
  fseek(f, 0, SEEK_SET);
  char *buf = bump((size_t)n + 1);
  size_t got = fread(buf, 1, (size_t)n, f);
  fclose(f);
  buf[got] = 0;
  return str_alloc(buf, (int64_t)got);
}

void ts_write_file(TsString *path, TsString *data, int32_t append) {
  FILE *f = fopen(cstr(path), append ? "ab" : "wb");
  if (!f) throw_errno("EACCES: cannot write", path);
  fwrite(ts_str_flatten(data), 1, (size_t)data->len, f);
  fclose(f);
}

int32_t ts_exists(TsString *path) { return access(cstr(path), F_OK) == 0; }

TsArray *ts_readdir(TsString *path) {
  DIR *d = opendir(cstr(path));
  if (!d) throw_errno("ENOENT: cannot read directory", path);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  struct dirent *e;
  while ((e = readdir(d))) {
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
    TsString *s = ts_str_new_lit(e->d_name);
    memcpy(ts_array_push_slot(out), &s, 8);
  }
  closedir(d);
  return out;
}

void ts_mkdir(TsString *path, int32_t recursive) {
  const char *p = cstr(path);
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
  if (remove(cstr(path))) throw_errno("ENOENT: cannot remove", path);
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
  return str_alloc(out, (int64_t)n);
}

TsString *ts_basename(TsString *p) {
  const char *d = cstr(p);
  const char *slash = strrchr(d, '/');
  return ts_str_new_lit(slash ? slash + 1 : d);
}

TsString *ts_dirname(TsString *p) {
  const char *d = cstr(p);
  const char *slash = strrchr(d, '/');
  if (!slash) return ts_str_new_lit(".");
  if (slash == d) return ts_str_new_lit("/");
  char *b = bump((size_t)(slash - d) + 1);
  memcpy(b, d, (size_t)(slash - d));
  b[slash - d] = 0;
  return str_alloc(b, slash - d);
}

TsString *ts_extname(TsString *p) {
  TsString *base = ts_basename(p);
  const char *d = cstr(base);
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


// ---------------------------------------------------------- async runtime
//
// Async functions are state machines, not threads. The compiler splits a body
// at every `await`: the locals live across one are spilled into a heap frame,
// an integer says where to carry on, and the body returns to whoever called
// it. Resuming is a call to that same body, which switches on the integer.
//
// So a task owns no stack, saves no registers and switches no context. What
// is left of it is a function pointer, a frame and the promise it settles.
// That also removes the one thing table-driven unwinding could not cope with:
// there is no separate stack for an exception to fail to walk out of, because
// a task is now an ordinary chain of calls.

typedef struct TsTask TsTask;
typedef struct TsAsyncGen TsAsyncGen;

// Counted, and laid out by the runtime, so the count and kind are its first
// two fields the way a string's and an array's are. Nothing freed a promise
// before this: forty bytes an `await`, which on a million of them was the
// whole of what `benchmarks/micro/await.ts` had left live.
typedef struct TsPromise {
  int32_t rc;
  int32_t kind;
  int32_t state;  // 0 pending, 1 fulfilled, 2 rejected
  // Set by an async generator's step promise, and read by the `{ value, done }`
  // the compiler builds once it settles: the step that ends the body settles
  // fulfilled with no value, exactly as the step before it settles fulfilled
  // *with* one, so the two are not otherwise distinguishable. Four bytes of
  // padding that were already here.
  int32_t agen_done;
  uint64_t value;
  // How to count what `value` holds. A promise owns the value it settles
  // with: every `await` of it takes a reference of its own, so the one the
  // resolving `return` handed over stays the promise's until it is dropped.
  // Without that, awaiting a string leaked it, once per await.
  const TsElemOps *value_ops;
  void *error;
  // How to count `error`. A rejected promise can be awaited any number of
  // times and each `await` throws, so each one needs its own reference: the
  // promise keeps one of its own and hands out copies.
  const TsElemOps *error_ops;
  TsTask **waiters;
  int32_t nwaiters, wcap;
  // Whether anything ever took the outcome: an `await`, a parked task, or a
  // `catch`. A rejected promise that reaches a count of zero without this set
  // is node's unhandled rejection, which prints and exits non-zero rather than
  // being swallowed.
  int32_t handled;
} TsPromise;

struct TsTask {
  void (*resume)(void *);   // the body, re-entered at its dispatch switch
  void *frame;              // the counted heap frame it reads its state from
  void (*drop_frame)(void *);
  TsPromise *promise;
  int32_t parked;           // set by ts_task_park, cleared before each entry
  int32_t done;
  // The promise this task is on the waiter list of, so that abandoning the
  // task can take it back off. A waiter list holds bare pointers, so a task
  // freed while still on one is a use-after-free the next time that promise
  // settles.
  TsPromise *waiting_on;
  // The async generator this task drives, if any. A generator's task outlives
  // any one `next()`: it is entered again for each, and only the end of the
  // body finishes it.
  TsAsyncGen *agen;
  // Cancellation, which is cooperative and observed at suspension points.
  //
  // Atomic because stage four's scheduler runs tasks on more than one thread
  // and the thread that cancels is not the thread that observes. Relaxed is
  // all that is needed: the flag is the whole message, nothing is published
  // alongside it, and a task that misses one turn observes it at the next
  // suspension point. Deciding this now is cheaper than deciding it twice.
  _Atomic int32_t cancelled;
  // What a cancelled task throws when it next reaches a suspension point:
  // whatever `abort` was given, or a `CancellationError` when the cancellation
  // came from a parent rather than a signal.
  void *cancel_reason;
  const TsElemOps *cancel_reason_ops;
  // The task that started this one, and the ones it started, as a tree.
  // Cancelling a task cancels its descendants, and a tree walks that subtree
  // in time proportional to its size. A flat list of every live task would
  // have been a scan per cancellation and a scan per teardown, which for a
  // group of a thousand children is quadratic in the size of the group.
  TsTask *parent;
  TsTask *child_head;
  TsTask *sibling_next, *sibling_prev;
  // The group this task was spawned into, if any. A group's children are
  // reparented onto the group's own task, so they outlive the body that
  // spawned them and are still reachable when the group is joined; this says
  // which of that task's children are the group's rather than its own.
  struct TsGroup *group;
  TsTask *next;
};

typedef struct TsGroup TsGroup;
// Set for the duration of one `group.spawn(f)`, so the task `f` starts is
// adopted by the group instead of by whoever called `spawn`. Only the first
// such task: anything it starts in turn is its own child, which is what makes
// cancelling the group reach a whole subtree rather than one level.
static TsGroup *adopting = NULL;
static TsTask *adopting_caller = NULL;

[[noreturn]] static void throw_cancelled(TsTask *t);
static void task_unbind(TsTask *t);
static TsTask *group_owner(TsGroup *g);
// Whether this program contains cancellation at all.
//
// Set at startup by `ts_set_cancel_layout`, which the emitter calls exactly
// where it synthesised a `CancellationError`, which it does exactly where the
// source can reach `AbortController` or `AbortSignal`. So this is a property
// of the program rather than of what has happened so far, and a program with
// no cancellation in it never has a task in the tree at all.
//
// Deciding it statically rather than on the first `new AbortController()`
// matters: a task created before that call would otherwise be outside the
// tree, and cancelling it later would not reach the children it had already
// started. That is a wrong answer rather than a missing feature.
//
// Measured on `benchmarks/micro/await.ts`, a million spawn-and-await pairs:
// 14 ms without the tree and 16 ms with it, so this is 14% of that benchmark
// and none of it for a program that does not cancel.
static int32_t cancel_armed = 0;
typedef struct TsSignal TsSignal;
// Every live signal. A task holds no reference to what governs it, so this is
// how a task being freed finds the lists it is on.
static TsSignal *all_signals = NULL;

// One queued `next()`, and the promise it will settle. Requests queue because
// `next()` may be called again before the last one has settled, and running
// one state machine twice at once would interleave it with itself.
typedef struct AgenStep {
  TsPromise *p;
  struct AgenStep *next;
} AgenStep;

// An `async function*`. The same state machine `coro.rs` builds for a plain
// generator, suspending at `await` as well as at `yield`, so it needs a task
// underneath: between two yields it can park on a promise and be resumed by
// the scheduler with nobody on the stack.
struct TsAsyncGen {
  int32_t rc;
  int32_t kind;
  void (*resume)(void *);
  void *frame;
  void (*drop_frame)(void *);
  uint64_t value;              // what the last `yield` handed over, as raw bits
  const TsElemOps *value_ops;
  int32_t yielded;             // set by ts_agen_yield, cleared before each entry
  int32_t done;
  int32_t running;             // the body is on the stack right now
  TsTask *task;
  AgenStep *qhead, *qtail;
};

static TsTask *cur_task = NULL;
static TsTask *ready_head = NULL, *ready_tail = NULL;
static int64_t live_tasks = 0;

typedef struct Timer {
  double due_ms;
  TsPromise *promise;
  // `setTimeout` used to be a task that awaited a timer and then called back.
  // A task cannot wait inside a C frame any more, and it never needed to: the
  // callback belongs to the timer, and firing it is what the loop already does.
  //
  // The closure is held, not copied. Copying the struct left the environment
  // owned by a value the caller released on the next line, so the callback ran
  // against freed captures the moment it closed over anything.
  void *cb;
  // Two timers with the same deadline fire in the order they were made, which
  // `due_ms` cannot say on its own: `setTimeout(f, 0)` twice in a row reads
  // the same clock twice. Node fires those in creation order, and the list
  // used to be a stack, so it fired them backwards.
  uint64_t seq;
  struct Timer *next;
} Timer;

// Sorted by (due_ms, seq), so firing is taking from the front while the front
// is due. Insertion walks the list, which is what a handful of timers wants;
// a heap would be the answer at a different scale.
static Timer *timers = NULL;
static uint64_t timer_seq = 0;

static double now_ms_f(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double)t.tv_sec * 1000.0 + (double)t.tv_nsec / 1e6;
}

TsPromise *ts_promise_new(void) {
  // `bump_k` rather than `xalloc_k`, because this is now freed. The free list
  // is segregated by a size rounded up to sixteen, so a block `calloc`ed at
  // exactly `sizeof(TsPromise)` comes back out of it as a larger one: 56 bytes
  // handed to something that writes 64.
  TsPromise *p = bump_k(sizeof(TsPromise), TS_K_MISC);
  memset(p, 0, sizeof(TsPromise));
  p->rc = 1;
  p->kind = TS_OBJ_PROMISE;
  return p;
}

TsPromise *ts_promise_new_of(const TsElemOps *value_ops) {
  TsPromise *p = ts_promise_new();
  p->value_ops = value_ops;
  return p;
}

void ts_promise_dup(TsPromise *p) {
  if (!p || p->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("dup of a promise whose count is already negative", p);
  if (p->kind != TS_OBJ_PROMISE)
    rc_fail("dup of a promise with a corrupt kind, probably already freed", p);
#endif
  p->rc++;
}

// The first rejection that reached a count of zero with nothing having taken
// it, held until the turn it happened in is over. See `ts_promise_drop`.
static void *unhandled_err = NULL;
static const TsElemOps *unhandled_err_ops = NULL;

// Reports the rejection recorded above, if there is one, and ends the process
// as node does. Called at each point the event loop is between turns.
static void check_unhandled(void) {
  if (!unhandled_err) return;
  print_error("Uncaught (in promise) Error", unhandled_err);
  if (unhandled_err_ops) unhandled_err_ops->drop(unhandled_err);
  exit(1);
}

void ts_promise_drop(TsPromise *p) {
  if (!p || p->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("drop of a promise whose count is already negative", p);
  if (p->kind != TS_OBJ_PROMISE)
    rc_fail("drop of a promise with a corrupt kind, probably already freed", p);
#endif
  if (--p->rc > 0) return;
  // The references the promise kept for what it settled with go with it. For
  // a rejection that is also what stops an unhandled one leaking its value.
  if (p->state == 1 && p->value_ops && p->value) {
    void *v;
    memcpy(&v, &p->value, sizeof v);
    p->value_ops->drop(v);
  }
  p->value = 0;
  // A rejection nobody ever took. Node treats that as fatal by default and so
  // does this: printing nothing and exiting zero loses the error entirely,
  // which is the difference between a bug you see and one you do not.
  //
  // Recorded rather than reported, because the promise usually dies part way
  // through a turn and node reports at the end of one. Exiting here instead
  // swallowed whatever the rest of the turn was going to print. The error is
  // held rather than released: the process is about to end and this is the
  // value it has to print.
  if (p->state == 2 && !p->handled && !unhandled_err) {
    unhandled_err = p->error;
    unhandled_err_ops = p->error_ops;
    p->error = NULL;
    p->error_ops = NULL;
  }
  if (p->error_ops && p->error) p->error_ops->drop(p->error);
  p->error = NULL;
  free(p->waiters);
  p->waiters = NULL;
  bump_free(p, sizeof(TsPromise));
}

TS_ELEM_OPS(ts_elem_promise, TsPromise, ts_promise_dup, ts_promise_drop);

// `new Promise`'s `resolve`. Its environment is the promise, and it outlives
// the local the promise arrived in as a matter of course: `setTimeout(resolve,
// ms)` parks it on the timer list. So it owns a reference rather than
// borrowing one, which is what stops the timer writing into a freed promise.
// A shim rather than a cast, for the same reason the element tables use one:
// calling through a converted function pointer is undefined and is what
// control-flow integrity checks for.
static void promise_edrop(void *p) { ts_promise_drop((TsPromise *)p); }

void *ts_promise_closure(void *code, void *promise) {
  TsClosureRef *c = ts_closure_new(code, promise);
  c->edrop = promise_edrop;
  ts_promise_dup((TsPromise *)promise);
  return c;
}

// A task joins its parent's child list when it is created and leaves when it
// is freed. `parent` is whoever was running at the time, which is what makes
// cancelling a scope reach the work it started.
static void task_register(TsTask *t) {
  if (!cancel_armed) return;
  TsTask *p = cur_task;
  if (adopting && p == adopting_caller) {
    t->group = adopting;
    p = group_owner(adopting);
    adopting = NULL;
  }
  t->parent = p;
  if (!p) return;
  t->sibling_next = p->child_head;
  if (p->child_head) p->child_head->sibling_prev = t;
  p->child_head = t;
  // A task started by a task that is already cancelled is born cancelled:
  // otherwise the child would run to completion after its parent gave up.
  if (atomic_load_explicit(&p->cancelled, memory_order_relaxed)) {
    atomic_store_explicit(&t->cancelled, 1, memory_order_relaxed);
    t->cancel_reason = p->cancel_reason;
    t->cancel_reason_ops = p->cancel_reason_ops;
    if (t->cancel_reason_ops && t->cancel_reason) t->cancel_reason_ops->dup(t->cancel_reason);
  }
}

static void task_unregister(TsTask *t) {
  if (!cancel_armed) return;
  if (t->sibling_prev) t->sibling_prev->sibling_next = t->sibling_next;
  else if (t->parent) t->parent->child_head = t->sibling_next;
  if (t->sibling_next) t->sibling_next->sibling_prev = t->sibling_prev;
  t->sibling_prev = t->sibling_next = NULL;
  // A child outliving its parent would be left pointing at freed memory.
  for (TsTask *c = t->child_head; c; c = c->sibling_next) c->parent = NULL;
  t->child_head = NULL;
  t->parent = NULL;
  // A signal that governs this task holds a bare pointer to it, so the task
  // takes itself off before it is freed. Programs that never make one pay a
  // null test.
  if (all_signals) task_unbind(t);
  // Whatever is still waiting to be thrown at a suspension point this task
  // will never reach.
  if (t->cancel_reason_ops && t->cancel_reason) t->cancel_reason_ops->drop(t->cancel_reason);
  t->cancel_reason = NULL;
  t->cancel_reason_ops = NULL;
}

static void ready_push(TsTask *t) {
  t->next = NULL;
  if (ready_tail) ready_tail->next = t;
  else ready_head = t;
  ready_tail = t;
}

static void settle(TsPromise *p, int32_t state, uint64_t v, void *err,
                   const TsElemOps *err_ops) {
  if (p->state) return;
  p->state = state;
  p->value = v;
  p->error = err;
  p->error_ops = err_ops;
  for (int32_t i = 0; i < p->nwaiters; i++) {
    p->waiters[i]->waiting_on = NULL;
    ready_push(p->waiters[i]);
  }
  p->nwaiters = 0;
}

void ts_promise_resolve(TsPromise *p, uint64_t v) { settle(p, 1, v, NULL, NULL); }
static void ts_promise_reject(TsPromise *p, void *err, const TsElemOps *ops) {
  settle(p, 2, 0, err, ops);
}

// The catch-all the emitter puts at the top of every coroutine body. Anything
// escaping an async function has to become a rejected promise: the scheduler
// is not on this stack and has no way to receive an exception.
//
// The value is read from `ts_exc` rather than passed, so nothing counted
// appears in the pad and the release pass has nothing to place there. The
// reference the `throw` handed over travels on into the promise, and whoever
// awaits it takes ownership in turn.
void ts_task_reject_current(void) {
  if (cur_task && cur_task->promise) ts_promise_reject(cur_task->promise, ts_exc, ts_exc_ops);
}

// Settling from outside the body: the caller lends its value, so the promise
// takes a reference of its own. A coroutine's `return` is the other case and
// hands its reference straight over, which is why `ts_task_resolve` does not
// do this.
static void promise_own_value(TsPromise *p, uint64_t v) {
  if (!p->value_ops || !v) return;
  void *raw;
  memcpy(&raw, &v, sizeof raw);
  p->value_ops->dup(raw);
}

TsPromise *ts_promise_resolved(uint64_t v, const TsElemOps *value_ops) {
  TsPromise *p = ts_promise_new_of(value_ops);
  promise_own_value(p, v);
  settle(p, 1, v, NULL, NULL);
  return p;
}

// The same as `ts_promise_resolved` for a value that is already a pointer.
//
// Handing one over as raw bits first loses its liveness: the release pass sees
// the local's last read at the conversion and releases it there, before the
// promise this hands it to has taken its own reference. Passing the pointer
// means the local dies at the call instead, which is a place the pass knows to
// put the release after.
// `ts_promise_resolved` for a value whose reference the caller is handing over
// rather than lending. `ts_promise_take_value` already took one, so duping
// again would leave the value held twice and released once.
TsPromise *ts_promise_resolved_owned(uint64_t v, const TsElemOps *value_ops) {
  TsPromise *p = ts_promise_new_of(value_ops);
  settle(p, 1, v, NULL, NULL);
  return p;
}

TsPromise *ts_promise_resolved_obj(void *v, const TsElemOps *value_ops) {
  uint64_t bits;
  memcpy(&bits, &v, sizeof bits);
  return ts_promise_resolved(bits, value_ops);
}

static void wait_on(TsPromise *p, TsTask *t) {
  p->handled = 1;
  t->waiting_on = p;
  if (p->nwaiters == p->wcap) {
    p->wcap = p->wcap ? p->wcap * 2 : 2;
    p->waiters = realloc(p->waiters, sizeof(TsTask *) * (size_t)p->wcap);
    if (!p->waiters) trap("out of memory");
  }
  p->waiters[p->nwaiters++] = t;
}

static void pump_once(int block);

// A task that has run to the end of its body. Its promise settles if the body
// did not settle it, and the frame it was holding is released, which is what
// releases every value spilled into it.
static void finish_task(TsTask *t) {
  if (t->promise && !t->promise->state) ts_promise_resolve(t->promise, 0);
  if (t->frame && t->drop_frame) t->drop_frame(t->frame);
  t->frame = NULL;
  ts_promise_drop(t->promise);
  t->promise = NULL;
  t->done = 1;
  task_unregister(t);
  live_tasks--;
  bump_free(t, sizeof(TsTask));
}

static void agen_after_step(TsAsyncGen *g);

// Enter a body, at its start or at whichever `await` parked it. The body
// returns either because it parked again or because it finished, and `parked`
// is how it says which.
//
// An async generator has a third way out: it reached a `yield`, which neither
// parks nor finishes. Its task is entered once per `next()` rather than once,
// so what happens afterwards is its own.
static void enter(TsTask *t) {
  TsTask *prev = cur_task;
  cur_task = t;
  t->parked = 0;
  if (t->agen) t->agen->yielded = 0;
  t->resume(t->frame);
  cur_task = prev;
  if (t->agen) {
    agen_after_step(t->agen);
    return;
  }
  if (!t->parked) finish_task(t);
}

// JavaScript runs an async body synchronously up to its first `await`, so the
// spawner enters it here rather than queueing it.
TsPromise *ts_spawn(void (*entry)(void *), void *frame, void (*drop_frame)(void *),
                    const TsElemOps *value_ops) {
  TsTask *t = bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  t->resume = entry;
  t->frame = frame;
  t->drop_frame = drop_frame;
  t->promise = ts_promise_new_of(value_ops);
  // Two owners: this task, until it finishes, and whoever the spawner hands
  // the promise back to.
  ts_promise_dup(t->promise);
  task_register(t);
  live_tasks++;
  TsPromise *p = t->promise;
  enter(t);
  return p;
}

// `ts_spawn` for a `then` reaction.
//
// Two things separate a reaction from an ordinary task, and both matter for
// ordering.
//
// It never runs in the turn that registered it. `ts_spawn` enters the body,
// because JavaScript runs an async body up to its first `await`; entering here
// would call the callback inside `then` itself whenever the source had already
// settled, so `p.then(f); console.log("after")` printed them the wrong way
// round.
//
// But it *registers* in that turn. Queueing it instead would put it on the
// source's waiter list only once it ran, so an `await` of the same promise
// written after the `then` would be registered first and resume first. Node
// attaches the reaction immediately and defers only the callback, so this
// parks the task on the source here, in the order the `then`s are written.
TsPromise *ts_spawn_reaction(void (*entry)(void *), void *frame,
                             void (*drop_frame)(void *),
                             const TsElemOps *value_ops, TsPromise *src) {
  TsTask *t = bump_k(sizeof(TsTask), TS_K_TASK);
  memset(t, 0, sizeof(TsTask));
  t->resume = entry;
  t->frame = frame;
  t->drop_frame = drop_frame;
  t->promise = ts_promise_new_of(value_ops);
  ts_promise_dup(t->promise);
  task_register(t);
  live_tasks++;
  TsPromise *p = t->promise;
  if (src->state) {
    // Already settled, so there is no list to join: it runs next turn.
    src->handled = 1;
    ready_push(t);
  } else {
    wait_on(src, t);
    t->parked = 1;
  }
  return p;
}

void ts_task_resolve(uint64_t v) {
  if (cur_task && cur_task->promise) ts_promise_resolve(cur_task->promise, v);
}

int32_t ts_promise_settled(TsPromise *p) { return p->state != 0; }

// The slow half of `await`: the promise is still pending, so this task goes on
// its waiter list and the body returns. Everything live across the `await` is
// already in the frame by the time this runs.
void ts_task_park(TsPromise *p) {
  if (!cur_task) return;
  // A cancelled task must not join a waiter list: the promise may never settle
  // and the cancellation would then never be observed. It is queued instead,
  // so the scheduler re-enters the body at its resume point and
  // `ts_await_value` raises there, through a terminator that has a landing
  // pad. Raising here would not do: this is a plain call in the park block
  // with no unwind edge, so the exception would walk past the frame's
  // cleanups and out of `enter` into the event loop, which has no handler.
  //
  // The check is here rather than in `ts_promise_settled` because this is the
  // slow half. An `await` of a promise that has already settled never reaches
  // this line, and that is what `benchmarks/micro/await.ts` measures a million
  // of; the cost of cancellation there is the one load in `ts_await_value`.
  if (cancel_armed && atomic_load_explicit(&cur_task->cancelled, memory_order_relaxed)) {
    // Nothing is going to take this outcome, and the task did ask for it, so
    // it is not an unhandled rejection either.
    p->handled = 1;
    cur_task->parked = 1;
    ready_push(cur_task);
    return;
  }
  wait_on(p, cur_task);
  cur_task->parked = 1;
}

// The fast half, and the only half a settled promise ever reaches.
// Handing the value over with a reference already taken.
//
// The bits are just an integer, so nothing downstream knows the promise is
// what keeps the value alive: the release pass sees the promise die at this
// very call and frees the value before the caller has read it out. Taking the
// reference here, rather than leaving the caller to, is what makes the order
// stop mattering. `produces_owned` says the same thing on the other side.
uint64_t ts_await_value(TsPromise *p) {
  // Every suspension point is a cancellation point, whether the promise had
  // settled or the task parked on it and was resumed.
  if (cancel_armed && cur_task
      && atomic_load_explicit(&cur_task->cancelled, memory_order_relaxed)) {
    throw_cancelled(cur_task);
  }
  p->handled = 1;
  if (p->state == 2) {
    // The promise keeps its own reference, so awaiting the same rejection
    // twice throws a live value both times rather than a freed one the second.
    if (p->error_ops && p->error) p->error_ops->dup(p->error);
    ts_throw(p->error, p->error_ops);
  }
  if (p->value_ops && p->value) {
    void *raw;
    memcpy(&raw, &p->value, sizeof raw);
    p->value_ops->dup(raw);
  }
  return p->value;
}

// `await` with no task to park, which is a module's top level, and the
// runtime's own waiting. Driving the loop is re-entrant: this task is running
// rather than ready, so nothing here can re-enter it.
//
// A ready queue with nothing on it and no timer pending means nothing can ever
// settle this promise: `pump_once` returns at once and the loop burns a core
// forever. `Promise.race` over an empty array produces exactly that promise,
// and so does an executor that never calls its resolve. Node calls this an
// unfinished top-level await and exits 13 without a message, which is what
// `examples/divergent/unsettled_await.ts` pins.
static void await_settled(TsPromise *p) {
  while (!p->state) {
    if (!ready_head && !timers) exit(13);
    pump_once(1);
  }
}

uint64_t ts_await(TsPromise *p) {
  await_settled(p);
  // Settling put every task waiting on this promise on the ready queue, and
  // those were registered before this `await` was reached. A task would be on
  // that list itself and resume in turn; this is the top level, which drives
  // the loop instead, so it runs them here rather than returning ahead of them.
  //
  // Only what is already queued: pumping until the queue drains would run work
  // this `await` should be ahead of.
  int64_t ahead = 0;
  for (TsTask *t = ready_head; t; t = t->next) ahead++;
  while (ahead-- > 0 && ready_head) pump_once(0);
  return ts_await_value(p);
}

// `Promise.allSettled` waits for an outcome without taking it. `ts_await`
// throws on a rejection, and allSettled has to build an object for it instead,
// so the wait and the read are separate here.
//
// Awaiting at all counts as handling: a rejection allSettled reports is not an
// unhandled one.
int32_t ts_promise_await_settled(TsPromise *p) {
  p->handled = 1;
  await_settled(p);
  return p->state;
}

// The two halves of reading a settled promise, each handing over a reference
// already taken, for the same reason `ts_await_value` does: the value is
// `uint64_t` and nothing downstream can see that the promise is what was
// keeping it alive.
uint64_t ts_promise_take_value(TsPromise *p) {
  if (p->value_ops && p->value) {
    void *raw;
    memcpy(&raw, &p->value, sizeof raw);
    p->value_ops->dup(raw);
  }
  return p->value;
}

void *ts_promise_take_error(TsPromise *p) {
  if (p->error_ops && p->error) p->error_ops->dup(p->error);
  return p->error;
}

// Fire the earliest timer if it is due, and answer whether one was fired.
//
// One, not every due one. Node drains the microtask queue between two timer
// callbacks, so a `setTimeout` that resolves a promise lets whoever awaited it
// run before the next callback does. Firing every due timer in a single pass
// ran the second callback while the first one's continuation was still on the
// ready queue, which is a different program order and not node's.
static int fire_one_timer(void) {
  if (!timers || timers->due_ms > now_ms_f()) return 0;
  // Taken off the list before the callback runs: a callback that makes another
  // timer must not have it fired by this same pass.
  Timer *t = timers;
  timers = t->next;
  ts_promise_resolve(t->promise, 0);
  if (t->cb) {
    TsClosureRef *c = t->cb;
    void (*f)(void *) = (void (*)(void *))c->code;
    f(c->env);
    ts_closure_drop(t->cb);
  }
  ts_promise_drop(t->promise);
  bump_free(t, sizeof(Timer));
  return 1;
}

// One step of the loop: a ready task if there is one, otherwise the earliest
// timer once it is due. Tasks first, because a timer callback's continuation
// lands on that queue and has to run before the next timer fires.
static void pump_once(int block) {
  if (ready_head) {
    TsTask *t = ready_head;
    ready_head = t->next;
    if (!ready_head) ready_tail = NULL;
    enter(t);
    return;
  }
  if (!timers) return;
  // The list is sorted, so the front is the earliest.
  double wait = timers->due_ms - now_ms_f();
  if (wait > 0) {
    if (!block) return;
    struct timespec ts;
    ts.tv_sec = (time_t)(wait / 1000.0);
    ts.tv_nsec = (long)((wait - (double)ts.tv_sec * 1000.0) * 1e6);
    nanosleep(&ts, NULL);
  }
  fire_one_timer();
}

void ts_run_loop(void) {
  // The top-level body has just finished, which ends the first turn.
  check_unhandled();
  while (ready_head || timers) {
    pump_once(1);
    check_unhandled();
  }
}

static Timer *timer_new(double ms) {
  Timer *t = bump_k(sizeof(Timer), TS_K_MISC);
  memset(t, 0, sizeof(Timer));
  t->due_ms = now_ms_f() + (ms < 0 ? 0 : ms);
  t->seq = timer_seq++;
  t->promise = ts_promise_new();
  Timer **pp = &timers;
  while (*pp && ((*pp)->due_ms < t->due_ms
                 || ((*pp)->due_ms == t->due_ms && (*pp)->seq < t->seq))) {
    pp = &(*pp)->next;
  }
  t->next = *pp;
  *pp = t;
  return t;
}

TsPromise *ts_timer(double ms) {
  Timer *t = timer_new(ms);
  // One reference for the timer list, one for the caller.
  ts_promise_dup(t->promise);
  return t->promise;
}

/// `Promise.all`: resolves once every input has, preserving order.
// An already-rejected promise. The value's counting operations travel with it
// exactly as they do through a `throw`, because whoever awaits this takes
// ownership of what it carries and may do so more than once.
TsPromise *ts_promise_rejected(void *err, const TsElemOps *err_ops) {
  TsPromise *p = ts_promise_new();
  if (err_ops && err) err_ops->dup(err);
  settle(p, 2, 0, err, err_ops);
  return p;
}

// `Promise.race`: the first to settle, however it settles. Driving the loop
// here is the same re-entrant pump `Promise.all` uses: whatever is running is
// not on the ready queue, so nothing can re-enter it.
TsPromise *ts_promise_race(TsArray *ps, const TsElemOps *value_ops) {
  TsPromise *out = ts_promise_new_of(value_ops);
  // Racing attaches a reaction to every input, so a loser that rejects is
  // handled even though its rejection is never the answer. Without this the
  // first loser to reject would be reported as unhandled when the array died.
  for (int64_t i = 0; i < ps->len; i++)
    ((TsPromise *)ts_load_ptr(ps->data + i * 8))->handled = 1;
  if (ps->len == 0) return out;  // never settles, exactly as in JavaScript
  for (;;) {
    for (int64_t i = 0; i < ps->len; i++) {
      TsPromise *p = ts_load_ptr(ps->data + i * 8);
      if (p->state == 1) {
        promise_own_value(out, p->value);
        settle(out, 1, p->value, NULL, NULL);
        return out;
      }
      if (p->state == 2) {
        if (p->error_ops && p->error) p->error_ops->dup(p->error);
        settle(out, 2, 0, p->error, p->error_ops);
        return out;
      }
    }
    if (!ready_head && !timers) return out;
    pump_once(1);
  }
}

// `Promise.any`: the index of the first input to *fulfil*, or -1 once every
// one of them has rejected.
//
// The same poll `race` drives, with the settled test inverted, so the answer is
// the first to fulfil in time rather than the first by position. Awaiting each
// in turn would give a different one whenever an earlier input settles later.
//
// The rejection `any` produces is an `AggregateError` holding every reason, and
// that is a layout only the compiler knows, so building it is left to the
// caller. This only says which input won, or that none did.
int64_t ts_promise_any_wait(TsArray *ps) {
  for (int64_t i = 0; i < ps->len; i++)
    ((TsPromise *)ts_load_ptr(ps->data + i * 8))->handled = 1;
  for (;;) {
    int64_t pending = 0;
    for (int64_t i = 0; i < ps->len; i++) {
      TsPromise *p = ts_load_ptr(ps->data + i * 8);
      if (p->state == 1) return i;
      if (!p->state) pending++;
    }
    if (!pending) return -1;
    // Nothing ready and no timer means no input can ever settle, which is the
    // same deadlock `ts_await` reports.
    if (!ready_head && !timers) exit(13);
    pump_once(1);
  }
}

TsPromise *ts_promise_all(TsArray *ps) {
  // Each promise is borrowed from the array, which owns them and releases
  // them when it goes. Their values are not: the output array takes a
  // reference for each, because the promise it came from still holds one.
  // The output holds what the promises settled with, not the promises, so it
  // counts its elements the way those values are counted. Taking `ps->eops`
  // gave it the promise operations, and releasing it then ran
  // `ts_promise_drop` over a row of doubles. Nothing noticed while the array
  // itself was never released.
  const TsElemOps *vops = NULL;
  for (int64_t i = 0; i < ps->len; i++) {
    TsPromise *p = ts_load_ptr(ps->data + i * 8);
    // As with `race`, every input gets a reaction up front. `all` throws at
    // the first rejection and never awaits the rest, so without this a sibling
    // that also rejected would be reported as unhandled on the way out.
    p->handled = 1;
    if (!vops) vops = p->value_ops;
  }
  // Every input, or the first rejection, whichever comes first. Waiting on
  // them in index order instead meant a rejection was not seen until every
  // input before it had settled, and a sibling that would have finished in the
  // meantime did finish: the answer was the same and the side effects were
  // not. Nothing is allocated until the wait is over, so the raising path has
  // no output array to strand.
  for (;;) {
    int64_t pending = 0, bad = -1;
    for (int64_t i = 0; i < ps->len; i++) {
      TsPromise *p = ts_load_ptr(ps->data + i * 8);
      if (p->state == 2) {
        bad = i;
        break;
      }
      if (!p->state) pending++;
    }
    if (bad >= 0) ts_await_value(ts_load_ptr(ps->data + bad * 8));  // raises
    if (!pending) break;
    // Nothing ready and no timer means no input can ever settle, which is the
    // same deadlock `ts_await` reports.
    if (!ready_head && !timers) exit(13);
    pump_once(1);
  }
  TsArray *out = ts_array_new(8, ps->len, vops);
  for (int64_t i = 0; i < ps->len; i++) {
    TsPromise *p = ts_load_ptr(ps->data + i * 8);
    // `ts_await_value` hands the value over with a reference already taken,
    // and that reference is the one the array keeps. Taking another here
    // counted every element twice, so a `Promise.all` of anything counted
    // never released its results.
    uint64_t v = ts_await_value(p);
    memcpy(out->data + i * 8, &v, 8);
  }
  uint64_t bits;
  memcpy(&bits, &out, 8);
  // `ts_promise_resolved` takes a reference of its own, so the one
  // `ts_array_new` handed over is this function's to release. Without it the
  // output array of every `Promise.all` stayed at a count of one for ever.
  TsPromise *done = ts_promise_resolved(bits, &ts_elem_array);
  ts_array_drop(out);
  return done;
}

// Closures handed to a promise executor: the environment is the promise.
void ts_resolve_f64(void *env, double v) {
  uint64_t bits;
  memcpy(&bits, &v, 8);
  ts_promise_resolve((TsPromise *)env, bits);
}
void ts_resolve_ptr(void *env, void *v) {
  uint64_t bits;
  memcpy(&bits, &v, 8);
  TsPromise *p = env;
  if (!p->state) promise_own_value(p, bits);
  ts_promise_resolve(p, bits);
}
void ts_resolve_void(void *env) { ts_promise_resolve((TsPromise *)env, 0); }

// `new Promise((resolve, reject) => ...)`'s second argument, and the `reject`
// half of `Promise.withResolvers`. Its environment is the promise, exactly as
// `resolve`'s is.
//
// The value is always an `Error`, because that is how the executor's parameter
// is typed, so the counting operations for it are the ones the compiler hands
// over at startup rather than something this has to be told per call.
void ts_reject_error(void *env, void *err) {
  TsPromise *p = env;
  if (p->state) return;
  if (error_ops && err) error_ops->dup(err);
  settle(p, 2, 0, err, error_ops);
}

void ts_set_timeout(void *closure, double ms) {
  Timer *t = timer_new(ms);
  ts_obj_dup(closure);
  t->cb = closure;
}

// --------------------------------------------------------------- generators
//
// A `function*` is the same state machine an `async function` is: the compiler
// splits the body at every `yield`, spills what is live across one into a heap
// frame, and returns. What differs is who drives it. A task is driven by the
// scheduler when the promise it waits on settles; a generator is driven by
// whoever calls `next()`, one value at a time, and may never end.

typedef struct TsGen {
  int32_t rc;
  int32_t kind;
  void (*resume)(void *);
  void *frame;
  void (*drop_frame)(void *);
  uint64_t value;   // the value the last `yield` handed over, as raw bits
  const TsElemOps *value_ops;  // how to count it, from the yielded type
  int32_t yielded;  // set by ts_gen_yield, cleared before each entry
  int32_t done;
} TsGen;

// The generator being driven, so `yield` can reach it without the compiler
// threading a second argument through every resume point. The same shape as
// `cur_task`, and for the same reason.
static TsGen *cur_gen = NULL;

void *ts_gen_new(void (*resume)(void *), void *frame, void (*drop_frame)(void *),
                 const TsElemOps *value_ops) {
  TsGen *g = bump_k(sizeof(TsGen), TS_K_MISC);
  memset(g, 0, sizeof(TsGen));
  g->rc = 1;
  g->kind = TS_OBJ_GEN;
  g->resume = resume;
  g->frame = frame;
  g->drop_frame = drop_frame;
  g->value_ops = value_ops;
  return g;
}

// What the generator is still holding from its last `yield`.
static void gen_release_value(TsGen *g) {
  if (!g->value_ops || !g->value) return;
  void *v;
  memcpy(&v, &g->value, sizeof v);
  g->value_ops->drop(v);
  g->value = 0;
}

void ts_gen_dup(TsGen *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("dup of a generator whose count is already negative", g);
  if (g->kind != TS_OBJ_GEN)
    rc_fail("dup of a generator with a corrupt kind, probably already freed", g);
#endif
  g->rc++;
}

// A generator dropped part way through still owns everything its frame spilled
// at the `yield` it stopped at, which is what releasing the frame lets go.
void ts_gen_drop(TsGen *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("drop of a generator whose count is already negative", g);
  if (g->kind != TS_OBJ_GEN)
    rc_fail("drop of a generator with a corrupt kind, probably already freed", g);
#endif
  if (--g->rc > 0) return;
  gen_release_value(g);
  if (g->frame && g->drop_frame) g->drop_frame(g->frame);
  g->frame = NULL;
  bump_free(g, sizeof(TsGen));
}

TS_ELEM_OPS(ts_elem_gen, TsGen, ts_gen_dup, ts_gen_drop);

// Run to the next `yield`, or to the end. Answers whether a value came back.
int32_t ts_gen_next(TsGen *g) {
  if (!g || g->done) return 0;
  TsGen *prev = cur_gen;
  cur_gen = g;
  // The previous turn's value has been read by now, and the generator is the
  // only thing still holding it.
  gen_release_value(g);
  g->yielded = 0;
  g->resume(g->frame);
  cur_gen = prev;
  if (!g->yielded) {
    g->done = 1;
    gen_release_value(g);
    // Nothing is live across the end of the body, so the frame can go now
    // rather than waiting for the last reference to the generator.
    if (g->frame && g->drop_frame) g->drop_frame(g->frame);
    g->frame = NULL;
  }
  return g->yielded;
}

// As with a promise: the reference comes with the value, because the bits
// carry nothing that would keep the generator alive until the caller has read
// them.
uint64_t ts_gen_value(TsGen *g) {
  if (g->value_ops && g->value) {
    void *raw;
    memcpy(&raw, &g->value, sizeof raw);
    g->value_ops->dup(raw);
  }
  return g->value;
}

void ts_gen_yield(uint64_t bits) {
  if (!cur_gen) return;
  cur_gen->value = bits;
  cur_gen->yielded = 1;
}

int32_t ts_gen_done(TsGen *g) { return g->done; }

// ------------------------------------------------------------- cancellation
//
// The first thing here JavaScript does not have. Swift's model is the one that
// fits a state machine: a task carries a flag, cancellation is cooperative,
// and it is observed at suspension points. Nothing is interrupted mid-turn,
// so a cancelled task is not a task whose invariants were broken half way
// through a statement.
//
// Where the check goes decides whether the throw is catchable.
// `ts_task_park` is a plain call in the park block with no unwind edge, so
// raising there would walk past the frame's cleanups and out of `enter` into
// the scheduler, which has no handler. `ts_await_value` is the terminator of
// the take block and already throws for a rejected promise, so it carries an
// unwind edge and a landing pad. So cancellation is observed in two steps:
// `ts_promise_settled` answers yes for a cancelled task, which sends the body
// to the take block rather than parking it, and `ts_await_value` raises there.
// That is what "checks it before registering as a waiter, and resumes into a
// throw rather than parking" comes to once the throw has to be catchable.

// Where a `CancellationError` keeps its message and how big one is, handed
// over at startup for the same reason the `Error` layout is: only the compiler
// knows, and it is synthesised only when the program can reach it.
static size_t cancel_msg_off, cancel_size;
static void *cancel_vtable;
static const TsElemOps *cancel_ops;

void ts_set_cancel_layout(int64_t off, int64_t size, void *vtable,
                          const TsElemOps *ops) {
  cancel_armed = 1;
  cancel_msg_off = (size_t)off;
  cancel_size = (size_t)size;
  cancel_vtable = vtable;
  cancel_ops = ops;
}

// The value a task cancelled with no reason of its own throws.
static void *cancellation_error(const TsElemOps **ops_out) {
  if (!cancel_size) {
    *ops_out = NULL;
    return NULL;
  }
  TsString *msg = ts_str_new_lit("This operation was cancelled");
  void *err = ts_alloc((int64_t)cancel_size);
  if (cancel_vtable) memcpy(err, &cancel_vtable, sizeof cancel_vtable);
  memcpy((char *)err + cancel_msg_off, &msg, sizeof msg);
  *ops_out = cancel_ops;
  return err;
}

static void task_cancel(TsTask *t, void *reason, const TsElemOps *ops) {
  if (!t || atomic_load_explicit(&t->cancelled, memory_order_relaxed)) return;
  atomic_store_explicit(&t->cancelled, 1, memory_order_relaxed);
  if (reason && ops) {
    ops->dup(reason);
    t->cancel_reason = reason;
    t->cancel_reason_ops = ops;
  }
  // A parked task is waiting on a promise that may never settle, so it has to
  // be made runnable or the cancellation is never observed.
  if (t->waiting_on) {
    TsPromise *p = t->waiting_on;
    for (int32_t i = 0; i < p->nwaiters; i++) {
      if (p->waiters[i] == t) {
        p->waiters[i] = p->waiters[p->nwaiters - 1];
        p->nwaiters--;
        break;
      }
    }
    t->waiting_on = NULL;
    ready_push(t);
  }
  // The subtree goes with it, which recursing reaches: a child cancelled here
  // may have started children of its own.
  for (TsTask *c = t->child_head; c; c = c->sibling_next) task_cancel(c, reason, ops);
}

// Raise what this task was cancelled with, at a suspension point.
[[noreturn]] static void throw_cancelled(TsTask *t) {
  void *v = t->cancel_reason;
  const TsElemOps *ops = t->cancel_reason_ops;
  if (v && ops) {
    // The task keeps its own reference: a task can reach more than one
    // suspension point inside a `finally`, and each throw needs a live value.
    ops->dup(v);
    ts_throw(v, ops);
  }
  const TsElemOps *o;
  void *e = cancellation_error(&o);
  if (!e) trap("a task was cancelled but the program declares no CancellationError");
  ts_throw(e, o);
}

// `new AbortController()`. The controller and its signal are one object: the
// two are separate types to the compiler and the same eight bytes at run time,
// because `.signal` is the identity and nothing distinguishes them otherwise.
struct TsSignal {
  int32_t rc;
  int32_t kind;
  _Atomic int32_t aborted;
  void *reason;
  const TsElemOps *reason_ops;
  // The tasks that said this signal governs them, by calling
  // `throwIfAborted`. Bare pointers, so a task leaving takes itself off.
  TsTask **bound;
  int32_t nbound, bcap;
  struct TsSignal *sig_next;
};

static void task_unbind(TsTask *t) {
  for (TsSignal *s = all_signals; s; s = s->sig_next) {
    for (int32_t i = 0; i < s->nbound; i++) {
      if (s->bound[i] == t) {
        s->bound[i] = s->bound[s->nbound - 1];
        s->nbound--;
        break;
      }
    }
  }
}

void *ts_signal_new(void) {
  TsSignal *s = bump_k(sizeof(TsSignal), TS_K_MISC);
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_SIGNAL;
  s->sig_next = all_signals;
  all_signals = s;
  return s;
}

void ts_signal_dup(TsSignal *s) {
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a signal whose count is already negative", s);
  if (s->kind != TS_OBJ_SIGNAL)
    rc_fail("dup of a signal with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_signal_drop(TsSignal *s) {
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a signal whose count is already negative", s);
  if (s->kind != TS_OBJ_SIGNAL)
    rc_fail("drop of a signal with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  for (TsSignal **pp = &all_signals; *pp; pp = &(*pp)->sig_next) {
    if (*pp == s) {
      *pp = s->sig_next;
      break;
    }
  }
  if (s->reason_ops && s->reason) s->reason_ops->drop(s->reason);
  s->reason = NULL;
  free(s->bound);
  s->bound = NULL;
  bump_free(s, sizeof(TsSignal));
}

TS_ELEM_OPS(ts_elem_signal, TsSignal, ts_signal_dup, ts_signal_drop);

int32_t ts_signal_aborted(TsSignal *s) {
  return atomic_load_explicit(&s->aborted, memory_order_relaxed) != 0;
}

// The caller takes a reference of its own, as everything that hands a counted
// value out of the runtime does.
void *ts_signal_reason(TsSignal *s) {
  if (s->reason && s->reason_ops) s->reason_ops->dup(s->reason);
  return s->reason;
}

// `abort(reason)`. The reason is required, because node's default is a
// `DOMException` reading "This operation was aborted" and bun's reads "The
// operation was aborted." -- there is no default this compiler could pick that
// agrees with both, so it asks for one rather than inventing a third.
void ts_signal_abort(TsSignal *s, void *reason, const TsElemOps *ops) {
  if (atomic_load_explicit(&s->aborted, memory_order_relaxed)) return;
  if (reason && ops) {
    ops->dup(reason);
    s->reason = reason;
    s->reason_ops = ops;
  }
  atomic_store_explicit(&s->aborted, 1, memory_order_relaxed);
  for (int32_t i = 0; i < s->nbound; i++) task_cancel(s->bound[i], reason, ops);
  s->nbound = 0;
}

// `signal.throwIfAborted()`. Standard where it throws, and the point at which
// the running task says this signal governs it: from here on the cancellation
// is observed at every suspension point rather than only where the program
// remembers to look. A program that never calls this is not affected at all,
// which is what makes the stronger guarantee something asked for rather than
// something imposed.
void ts_signal_check(TsSignal *s) {
  if (atomic_load_explicit(&s->aborted, memory_order_relaxed)) {
    if (s->reason && s->reason_ops) {
      s->reason_ops->dup(s->reason);
      ts_throw(s->reason, s->reason_ops);
    }
    const TsElemOps *o;
    void *e = cancellation_error(&o);
    if (!e) trap("a signal was aborted but the program declares no CancellationError");
    ts_throw(e, o);
  }
  if (!cur_task) return;
  for (int32_t i = 0; i < s->nbound; i++)
    if (s->bound[i] == cur_task) return;
  if (s->nbound == s->bcap) {
    s->bcap = s->bcap ? s->bcap * 2 : 2;
    s->bound = realloc(s->bound, sizeof(TsTask *) * (size_t)s->bcap);
    if (!s->bound) trap("out of memory");
  }
  s->bound[s->nbound++] = cur_task;
}

// ---------------------------------------------------- structured concurrency
//
// Swift's `TaskGroup`, Rust's `JoinSet`, C++'s `when_all`. Children are owned
// by a scope, leaving the scope waits for them, and an error in one cancels
// the rest. What that buys is that no task outlives the scope that started it,
// so "spawn and forget" stops being a way to leak work.
//
// The children are ordinary tasks, started from inside the group body's task,
// so they are already that task's children in the tree cancellation walks.
// The group holds their promises and nothing else: a task is freed the moment
// it finishes, and holding one would be a dangling pointer the first time a
// group outlived a child.

static TsTask *group_owner(TsGroup *g);

struct TsGroup {
  int32_t rc;
  int32_t kind;
  const TsElemOps *value_ops;   // how to count what a child answers with
  TsTask *owner;                // the task the group was made in
  TsPromise **kids;
  int32_t nkids, kcap;
};

static TsTask *group_owner(TsGroup *g) { return g->owner; }

void *ts_group_new(const TsElemOps *value_ops) {
  TsGroup *g = bump_k(sizeof(TsGroup), TS_K_MISC);
  memset(g, 0, sizeof *g);
  g->rc = 1;
  g->kind = TS_OBJ_GROUP;
  g->value_ops = value_ops;
  g->owner = cur_task;
  return g;
}

void ts_group_dup(TsGroup *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("dup of a task group whose count is already negative", g);
  if (g->kind != TS_OBJ_GROUP)
    rc_fail("dup of a task group with a corrupt kind, probably already freed", g);
#endif
  g->rc++;
}

// Cancel every child of the task this group was made in.
//
// By task rather than by promise: a promise says nothing about who is settling
// it, and the tree is where the answer already is. Children started before the
// group are cancelled too, which is what a scope means -- the group is the
// scope of the task that owns it.
static void group_cancel(TsGroup *g) {
  if (!g->owner) return;
  const TsElemOps *ops;
  void *reason = cancellation_error(&ops);
  // Only this group's children, not every child the owner has. The body that
  // spawned them is a child of the same task and is not part of what the group
  // owns, so cancelling it here would stop the very code doing the collecting.
  for (TsTask *c = g->owner->child_head; c; c = c->sibling_next)
    if (c->group == g) task_cancel(c, reason, ops);
  if (reason && ops) ops->drop(reason);
}

// Wait for every child to settle, whatever the outcome. Driving the loop is
// re-entrant in the same sense `ts_await` is: the task calling this is running
// rather than ready, so nothing here can re-enter it.
//
// An empty ready queue with no timer pending is the state where nothing can
// change the answer, which is the same deadlock `ts_await` reports and node
// calls an unfinished top-level await. Exiting 13 here rather than spinning is
// the decision that had to be made before this was built.
// Answers with the index of the first child, in spawn order, to have
// rejected, or -1 if every child settled without one.
//
// `stop_on_error` is what makes "an error in one cancels the rest" mean
// anything: waiting for every child first and only then looking for a failure
// would let the siblings run to the end before noticing, which is the same as
// not cancelling them at all.
static int32_t group_wait(TsGroup *g, int stop_on_error) {
  for (;;) {
    int32_t pending = 0;
    for (int32_t i = 0; i < g->nkids; i++) {
      if (stop_on_error && g->kids[i]->state == 2) return i;
      if (!g->kids[i]->state) pending++;
    }
    if (!pending) return -1;
    if (!ready_head && !timers) exit(13);
    pump_once(1);
  }
}

// Cancel the rest and wait for them, then raise what the failing child threw.
[[noreturn]] static void group_fail(TsGroup *g, int32_t bad) {
  TsPromise *p = g->kids[bad];
  group_cancel(g);
  group_wait(g, 0);
  if (p->error_ops && p->error) p->error_ops->dup(p->error);
  ts_throw(p->error, p->error_ops);
}

// A group dropped without being joined cancels what it started and waits, so
// the frames those children were holding are released here rather than living
// as long as the process. That is what makes leaving the scope wait whether by
// returning or by throwing: both go through this.
void ts_group_drop(TsGroup *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("drop of a task group whose count is already negative", g);
  if (g->kind != TS_OBJ_GROUP)
    rc_fail("drop of a task group with a corrupt kind, probably already freed", g);
#endif
  if (--g->rc > 0) return;
  int32_t pending = 0;
  for (int32_t i = 0; i < g->nkids; i++)
    if (!g->kids[i]->state) pending++;
  if (pending) {
    group_cancel(g);
    group_wait(g, 0);
  }
  for (int32_t i = 0; i < g->nkids; i++) ts_promise_drop(g->kids[i]);
  free(g->kids);
  g->kids = NULL;
  bump_free(g, sizeof(TsGroup));
}

TS_ELEM_OPS(ts_elem_group, TsGroup, ts_group_dup, ts_group_drop);

// `group.spawn(f)`: the caller has already run `f`, because calling an async
// function runs it to its first suspension point and that is what JavaScript
// does everywhere else here. What is new is that the promise is the group's
// from now on.
// The two halves of `group.spawn(f)`: arm the adoption, run `f`, record what
// it answered with. Split because the compiler is what calls `f`, through a
// closure the runtime knows nothing about.
void ts_group_spawning(TsGroup *g) {
  adopting = g;
  adopting_caller = cur_task;
}

void ts_group_add(TsGroup *g, TsPromise *p) {
  // `f` may have answered with a promise no task settles, in which case
  // nothing was adopted and the arming has to be taken back down.
  adopting = NULL;
  // The group takes the outcome, so a child that rejects is not an unhandled
  // rejection even where the group cancels the rest before reading it.
  p->handled = 1;
  ts_promise_dup(p);
  if (g->nkids == g->kcap) {
    g->kcap = g->kcap ? g->kcap * 2 : 4;
    g->kids = realloc(g->kids, sizeof(TsPromise *) * (size_t)g->kcap);
    if (!g->kids) trap("out of memory");
  }
  g->kids[g->nkids++] = p;
}

// Wait for every child and answer with what they answered, in spawn order.
//
// The first child to reject is what this throws, and the rest are cancelled
// before it does: an error in one is an error in the group. The wait comes
// first, so the array is complete before anything is read out of it.
TsArray *ts_group_collect(TsGroup *g) {
  int32_t bad = group_wait(g, 1);
  if (bad >= 0) group_fail(g, bad);
  // Built with the *result* element operations, not the children's promise
  // ones: the array holds what each child answered with. Getting that wrong is
  // an array that releases its contents as promises, which is the mistake
  // `Promise.all` made and `examples/leaks/rejection_and_all.ts` pins.
  TsArray *out = ts_array_new(8, g->nkids, g->value_ops);
  for (int32_t i = 0; i < g->nkids; i++) {
    uint64_t v = ts_promise_take_value(g->kids[i]);
    memcpy(out->data + (size_t)i * 8, &v, sizeof v);
  }
  return out;
}

// Leaving the scope on the way out of the body: wait, and raise the first
// child failure. Separate from `collect` because a body that never collected
// still may not leave children running.
void ts_group_join(TsGroup *g) {
  int32_t bad = group_wait(g, 1);
  if (bad >= 0) group_fail(g, bad);
}

// Leaving the scope with an exception already in flight: cancel, wait, and
// keep the exception that got us here. A child's own failure is not raised
// over the top of the one being handled.
void ts_group_abandon(TsGroup *g) {
  group_cancel(g);
  group_wait(g, 0);
}

int64_t ts_group_size(TsGroup *g) { return g->nkids; }

// --------------------------------------------------- asynchronous generators
//
// A plain generator is driven by whoever calls `next()`, one value at a time,
// and never leaves the caller's stack. An async generator may `await` between
// two yields, so the caller's `next()` has to return before the value exists:
// it hands back a promise instead, and the scheduler drives the gap.
//
// So the body needs a task, and the task outlives any one `next()`. What the
// task's promise is changes per step: it is whichever queued request is at the
// head, so the catch-all every coroutine carries rejects the right one.

static TsAsyncGen *cur_agen_of(TsTask *t) { return t ? t->agen : NULL; }

void *ts_agen_new(void (*resume)(void *), void *frame, void (*drop_frame)(void *),
                  const TsElemOps *value_ops) {
  TsAsyncGen *g = bump_k(sizeof(TsAsyncGen), TS_K_MISC);
  memset(g, 0, sizeof *g);
  g->rc = 1;
  g->kind = TS_OBJ_AGEN;
  g->resume = resume;
  g->frame = frame;
  g->drop_frame = drop_frame;
  g->value_ops = value_ops;
  return g;
}

static void agen_release_value(TsAsyncGen *g) {
  if (!g->value_ops || !g->value) return;
  void *v;
  memcpy(&v, &g->value, sizeof v);
  g->value_ops->drop(v);
  g->value = 0;
}

// Take the task back off whatever list holds it. A waiter list and the ready
// queue both hold bare pointers, so freeing a task still on one is a
// use-after-free the next time that list is walked.
static void agen_detach_task(TsAsyncGen *g) {
  TsTask *t = g->task;
  if (!t) return;
  if (t->waiting_on) {
    TsPromise *p = t->waiting_on;
    for (int32_t i = 0; i < p->nwaiters; i++) {
      if (p->waiters[i] == t) {
        p->waiters[i] = p->waiters[p->nwaiters - 1];
        p->nwaiters--;
        break;
      }
    }
    t->waiting_on = NULL;
  } else if (t->parked) {
    for (TsTask **pp = &ready_head; *pp; pp = &(*pp)->next) {
      if (*pp == t) {
        *pp = t->next;
        if (ready_tail == t) {
          ready_tail = ready_head;
          for (TsTask *w = ready_head; w; w = w->next) ready_tail = w;
        }
        break;
      }
    }
  }
  t->frame = NULL;
  t->promise = NULL;
  t->agen = NULL;
  task_unregister(t);
  live_tasks--;
  bump_free(t, sizeof(TsTask));
  g->task = NULL;
}

// The body ran off its end. Everything it spilled goes with the frame, which
// is released now rather than when the last reference to the generator does.
static void agen_end(TsAsyncGen *g) {
  g->done = 1;
  agen_release_value(g);
  agen_detach_task(g);
  if (g->frame && g->drop_frame) g->drop_frame(g->frame);
  g->frame = NULL;
}

// Settle the request at the head of the queue and take it off.
//
// `yielded` says whether there is a value, and the generator hands its
// reference straight over rather than taking a second: nothing else is holding
// it by the time this runs.
static void agen_settle_head(TsAsyncGen *g, int yielded) {
  AgenStep *s = g->qhead;
  if (!s) return;
  g->qhead = s->next;
  if (!g->qhead) g->qtail = NULL;
  TsPromise *p = s->p;
  bump_free(s, sizeof(AgenStep));
  if (g->task) g->task->promise = NULL;
  p->agen_done = !yielded;
  if (!p->state) {
    if (yielded) {
      p->value_ops = g->value_ops;
      ts_promise_resolve(p, g->value);
      g->value = 0;
    } else {
      ts_promise_resolve(p, 0);
    }
  } else {
    // The body threw, and the catch-all rejected this promise before
    // returning. Whatever the last `yield` left is still the generator's.
    agen_release_value(g);
  }
  ts_promise_drop(p);
}

static void agen_pump(TsAsyncGen *g);

// One entry into the body has returned. It either handed a value over, parked
// on a promise, or ran to the end, and those are the only three.
static void agen_after_step(TsAsyncGen *g) {
  if (!g->yielded && g->task && g->task->parked) return;
  if (!g->yielded) agen_end(g);
  agen_settle_head(g, g->yielded);
  // Entered by the scheduler rather than from the loop below, so the next
  // queued request is this function's to start.
  if (!g->running) agen_pump(g);
}

static void agen_pump(TsAsyncGen *g) {
  if (g->running) return;
  g->running = 1;
  while (g->qhead) {
    if (g->done) {
      agen_settle_head(g, 0);
      continue;
    }
    if (!g->task) {
      TsTask *t = bump_k(sizeof(TsTask), TS_K_TASK);
      memset(t, 0, sizeof *t);
      t->resume = g->resume;
      t->frame = g->frame;
      t->agen = g;
      task_register(t);
      live_tasks++;
      g->task = t;
    }
    g->task->promise = g->qhead->p;
    enter(g->task);
    // Parked on an `await`: the scheduler owns the next entry, and the head of
    // the queue is still waiting for it.
    if (g->task && g->task->parked) break;
  }
  g->running = 0;
}

// One step. The promise settles at the next `yield`, at the end of the body,
// or with whatever the body threw.
TsPromise *ts_agen_step(TsAsyncGen *g) {
  TsPromise *p = ts_promise_new_of(g->value_ops);
  if (g->done) {
    p->agen_done = 1;
    ts_promise_resolve(p, 0);
    return p;
  }
  AgenStep *s = bump_k(sizeof(AgenStep), TS_K_TASK);
  s->p = p;
  s->next = NULL;
  ts_promise_dup(p);  // the queue's own reference, released when it settles
  if (g->qtail) g->qtail->next = s;
  else g->qhead = s;
  g->qtail = s;
  agen_pump(g);
  return p;
}

// Whether the step this promise settled was the one that ended the body.
int32_t ts_agen_step_done(TsPromise *p) { return p->agen_done; }

void ts_agen_yield(uint64_t bits) {
  TsAsyncGen *g = cur_agen_of(cur_task);
  if (!g) return;
  g->value = bits;
  g->yielded = 1;
}

void ts_agen_dup(TsAsyncGen *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("dup of an async generator whose count is already negative", g);
  if (g->kind != TS_OBJ_AGEN)
    rc_fail("dup of an async generator with a corrupt kind, probably already freed", g);
#endif
  g->rc++;
}

// An async generator dropped part way through still owns everything its frame
// spilled at the suspension it stopped at, and may still have a task parked on
// some promise's waiter list. Both go here.
void ts_agen_drop(TsAsyncGen *g) {
  if (!g || g->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (g->rc < 0) rc_fail("drop of an async generator whose count is already negative", g);
  if (g->kind != TS_OBJ_AGEN)
    rc_fail("drop of an async generator with a corrupt kind, probably already freed", g);
#endif
  if (--g->rc > 0) return;
  while (g->qhead) {
    AgenStep *s = g->qhead;
    g->qhead = s->next;
    ts_promise_drop(s->p);
    bump_free(s, sizeof(AgenStep));
  }
  g->qtail = NULL;
  agen_release_value(g);
  // Before the frame goes: the promise this task is parked on is one of the
  // things the frame is holding, so releasing the frame first would leave this
  // walking a freed waiter list.
  agen_detach_task(g);
  if (g->frame && g->drop_frame) g->drop_frame(g->frame);
  g->frame = NULL;
  bump_free(g, sizeof(TsAsyncGen));
}

TS_ELEM_OPS(ts_elem_agen, TsAsyncGen, ts_agen_dup, ts_agen_drop);

// ---------------------------------------------------------------- iterators
//
// Backed by the dense entry snapshot the collections already build. Iterators
// are single-pass, so consuming one advances its cursor permanently.

typedef struct TsIter {
  int32_t rc;
  int32_t kind;
  TsArray *items;
  int64_t pos;
} TsIter;

/// An iterator keeps the array it walks, so it takes a reference to it. The
/// snapshot `Map.keys()` builds has no other owner once the expression that
/// produced it has been consumed, and iterating a freed one is the bug this
/// exists to prevent.
TsIter *ts_iter_new(TsArray *a) {
  TsIter *it = bump_k(sizeof(TsIter), TS_K_MISC);
  it->rc = 1;
  it->kind = TS_OBJ_ITER;
  it->items = a;
  it->pos = 0;
  ts_array_dup(a);
  return it;
}

void ts_iter_dup(TsIter *it) {
  if (!it || it->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (it->rc < 0) rc_fail("dup of an iterator whose count is already negative", it);
  if (it->kind != TS_OBJ_ITER)
    rc_fail("dup of an iterator with a corrupt kind, probably already freed", it);
#endif
  it->rc++;
}

void ts_iter_drop(TsIter *it) {
  if (!it || it->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (it->rc < 0) rc_fail("drop of an iterator whose count is already negative", it);
  if (it->kind != TS_OBJ_ITER)
    rc_fail("drop of an iterator with a corrupt kind, probably already freed", it);
#endif
  if (--it->rc > 0) return;
  ts_array_drop(it->items);
  it->items = NULL;
  bump_free(it, sizeof(TsIter));
}

/// The elements not yet consumed, as an array; the iterator is left exhausted.
TsArray *ts_iter_rest(TsIter *it) {
  TsArray *a = it->items;
  int64_t n = a->len - it->pos;
  if (n < 0) n = 0;
  TsArray *out = ts_array_new(a->elem_size, n, a->eops);
  memcpy(out->data, a->data + it->pos * a->elem_size, (size_t)(n * a->elem_size));
  array_retain_all(out);
  it->pos = a->len;
  return out;
}

void *ts_iter_next_slot(TsIter *it) {
  if (it->pos >= it->items->len) return NULL;
  return it->items->data + it->pos++ * it->items->elem_size;
}

/// Replaces `dst`'s contents with `src`'s, used when building an array
/// literal that contains a spread.
void ts_array_adopt(TsArray *dst, TsArray *src) {
  stat_release((size_t)(dst->cap * dst->elem_size));
  free(dst->data);
  dst->len = src->len;
  dst->cap = src->cap;
  dst->elem_size = src->elem_size;
  dst->data = src->data;
  dst->eops = src->eops;
  // The payload moved rather than being shared, so releasing `src` afterwards
  // must not free it twice or release the elements a second time.
  src->data = NULL;
  src->len = 0;
  src->cap = 0;
}

/// One entry per UTF-16 code unit, which is what `split("")` yields. An
/// astral character becomes its two surrogate halves; each half is encoded in
/// WTF-8 so it round-trips through the runtime, and printing one emits
/// U+FFFD, which is what Node does when writing a lone surrogate to a UTF-8
/// stream.
TsArray *ts_str_units(TsString *s) {
  ts_str_flatten(s);
  // One entry per UTF-16 code unit, and `u16len` already counted them.
  TsArray *out = ts_array_new(8, s->u16len, &ts_elem_str);
  out->len = 0;
  const char *d = s->data;
  for (int64_t i = 0; i < s->len;) {
    int adv = utf8_adv((unsigned char)d[i]);
    if (i + adv > s->len) adv = 1;
    if (adv == 4) {
      uint32_t cp = utf8_decode(d + i, 4) - 0x10000;
      uint32_t hi = 0xD800 + (cp >> 10), lo = 0xDC00 + (cp & 0x3FF);
      for (uint32_t half = 0; half < 2; half++) {
        char b[4];
        int n = utf8_encode(half ? lo : hi, b);
        char *buf = bump((size_t)n + 1);
        memcpy(buf, b, (size_t)n);
        buf[n] = 0;
        TsString *c = str_alloc(buf, n);
        c->u16len = 1;  // a surrogate half is one code unit
        memcpy(ts_array_push_slot(out), &c, 8);
      }
    } else {
      TsString *c = str_sub(s, i, i + adv);
      memcpy(ts_array_push_slot(out), &c, 8);
    }
    i += adv;
  }
  return out;
}

/// One entry per Unicode code point, which is what spreading a string or
/// `for...of` over it yields.
TsArray *ts_str_chars(TsString *s) {
  ts_str_flatten(s);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  const char *d = s->data;
  for (int64_t i = 0; i < s->len;) {
    int adv = utf8_adv((unsigned char)d[i]);
    if (i + adv > s->len) adv = 1;
    TsString *c = str_sub(s, i, i + adv);
    memcpy(ts_array_push_slot(out), &c, 8);
    i += adv;
  }
  return out;
}
