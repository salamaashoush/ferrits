// The layouts and the allocator every module shares.
//
// A type here is one the compiler also knows: `src/emit.rs` writes the same
// struct as an LLVM type and `abi-check` compares the two, so a field added on
// one side and not the other is a build failure rather than a miscompile.
#ifndef TS_RT_H
#define TS_RT_H

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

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

static inline int utf8_adv(unsigned char c) {
  return c < 0x80 ? 1 : (c < 0xE0 ? 2 : (c < 0xF0 ? 3 : 4));
}

static inline int64_t u16_len_of(const char *d, int64_t n) {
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

// A closure carries the release for the environment it captured, because the
// function type says nothing about what a lambda closed over. NULL means the
// environment belongs to someone else, which is how `new Promise` hands its
// `resolve` the promise itself.
typedef struct {
  void *code;
  void *env;
  void (*edrop)(void *);
} TsClosureRef;

[[noreturn]] void ts_oob(int64_t index, int64_t len);
[[noreturn]] static inline void trap(const char *msg) {
  fprintf(stderr, "tsllvm: %s\n", msg);
  exit(1);
}

// What each allocation was for. Knowing that a workload is 90% string
// headers and 10% array payload decides which one is worth fixing first.
enum TsAllocKind {
  TS_K_OBJECT, TS_K_STR_HDR, TS_K_STR_DATA, TS_K_ARRAY_HDR, TS_K_ARRAY_DATA,
  TS_K_MAP, TS_K_TASK, TS_K_MISC, TS_K__N
};

#ifdef TS_STATS
void tsi_stat_req_k(size_t n, enum TsAllocKind k);
void tsi_stat_reserve(size_t n);
void tsi_stat_release(size_t n);
#else
#define tsi_stat_req_k(n, k) ((void)0)
#define tsi_stat_reserve(n)  ((void)0)
#define tsi_stat_release(n)  ((void)0)
#endif
uint64_t ts_stats_live(void);

#ifdef TS_RC_CHECK
#define TS_POISON 0xDD
// Every counted type checks its own count, so this is reached from four units
// and inlines into each rather than becoming a symbol every binary carries.
[[noreturn]] static inline void rc_fail(const char *what, const void *p) {
  fprintf(stderr, "tsllvm: reference counting bug: %s (%p)\n", what, p);
  abort();
}
#endif

void *tsi_xalloc_k(size_t n, enum TsAllocKind k);
#define xalloc(n) tsi_xalloc_k((n), TS_K_MISC)
void *tsi_bump_k(size_t n, enum TsAllocKind k);
#define bump(n) tsi_bump_k((n), TS_K_MISC)
void tsi_bump_free(void *p, size_t n);

void *ts_alloc(int64_t size);
void ts_free(void *p, int64_t size);
void ts_obj_dup(void *p);
int32_t ts_obj_release(void *p);
void *ts_closure_new(void *code, void *env);
void ts_closure_drop(void *p);
void ts_box_drop(void *p);

#define TS_ELEM_OPS(table, type, dup, drop)              \
  static void table##_dup(void *p) { dup((type *)p); }   \
  static void table##_drop(void *p) { drop((type *)p); } \
  extern const TsElemOps table;                          \
  const TsElemOps table = { table##_dup, table##_drop }

#endif
