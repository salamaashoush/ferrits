// The layouts and the allocator every module shares.
//
// A type here is one the compiler also knows: `crates/ferrits/src/emit.rs` writes the same
// struct as an LLVM type and `abi-check` compares the two, so a field added on
// one side and not the other is a build failure rather than a miscompile.
#ifndef TS_RT_H
#define TS_RT_H

#include <math.h>
#include <stddef.h>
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

// The two halves of that encoding, in one place.
//
// `rc <= 0` is the same single comparison `rc == TS_RC_PERSISTENT` was, so a
// program that shares nothing pays *nothing at all* for the facility: the fast
// path is the increment it always was and the extra test rides inside the one
// that was already there. That is the whole reason the encoding has this shape
// rather than a flag beside the count, and it is what
// `benchmarks/run.sh` holds: not one line of it moved when the negative half
// came into use.
//
// A shared count's magnitude is its number of references, so taking one is a
// *decrement*. Relaxed on the way up, because nothing is published alongside
// it; acquire-release on the way down, because whoever runs the free has to
// see every write the other threads made through the value before they let go.
// The *read* is a relaxed atomic and the thread-local *write* is plain, and
// which is which is load-bearing rather than an oversight.
//
// Neither costs anything: on every machine this targets a relaxed load is the
// same `mov` a plain one is, with no fence and no lock prefix.
//
// The read has to be atomic because it races with another thread's atomic
// write to a value that has been shared. `--tsan` reported exactly that, four
// times, on the first program to share anything, and the report is right.
//
// The thread-local write has to stay plain because that is the bug this whole
// design is trying not to have. Two threads incrementing a *thread-local*
// count lose an update, and if that store were atomic too the report would go
// away without the bug going away with it: a relaxed atomic increment from two
// threads is a lost update that no sanitiser calls a race. Making it plain is
// what keeps `--tsan` able to say so.
// Whether two byte ranges of one length are equal, without a call for the
// short ones. A table's keys and a program's identifiers are a few bytes to a
// few dozen, and `memcmp` paid a call into the C library and its length
// dispatch for each, nearly 2% of tsc-ts. Two loads from each end cover any
// length up to twice the load's width, overlapping in the middle.
static inline int tsi_bytes_eq(const char *x, const char *y, size_t n) {
  if (n >= 8 && n <= 16) {
    uint64_t a, b, c, d;
    memcpy(&a, x, 8);
    memcpy(&b, y, 8);
    memcpy(&c, x + n - 8, 8);
    memcpy(&d, y + n - 8, 8);
    return ((a ^ b) | (c ^ d)) == 0;
  }
  if (n >= 4 && n < 8) {
    uint32_t a, b, c, d;
    memcpy(&a, x, 4);
    memcpy(&b, y, 4);
    memcpy(&c, x + n - 4, 4);
    memcpy(&d, y + n - 4, 4);
    return ((a ^ b) | (c ^ d)) == 0;
  }
  if (n < 4) {
    for (size_t i = 0; i < n; i++)
      if (x[i] != y[i]) return 0;
    return 1;
  }
  return memcmp(x, y, n) == 0;
}

// A count read for a test rather than for a change.
//
// Atomic for the reason the reads inside the two below are: a value that has
// been shared is written atomically by other threads, and a plain read beside
// that is a data race whatever the answer. Relaxed, so it is the same `mov`
// either way, and LLVM merges it with the read that follows.
static inline int32_t tsi_rc_read(const int32_t *rc) {
  return __atomic_load_n(rc, __ATOMIC_RELAXED);
}

// The two halves of each operation take the count already read, because a
// caller that tested it for persistence first would otherwise read it twice:
// an atomic load is never merged with the one before it, and the release of
// every object paid a load, a test and a branch for the second.
static inline void tsi_rc_dup_read(int32_t *rc, int32_t n) {
  if (n <= 0) {
    if (n == TS_RC_PERSISTENT) return;
    __atomic_fetch_sub(rc, 1, __ATOMIC_RELAXED);
    return;
  }
  *rc = n + 1;
}

static inline void tsi_rc_dup(int32_t *rc) {
  tsi_rc_dup_read(rc, __atomic_load_n(rc, __ATOMIC_RELAXED));
}

// Whether that was the last reference.
static inline int32_t tsi_rc_release_read(int32_t *rc, int32_t n) {
  if (n <= 0) {
    if (n == TS_RC_PERSISTENT) return 0;
    return __atomic_fetch_add(rc, 1, __ATOMIC_ACQ_REL) == -1;
  }
  *rc = n - 1;
  return n == 1;
}

static inline int32_t tsi_rc_release(int32_t *rc) {
  return tsi_rc_release_read(rc, __atomic_load_n(rc, __ATOMIC_RELAXED));
}

// Make a value's count shared, if it is not already and is not persistent.
//
// One way only: nothing here ever makes a shared count thread-local again. A
// value several threads have held cannot be proved back into one thread's
// hands, and the alternative to that proof is a wrong answer.
static inline void tsi_rc_share(int32_t *rc) {
  int32_t n = __atomic_load_n(rc, __ATOMIC_RELAXED);
  if (n <= 0) return;
  __atomic_store_n(rc, -n, __ATOMIC_RELEASE);
}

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
// The layout number lives in bits 8 to 26, which leaves the top five for the
// cycle collector's own marks. Every read of the number masks them off, and the
// emitter's union tag does the same, so the two uses of one word cannot see
// each other.
#define TS_ID_SHIFT 8
#define TS_ID_MASK 0x7FFFF
// A value a collection found alive, which the next young collection treats as
// referenced from outside rather than walking: `runtime/cycle.c`.
#define TS_OLD (1u << 27)
#define TS_KIND_TAG(k) ((int32_t)((((uint32_t)(k)) >> TS_ID_SHIFT) & TS_ID_MASK))

// A layout number is only meaningful where this says one was written. Shape
// zero is a real layout, so the absence of a number cannot be told from the
// number itself.
#define TS_TRACED (1u << 30)
// An array carries no layout number, so the first of those bits says it was
// published: its elements decide whether the collector may walk it, and a
// published one it never may (`runtime/clone.c`).
#define TS_ARRAY_PUBLISHED (1u << TS_ID_SHIFT)
// The second says the array is a regular expression's match, whose block holds
// the subject and the group names past the array's own fields. A match goes
// where a `string[]` does, so the release that frees it may be an array's,
// which hands the blocks to `tsi_match_free_blocks` on seeing this.
#define TS_ARRAY_MATCH (2u << TS_ID_SHIFT)
// The third, on an array or a table, says it is a region's member and its
// payload is the region's too: it grows inside the region and is never freed
// on its own.
#define TS_IN_REGION (4u << TS_ID_SHIFT)
// The fourth says the array is a `TemplateStringsArray`, carrying its `.raw`
// `TsArray *` past the array header, freed with it by `tsi_array_free_blocks`.
#define TS_ARRAY_TEMPLATE (8u << TS_ID_SHIFT)
// The fifth says the array header was allocated as a `TsHeapArray` with an
// inline small-buffer payload right after the `TsArray` header. The bit stays
// set even if the array later grows to an external payload so freeing the
// header returns `sizeof(TsHeapArray)` to the right size class.
#define TS_ARRAY_INLINE (16u << TS_ID_SHIFT)
// The sixth says the array is a live coercing view over a backing `TsArray *`,
// adapting element reads and writes on the fly so mutations through typed views
// (e.g. `Deferred<A, E>.resumes.push(...)`) update the backing array in place.
#define TS_ARRAY_VIEW (32u << TS_ID_SHIFT)
// Where the collector has got to with this object, in Bacon and Rajan's
// colours: black is in use, gray is being trial-decremented, white is provably
// garbage, and purple is a candidate waiting in the buffer.
#define TS_COLOUR_SHIFT 28
#define TS_COLOUR_MASK (3u << TS_COLOUR_SHIFT)
#define TS_BLACK (0u << TS_COLOUR_SHIFT)
#define TS_GRAY (1u << TS_COLOUR_SHIFT)
#define TS_WHITE (2u << TS_COLOUR_SHIFT)
#define TS_PURPLE (3u << TS_COLOUR_SHIFT)
#define TS_BUFFERED (1u << 31)

enum {
  TS_OBJ_ARRAY = 0x41,
  TS_OBJ_ITER = 0x49,
  TS_OBJ_PROMISE = 0x50,
  TS_OBJ_GEN = 0x47,
  TS_OBJ_AGEN = 0x53,
  TS_OBJ_SIGNAL = 0x43,
  TS_OBJ_GROUP = 0x52,
  TS_OBJ_MAP = 0x4D,
  TS_OBJ_STATS = 0x54,
  TS_OBJ_FH = 0x48,
  TS_OBJ_WATCH = 0x57,
  TS_OBJ_HTTP = 0x44,
  TS_OBJ_MSG = 0x45,
  TS_OBJ_HEADERS = 0x46,
  TS_OBJ_CODER = 0x4B,
  TS_OBJ_STREAM = 0x42,
  TS_OBJ_READER = 0x4E,
  TS_OBJ_WRITABLE = 0x55,
  TS_OBJ_WRITER = 0x56,
  TS_OBJ_TRANSFORM = 0x58,
  TS_OBJ_URL = 0x59,
  TS_OBJ_PARAMS = 0x5A,
  TS_OBJ_PLAIN = 0x4F,
  TS_OBJ_DATE = 0x4A,
  TS_OBJ_STDIO = 0x4C,
  TS_OBJ_CONSOLE = 0x51,
  TS_OBJ_REGEXP = 0x5B,
  TS_OBJ_UDP = 0x5C,
  TS_OBJ_DNSQ = 0x5D,
  TS_OBJ_BUFFER = 0x5E,
  TS_OBJ_BIGINT = 0x5F,
  TS_OBJ_WASM_MEMORY = 0x60,
  TS_OBJ_WASI = 0x61,
  TS_OBJ_WASM_EXN = 0x62,
  TS_OBJ_READLINE = 0x63,
  TS_OBJ_HASH = 0x64,
  TS_OBJ_CRYPTOKEY = 0x65,
  TS_OBJ_TLSCTX = 0x66,
  TS_OBJ_ZLIB = 0x67,
  TS_OBJ_CIPHER = 0x6A,
  TS_OBJ_ALS = 0x6C,
  TS_OBJ_ALSFRAME = 0x6D,
  TS_OBJ_WS = 0x70,
  TS_OBJ_WSSRV = 0x73,
  TS_OBJ_BLOB = 0x71,
  TS_OBJ_TIMEOUT = 0x72,
  TS_OBJ_EVENT = 0x76,
  TS_OBJ_TARGET = 0x77,
  TS_OBJ_DIRENT = 0x78,
  TS_OBJ_DIR = 0x79,
  TS_OBJ_PERF_ENTRY = 0x7C,
  TS_OBJ_CHILD = 0x7E,
  TS_OBJ_CHILD_WAIT = 0x7F,
  TS_OBJ_STATWATCHER = 0x80,
  TS_OBJ_SQLITE_DB = 0x81,
  TS_OBJ_SQLITE_STMT = 0x82,
  TS_OBJ_LIBRARY = 0x83,
  TS_OBJ_SQLITE_SESSION = 0x84,
  TS_OBJ_NUMBER_FORMAT = 0x85,
  TS_OBJ_LIST_FORMAT = 0x86,
  TS_OBJ_PLURAL_RULES = 0x87,
  TS_OBJ_NAPI = 0x88,
  TS_OBJ_IMMEDIATE = 0x89,
  TS_OBJ_PG = 0x8A,
  TS_OBJ_PG_STMT = 0x8B,
  TS_OBJ_NAPI_HELD = 0x8C,
  TS_OBJ_PG_POOL = 0x8D,
  TS_OBJ_WORKER = 0x8E,
  TS_OBJ_COLLATOR = 0x8F,
  TS_OBJ_RELATIVE_FORMAT = 0x90,
  TS_OBJ_DISPLAY_NAMES = 0x91,
  TS_OBJ_SEGMENTER = 0x92,
  TS_OBJ_DATE_TIME_FORMAT = 0x93,
  TS_OBJ_SEGMENTS = 0x94,
  TS_OBJ_PAR_SCOPE = 0x95,
  TS_OBJ_DURATION_FORMAT = 0x96,
  TS_OBJ_LOCALE = 0x97,
  TS_OBJ_PORT = 0x98,
  TS_OBJ_SYMBOL = 0x99,
  TS_OBJ_DESC = 0x9A,
  // A witness: the value it views and the table it reads it through. The
  // number in the id bits is the view's, so a method that reads `this`
  // through another view can find the table for it from the header.
  TS_OBJ_IFACE = 0x9B,
  TS_OBJ_FORMDATA = 0x9C,
  TS_OBJ_JS = 0x9D,
  TS_OBJ_GPU = 0x9F,
  TS_OBJ_SKIA = 0xA0,
  TS_OBJ_AUDIO = 0xA1,
  TS_OBJ_MEDIA = 0xA2,
  TS_OBJ_PROC_SIGNAL = 0xA3,
  TS_OBJ_HISTOGRAM = 0xA4,
  TS_OBJ_FSWATCHER = 0xA5,
  // The loop's one `inotify` descriptor, which `fs.watch` shares. Persistent,
  // like the reaper's tag.
  TS_OBJ_FSWATCH_HUB = 0xA6,
  TS_OBJ_STREAM_WRAP = 0xA7,
  TS_OBJ_HTTP_PARSER = 0xA8,
  TS_OBJ_HTTP2_SESSION = 0xA9,
  TS_OBJ_QUIC_ENDPOINT = 0xAA,
  TS_OBJ_QUIC_SESSION = 0xAB,
  TS_OBJ_EXTERNAL = 0xAC,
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
// The allocator's size classes, which a caller that frees by a different
// measure than it allocated by has to round the same way.
#define TS_GRAIN 8
#define TS_ROUND(n) (((n) + (size_t)(TS_GRAIN - 1)) & ~(size_t)(TS_GRAIN - 1))
typedef struct TsHeader {
  int32_t rc;
  int32_t kind;
} TsHeader;

static_assert(sizeof(TsHeader) == TS_HDR, "the header must fill the eight bytes before a payload");
static_assert(alignof(TsHeader) <= TS_HDR, "a payload eight bytes past a block must leave the header aligned");

// The first two fields of every value the runtime lays out itself, in the
// order every one of them declares. A compiler-laid-out value puts the same
// pair in the eight bytes *before* its pointer instead, which is what
// `ts_header` is for; this is how something holding one of ours without
// knowing which asks what it is. The poller's tags are the case that needs it:
// a socket and an HTTP connection are both counted objects it holds, and only
// the kind says which release to run.
typedef struct TsCounted {
  int32_t rc;
  int32_t kind;
} TsCounted;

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

// The width of an element the compiler laid out, which is a pointer for
// everything but a number and a boolean. The runtime builds an array of its
// own where a snapshot or a split answers one, and it has to build it at the
// stride the compiled code will read it at: eight bytes for a pointer was
// right on every target this ran on until wasm32, and it was never right for
// a boolean, whose element is a byte.
#define TS_PTR ((int64_t)sizeof(void *))

// Whether this build carries the units a socket, a stream handle, a child
// process or a postgres connection lives in. WASI preview 1 has none of them,
// so a build for it leaves those units out (`WASIP1_ABSENT` in the compiler
// lists them), and what the loop routes to them is behind this. Preview 2
// has `wasi:sockets`, so a build for it carries every one of them.
#if defined(__wasip1__)
#define TS_HAS_SOCKETS 0
#else
#define TS_HAS_SOCKETS 1
#endif
// And whether it carries `child.c`, which needs a `fork` no WASI has.
#if defined(__wasi__)
#define TS_HAS_CHILD 0
#else
#define TS_HAS_CHILD 1
#endif

// A pointer as the word a map's value slot holds, and back. The slot is
// sixty-four bits whatever a pointer is, so a pointer written as itself
// leaves the high half as it was; written as a word it does not.
static inline uint64_t tsi_ptr_word(const void *p) { return (uint64_t)(uintptr_t)p; }
static inline void *tsi_word_ptr(uint64_t w) { return (void *)(uintptr_t)w; }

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
#define TS_INF ((double)INFINITY)

// Which of a TsString's pointer fields are live. A view borrows another
// string's buffer instead of copying it, which is what makes split() cheap,
// and it has to keep that string alive: `left` is unused for a view, so the
// owner goes there rather than costing another word.
//
// `OWNED` is a flat string whose bytes came from `malloc` rather than from the
// bump allocator, which is what lets a pool thread fill a buffer the string
// then adopts. Without it a file read has to copy its bytes a second time on
// the loop thread, because that is the only thread the bump allocator is safe
// on. Everything else treats it exactly as `FLAT`; only the release differs.
//
// `INLINE` is a flat string whose bytes sit in the same block as the header,
// which is what a number's spelling gets: two allocations per string is two
// free-list pops and two pushes at the drop, and that costs more than the
// digits do. The block is one fixed size so the drop can return it without
// knowing how many of the bytes were used, and so the formatter can write
// straight into it rather than into a buffer it then copies out of.
//
// `BUILD` is a flat string whose buffer has room past its length, which is
// what `acc = acc + x` in a loop leaves behind. Its capacity lives in the
// eight bytes before the buffer, the same shape the object header uses, so
// nothing else grows a field to carry it.
enum {
  TS_STR_FLAT = 0,
  TS_STR_VIEW = 1,
  TS_STR_ROPE = 2,
  TS_STR_OWNED = 3,
  TS_STR_INLINE = 4,
  TS_STR_BUILD = 5
};

// Enough for the longest thing `tsi_num_to_buf` writes, which is a number just
// under one in millionths: `0.` and six zeros and seventeen digits, with a
// sign and a terminator.
#define TS_NUM_BUF 32

typedef struct TsString {
  int32_t rc;
  int32_t kind;  // one of TS_STR_FLAT .. TS_STR_INLINE
  int64_t len;  // bytes
  const char *data;
  struct TsString *left;   // ROPE: left child.  VIEW: the string owning `data`.
  struct TsString *right;  // ROPE: right child.
  // JavaScript indexes strings by UTF-16 code unit, not by byte. For ASCII
  // the two coincide and `u16len == len`, which is the fast path every
  // indexing operation checks first.
  int64_t u16len;
  // The hash of the bytes, or zero for one that has not been asked for.
  //
  // A key looked up in a table is hashed every time it is looked up, and the
  // same six keys in a loop were hashed six times a turn: the cost of a record
  // lookup grew with the length of its keys, where an engine that interns its
  // strings pays it once. A literal carries the answer from the compiler and
  // never computes one; anything built at run time fills it the first time it
  // is asked, which is why a literal may be read-only and this still works.
  //
  // Zero means "not known": `hash_bytes` never answers zero.
  int32_t hash;
  // `TS_STR_OBJECT` where `new String(v)` made this, and zero otherwise.
  int32_t pad_;
} TsString;

#define TS_STR_OBJECT 1

// What an optional number holds when there is no number.
//
// `number | undefined` is a double, not a pointer to one: a double has no spare
// value but it has spare NaNs, and every NaN is one value to a program. These
// two payloads are ones no arithmetic produces. `crates/ferrits/src/ty.rs` names the same two,
// and `runtime/tests/hash_test.c` is not what checks that; a helper answering
// one of these has to say so in `crates/ferrits/src/rt/`, where the return type is `double`.
#define TS_OPT_NUM_UNDEF 0x7FF8000000000011ull
#define TS_OPT_NUM_NULL 0x7FF8000000000012ull
// What `ts_map_slot_read_number` answers for a slot holding neither a number
// nor an absence: the next spare NaN, which `crates/ferrits/src/ty.rs` names too.
#define TS_MAP_NOT_A_NUMBER 0x7FF8000000000013ull

static inline double tsi_opt_num_absent(void) {
  double d;
  uint64_t bits = TS_OPT_NUM_UNDEF;
  memcpy(&d, &bits, sizeof d);
  return d;
}

// The other one, for a member whose absence node spells `null` rather than
// `undefined`, and a program can tell the two apart. A `ChildProcess`'s
// `exitCode` is null until it has exited and null for one a signal took.
static inline double tsi_opt_num_null(void) {
  double d;
  uint64_t bits = TS_OPT_NUM_NULL;
  memcpy(&d, &bits, sizeof d);
  return d;
}

// Little-endian reads, so a hash computed here and one the compiler computed
// for the same bytes are the same number on any host. On a little-endian
// machine both fold to nothing.
static inline uint64_t tsi_le64(uint64_t v) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
  return __builtin_bswap64(v);
#else
  return v;
#endif
}

static inline uint32_t tsi_le32(uint32_t v) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
  return __builtin_bswap32(v);
#else
  return v;
#endif
}

// A short copy, without a call.
//
// A property name is four to eight bytes, a word in a line is five, and
// `memcpy` of a length the compiler cannot see is a call into the C library
// that costs more than the bytes it moves. It was a fifth of the JSON
// benchmark and a quarter of the concatenation one. Two overlapping loads and
// stores cover everything up to sixteen, which is what both fast paths copy.
//
// The overlap is what makes it branchless for the common width, and it is why
// the caller has to have room for all `n` bytes: the last eight are written
// from `o + n - 8` whatever `n` is.
static inline char *tsi_copy_small(char *o, const char *p, size_t n) {
  if (n >= 8) {
    if (n > 16) {
      memcpy(o, p, n);
      return o + n;
    }
    uint64_t a, b;
    memcpy(&a, p, 8);
    memcpy(&b, p + n - 8, 8);
    memcpy(o, &a, 8);
    memcpy(o + n - 8, &b, 8);
    return o + n;
  }
  if (n >= 4) {
    uint32_t a, b;
    memcpy(&a, p, 4);
    memcpy(&b, p + n - 4, 4);
    memcpy(o, &a, 4);
    memcpy(o + n - 4, &b, 4);
    return o + n;
  }
  if (n >= 1) {
    o[0] = p[0];
    o[n >> 1] = p[n >> 1];
    o[n - 1] = p[n - 1];
  }
  return o + n;
}

// A high surrogate's three WTF-8 bytes, and a low one's. A string holds an
// unpaired surrogate this way, and two that meet have to be written as the
// one four-byte code point they are: a JavaScript string is code units, so
// `"\ud83d" + "\ude00"` is `"\u{1F600}"`, and two spellings of one string
// would compare, hash and print as two.
static inline int tsi_wtf8_high(const char *p) {
  return (unsigned char)p[0] == 0xED && ((unsigned char)p[1] & 0xF0) == 0xA0;
}

static inline int tsi_wtf8_low(const char *p) {
  return (unsigned char)p[0] == 0xED && ((unsigned char)p[1] & 0xF0) == 0xB0;
}

// The code point a high surrogate's bytes at `hi` and a low one's at `lo`
// make, as the four bytes written at `o`.
static inline char *tsi_wtf8_pair(char *o, const char *hi, const char *lo) {
  const uint32_t h = (uint32_t)((unsigned char)hi[1] & 0x0F) << 6 | ((unsigned char)hi[2] & 0x3F);
  const uint32_t l = (uint32_t)((unsigned char)lo[1] & 0x0F) << 6 | ((unsigned char)lo[2] & 0x3F);
  const uint32_t cp = 0x10000 + (h << 10) + l;
  o[0] = (char)(0xF0 | (cp >> 18));
  o[1] = (char)(0x80 | ((cp >> 12) & 0x3F));
  o[2] = (char)(0x80 | ((cp >> 6) & 0x3F));
  o[3] = (char)(0x80 | (cp & 0x3F));
  return o + 4;
}

// `n` bytes of `p` appended at `o` to what has been written since `start`,
// a high surrogate ending what is there and a low one beginning `p` written
// as their pair. Answers the new end, which is then two bytes short of
// `o + n`.
static inline char *tsi_wtf8_put(char *start, char *o, const char *p, size_t n) {
  if (n >= 3 && o - start >= 3 && tsi_wtf8_low(p) && tsi_wtf8_high(o - 3)) {
    o = tsi_wtf8_pair(o - 3, o - 3, p);
    p += 3;
    n -= 3;
  }
  return tsi_copy_small(o, p, n);
}

// The bytes that have to be escaped, which is the path a string with any in it
// takes and no other. It is out of line and unhurried on purpose: a document
// where this runs often is a document of escapes.

static inline int utf8_adv(unsigned char c) {
  return c < 0x80 ? 1 : (c < 0xE0 ? 2 : (c < 0xF0 ? 3 : 4));
}

// Almost every string is ASCII, where the UTF-16 length is the byte length, so
// the loop that matters is the one that proves that eight bytes at a time. A
// byte with its top bit clear is one code unit and nothing else, so a word with
// none set is eight of them and needs no decoding at all.
//
// It re-enters the wide loop after each non-ASCII code point rather than giving
// up on the rest of the string: a megabyte of English with one accent in it
// would otherwise be scanned a byte at a time from the accent onwards.
static inline int64_t u16_len_of(const char *d, int64_t n) {
  int64_t u = 0;
  int64_t i = 0;
  while (i < n) {
    // Four words with one test. Measured against one word at a time on eight
    // megabytes of ASCII: 400 GB/s against 190, which takes the scan out of
    // the cost of reading a file entirely.
    while (n - i >= 32) {
      uint64_t a, b, c, e;
      memcpy(&a, d + i, 8);
      memcpy(&b, d + i + 8, 8);
      memcpy(&c, d + i + 16, 8);
      memcpy(&e, d + i + 24, 8);
      if ((a | b | c | e) & 0x8080808080808080ULL) break;
      i += 32;
      u += 32;
    }
    while (n - i >= 8) {
      uint64_t w;
      memcpy(&w, d + i, 8);
      if (w & 0x8080808080808080ULL) break;
      i += 8;
      u += 8;
    }
    if (i >= n) break;
    unsigned char c = (unsigned char)d[i];
    if (c < 0x80) {
      i++;
      u++;
      continue;
    }
    int adv = utf8_adv(c);
    // A code point outside the basic plane is two UTF-16 code units, which is
    // the whole reason this is not `strlen`.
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
// What one element of a payload is, for the one reader that cannot know it
// statically: an `unknown` holding an array or a record. The tag on such a
// value says only that it is an array, so the array itself has to say what its
// slots mean before one can be read out as an `unknown` or written back into.
//
// `crates/ferrits/src/rt/mod.rs::any_kind` is the other half and `abi-check` holds the two
// together. Zero is what a payload nobody described answers, and the compiler
// refuses to widen such a container into an `unknown` rather than letting a
// read of one guess.
enum {
  TSI_ANY_NONE = 0,
  // The slots are already `unknown`s: what `JSON.parse` builds, and the case
  // where reading one back is the load it always was.
  TSI_ANY_UNKNOWN,
  TSI_ANY_STR,
  TSI_ANY_F64,
  TSI_ANY_INT,
  TSI_ANY_BOOL,
  TSI_ANY_ARR,
  TSI_ANY_REC,
  TSI_ANY_OPT_NUM,
  // The slots are pointers to objects of one type the compiler laid out, and
  // `desc` beside this word is the id a described box of that type carries.
  TSI_ANY_DESC,
};

typedef struct TsElemOps {
  void (*dup)(void *);
  void (*drop)(void *);
  // One of `TSI_ANY_*`. Not a function pointer pair, because the six answers
  // are the same in every program and a switch here folds where a call could
  // not.
  int32_t any;
  // Where an element's count lives, for the cycle collector: `TS_CHILD_NONE`
  // where the walk cannot follow one at all, `TS_CHILD_OBJECT` where the
  // element is a value the compiler laid out and its count sits in the eight
  // bytes before the pointer, and `TS_CHILD_HEAD` where the element is one the
  // runtime laid out and its count is the first field.
  int32_t child;
  // Zero where the element is not a sum, and `ty::sum_kinds`'s table where it
  // is: one nibble per tag saying how two values under it are compared, and
  // `TSI_SUM_TAGGED` above them so a sum whose every member compares by its
  // word is still told from a type that is not one. A map keyed by a sum reads
  // it, because two widenings of one number are two cells and comparing their
  // addresses loses the key.
  int64_t sum;
  // The id a described box carries for this type, or -1 for a type that never
  // goes in one. What reads it is `ts_current_exc_unknown`: an exception
  // travels as a value and its operations and carries no tag, so the tag is
  // built where it is caught and the box needs the id only the emitter knows.
  int64_t desc;
} TsElemOps;

// How wide an element counted by these operations is. `NULL` is a bare
// number, which is how a runtime-built array of doubles says so.
static inline int64_t tsi_elem_width(const TsElemOps *ops) {
  if (!ops) return 8;
  switch (ops->any) {
    case TSI_ANY_F64:
    case TSI_ANY_INT:
    case TSI_ANY_OPT_NUM: return 8;
    case TSI_ANY_BOOL: return 1;
    default: return TS_PTR;
  }
}

// How two values held under one tag are compared. `ty::sum_kinds` writes the
// table and this reads it; the two halves are the same list in the same order.
enum {
  TSI_SUM_WORD = 0,   // the value is its own word: `null`, a boolean, an object
  TSI_SUM_STR = 1,    // a string, by its bytes
  TSI_SUM_NUM = 2,    // a cell holding a double
  TSI_SUM_DESC = 3,   // a described box, by the value it holds
  TSI_SUM_BIGINT = 4,  // a bigint, by its digits
  TSI_SUM_FN = 5,
  TSI_SUM_IFACE = 6
};
void *tsi_desc_identity(void *, int64_t);
int32_t tsi_desc_assignable(int64_t, int64_t);
#define TSI_SUM_TAGGED ((int64_t)1 << 32)
#define TSI_SUM_KIND(slots, tag) ((int)(((slots) >> (4 * (tag))) & 15))

#define TS_CHILD_NONE 0
#define TS_CHILD_OBJECT 1
#define TS_CHILD_HEAD 2
// Low two bits identify a tagged pointer; two bits per tag follow.
#define TS_CHILD_TAGGED 3

// The collector's work list, which a traversal adds each traced child to.
//
// A list rather than a visitor called per child: every edge of the walk was a
// call through a pointer, a thread-local lookup on Darwin and a stack frame,
// and a ring of two million nodes recursed off the end of the stack.
typedef struct TsTrace {
  TsCounted **data;
  size_t len, cap;
} TsTrace;

// What every traversal hands a child to. Null is no child, so a traversal
// need not test for it first.
void tsi_trace_push(TsTrace *t, TsCounted *c);

// One traced pointer field of a compiler-owned layout, in bytes from the
// object payload (past `TS_HDR`). `child` is `TS_CHILD_*`.
typedef struct TsTraceField {
  uint32_t offset;
  uint32_t child;
} TsTraceField;

// One layout the cycle collector can walk, written by the emitter.
//
// `trace` adds every traced child to the list for special runtime-shaped
// layouts (closures); ordinary layouts leave `trace` null and describe their
// traced pointer fields in `fields[0..field_count]`. `release` lets go of the
// children tracing did *not* hand over and gives the block back, which is the
// ordinary finaliser minus the part the trial decrement already accounted for.
// A `TsTraceEntry.flags` bit set by the emitter when a layout's followed fields
// are provably never mutated after construction (and `this` never escapes a
// constructor before all writes complete). An instance of such a layout whose
// `TS_TRACED` bit is still clear has no cyclic descendants now and can never
// acquire any later.
#define TS_TRACE_IMMUTABLE 1u

typedef struct TsTraceEntry {
  void (*trace)(TsCounted *h, TsTrace *t);
  void (*release)(TsCounted *h);
  // The block, for the one case that has to give it back without running
  // `release`: a value whose own count reached zero while it was waiting in
  // the buffer has had its children released already.
  int64_t size;
  const TsTraceField *fields;
  uint32_t field_count;
  uint32_t flags;
} TsTraceEntry;

extern const TsTraceEntry tsi_trace_table[];
extern const int32_t tsi_trace_count;

// The count of a child, or null where the walk cannot follow it.
static inline TsCounted *tsi_child_of(void *p, int32_t child) {
  if (!p || child == TS_CHILD_NONE) return NULL;
  if ((child & 3) == TS_CHILD_TAGGED) {
    uintptr_t word = (uintptr_t)p;
    child = (child >> (2 + 2 * (word & 7))) & 3;
    p = (void *)(word & ~(uintptr_t)7);
    if (!p || child == TS_CHILD_NONE) return NULL;
  }
  // Assumed aligned for the reason `ts_header` assumes it: a payload is eight
  // bytes past a block the allocator aligned, so the pair in front of it is
  // aligned too, and the cast is what the warning cannot see that about.
  return child == TS_CHILD_OBJECT
             ? (TsCounted *)__builtin_assume_aligned((char *)p - TS_HDR, TS_HDR)
             : (TsCounted *)p;
}

void tsi_cycle_candidate(TsCounted *h);
void tsi_cycle_free(TsCounted *h);
int32_t tsi_traceable(TsCounted *h);
// Whether the collection running now doomed this value: `runtime/cycle.c`.
int32_t tsi_doomed(TsCounted *h);
void tsi_collect_cycles(void);
void tsi_cycle_finish(void);

struct TsMap;
// Read-only / COW shape-view operations table emitted as rodata by `emit.rs`.
// A `TsMap` with `TS_MAP_VF_VIEW` holds an owned tagged `unknown` (`TSI_UNK_DESC`)
// in `proto` and a pointer to this table in `view_ops`; reads dispatch directly
// to `src` without allocating or copying fields, and the first mutation or
// enumeration materializes `src`'s own fields into the `TsMap`.
typedef struct TsMapViewOps {
  void *(*get_str)(void *src, TsString *key);       // owned unknown (NULL = undefined if absent)
  int32_t (*has_own_str)(void *src, TsString *key); // 1 if Object.hasOwn(src, key), else 0
  int32_t (*has_in_str)(void *src, TsString *key);  // 1 if key in src (own + proto), else 0
  void *(*get_sym)(void *src, void *sym);           // owned unknown (NULL if absent)
  int32_t (*has_sym)(void *src, void *sym);         // 1 if sym in src, else 0
  void (*materialize)(struct TsMap *dst, void *src); // spreads src's own fields into dst
} TsMapViewOps;
#define TS_MAP_VF_PROTO_CACHED 4u
void tsi_fn_proto_bump_epoch(void);
void tsi_map_mark_proto_cached(void *m);
extern _Thread_local void *tsi_last_prop_rest_map;
struct TsMap *ts_map_new_proto(void *proto, void *get_cb, void *has_cb);
struct TsMap *ts_map_new_view(void *src, const void *ops);
void *ts_map_get_str_unknown(struct TsMap *m, TsString *key);
void *ts_map_get_str_unknown_own(struct TsMap *m, TsString *key);
int64_t ts_map_can_match_keys(struct TsMap *m, int64_t min_keys);
void *ts_map_view_source(struct TsMap *m);
int32_t ts_record_match_inline(struct TsMap *m, const void *keys, int64_t nkeys, void *slots_out);
void *ts_map_inline_get(struct TsMap *m, int64_t slot);
struct TsGen;
void *ts_gen_step_try_reuse(struct TsGen *g);
void ts_gen_step_cache_set(struct TsGen *g, void *step, const TsElemOps *ops);
uint64_t ts_gen_take_value(struct TsGen *g);

// A typed array's element width, as the compiler's `ty::Prim` numbers it.
//
// Written out on both sides rather than derived from an order, so that
// inserting a width in one cannot silently renumber the other. `Prim::tag` in
// `crates/ferrits/src/ty.rs` is the half that has to agree, and
// `tests/conformance/typed_widths.ts` is what fails if the two drift: a
// store reads the width from the type and `fill` reads it from here, so a
// wrong tag makes those two disagree at one width and nowhere else.
//
// `elem_size` cannot stand in for this. It tells `Int8Array` from `Int16Array`
// and not from `Uint8Array`, and `Float32Array` from neither of the other two
// four-byte widths.
typedef enum TsPrim {
  TS_P_I8 = 0,
  TS_P_U8 = 1,
  TS_P_U8C = 2,
  TS_P_I16 = 3,
  TS_P_U16 = 4,
  TS_P_I32 = 5,
  TS_P_U32 = 6,
  TS_P_F32 = 7,
  TS_P_F64 = 8,
  TS_P_I64 = 9,
  TS_P_U64 = 10,
  // Node's `Buffer`, which is a byte in every way a payload cares about and a
  // surface of its own to the type checker.
  TS_P_U8B = 11,
  // Binary16, whose two bytes no scalar type in the language is as narrow as:
  // a load widens and a store rounds, both to nearest even.
  TS_P_F16 = 12,
} TsPrim;

// One element either way, as the `number` an index would have answered.
// `bytes.c` has both; `parallel.c` needs them because a parallel sort lifts
// every width to a double for the same reason the sequential one does.
double tsi_prim_load(const char *at, TsPrim p);
void tsi_prim_store(char *at, TsPrim p, double v);
// The order a typed array's `sort` puts its elements in, which is numeric
// rather than the string order an ordinary array's uses. NaN sorts last and
// -0 before +0, neither of which falls out of `<`.
//
// Two spellings of one order. The comparator is what `qsort` needs; the inline
// pair below is what a sort written out uses, and a sort of doubles spends
// most of its time in the indirect call the first one costs.
static inline int tsi_num_order(double a, double b) {
  if (a != a) return b != b ? 0 : 1;
  if (b != b) return -1;
  if (a < b) return -1;
  if (a > b) return 1;
  // Equal under `<` and `>`, so the only pair left that is not the same value
  // is the two zeroes. `signbit` is what tells them apart, `-0.0 == 0.0`
  // being true.
  int sa = signbit(a) != 0, sb = signbit(b) != 0;
  if (sa != sb) return sa ? -1 : 1;
  return 0;
}
int tsi_cmp_num(const void *x, const void *y);

// `a[0..n)` sorted with `tmp[0..n)` as scratch, the answer left in `a`.
//
// Bottom-up merge with runs of thirty-two built by insertion, and the
// comparison inlined at every step. Stable, which costs nothing here and is
// what `par_sort` wants of its leaves.
void tsi_sort_f64(double *a, double *tmp, int64_t n);
// How two elements are ordered, where the caller has an order of its own: a
// comparator the program wrote, or one that reads two elements out of an array
// and calls one.
typedef int (*TsOrder)(void *ctx, double a, double b);
void tsi_sort_f64_by(double *a, double *tmp, int64_t n, TsOrder ord, void *ctx);

// One binary16 either way, which is the pair every width above gets from a
// cast and this one cannot: `_Float16` is a C23 type the compiler may not
// have, and `Math.f16round` already carries the fallback for the same reason.
// Whether `_Float16` is a type whose conversions the target rounds
// correctly. The wasm32 backend has the type and, with the half-precision
// proposal off, a conversion that rounds to a float on the way, so
// `Math.f16round(0.1)` came back as `0.1f`; the bit arithmetic below is
// exact, so that target takes it.
#if defined(__FLT16_MAX__) && !defined(__STDC_NO_FLOAT16__) && !defined(__wasm__)
#define TS_HAS_FLOAT16 1
#else
#define TS_HAS_FLOAT16 0
#endif

static inline double tsi_f16_load(uint16_t bits) {
#if TS_HAS_FLOAT16
  _Float16 h;
  memcpy(&h, &bits, sizeof h);
  return (double)h;
#else
  // Widening is exact, so this is bit arithmetic rather than rounding: the
  // exponent is rebiased and the mantissa moved up, with the subnormals
  // normalised by counting their leading zeros.
  uint32_t sign = (uint32_t)(bits & 0x8000u) << 16;
  uint32_t exp = (bits >> 10) & 0x1Fu;
  uint32_t man = bits & 0x3FFu;
  uint32_t out;
  if (exp == 0) {
    if (man == 0) {
      out = sign;
    } else {
      int shift = 0;
      while ((man & 0x400u) == 0) {
        man <<= 1;
        shift++;
      }
      man &= 0x3FFu;
      out = sign | ((uint32_t)(127 - 15 - shift + 1) << 23) | (man << 13);
    }
  } else if (exp == 0x1Fu) {
    out = sign | 0x7F800000u | (man << 13);
  } else {
    out = sign | ((exp + 127 - 15) << 23) | (man << 13);
  }
  float f;
  memcpy(&f, &out, sizeof f);
  return (double)f;
#endif
}

double ts_math_f16round(double x);

static inline uint16_t tsi_f16_store(double v) {
#if TS_HAS_FLOAT16
  _Float16 h = (_Float16)v;
  uint16_t bits;
  memcpy(&bits, &h, sizeof bits);
  return bits;
#else
  // `ts_math_f16round` is the rounding, so what is left here is the bits of a
  // value already exactly representable as a half.
  double r = ts_math_f16round(v);
  float f = (float)r;
  uint32_t u;
  memcpy(&u, &f, sizeof u);
  uint16_t sign = (uint16_t)((u >> 16) & 0x8000u);
  int exp = (int)((u >> 23) & 0xFFu) - 127;
  uint32_t man = u & 0x7FFFFFu;
  if (((u >> 23) & 0xFFu) == 0xFFu) {
    return (uint16_t)(sign | 0x7C00u | (uint16_t)(man ? 0x200u : 0u));
  }
  if (exp > 15) return (uint16_t)(sign | 0x7C00u);
  if (exp < -14) {
    if (exp < -25) return sign;
    uint32_t sub = (man | 0x800000u) >> (uint32_t)(-exp - 14 + 13);
    return (uint16_t)(sign | (uint16_t)sub);
  }
  return (uint16_t)(sign | (uint16_t)((exp + 15) << 10) | (uint16_t)(man >> 13));
#endif
}

// A view's record of what it is a view of, which only a view allocates.
//
// It is not three fields on `TsArray` because most arrays are not views and
// the header is malloc'd per array: one pointer keeps it at 56 bytes, which is
// the same allocator bin the 48 it used to be lands in, and three fields would
// push it into the next one.
typedef struct TsView TsView;

// `ToInt64`, which the hardware conversion is not: a double outside an
// `i64`'s range is poison under `fptosi` and defined in JavaScript. Every
// store into an integer width goes through it, whether the width came from a
// typed array's type or from a `DataView` accessor's name.
int64_t ts_f64_wrap_i64(double x);

typedef struct TsArray {
  int32_t rc;
  int32_t kind;
  int64_t len;
  int64_t cap;
  int64_t elem_size;
  char *data;
  const TsElemOps *eops;
  // NULL for every array that owns `data`, which is every array that is not a
  // view over an `ArrayBuffer`. What it decides is the release: a view gives
  // its owner back and frees nothing, because the bytes belong to the buffer
  // and to every other view of it.
  TsView *owner;
} TsArray;

TsArray *ts_array_unbox_f64(TsArray *src, const TsElemOps *num_ops);

typedef struct TsArrayView {
  TsArray base;
  TsArray *backing;
  void *(*read_ptr)(TsArray *backing, int64_t index);
  void (*write_ptr)(TsArray *backing, int64_t index, void *val);
} TsArrayView;

// A closure carries the release for the environment it captured, because the
// function type says nothing about what a lambda closed over. NULL means the
// environment belongs to someone else, which is how `new Promise` hands its
// `resolve` the promise itself.
typedef struct {
  void *code;
  void *env;
  void (*edrop)(void *);
  // Non-owning canonical identity for calling-convention adapters. The
  // environment retains the original closure. NULL means this closure itself.
  void *identity;
  // Lazy property and prototype storage, shared through canonical identity.
  void *properties;
  // -1 has no default prototype; -2 is a generator without an own constructor.
  int32_t prototype_desc;
  // Inline descriptor id for this closure's signature, or -1 if unset.
  int32_t sig_desc;
} TsClosureRef;

void *ts_closure_identity(void *p);
int32_t ts_is_js_object(void *v);
void ts_method_this_set(void *callee, void *recv);
void *ts_method_this_take(void *callee);
void *ts_prop_get_this(void);
void ts_method_this_clear(void);
void tsi_method_this_clear(void);
int32_t ts_class_is(void *value, void *entry);
void *ts_class_base(void *value);
void *ts_class_find_home(void *value, void *entry);
typedef void *(*TsStaticPropGet)(void *home, void *recv, TsString *name);
typedef int64_t (*TsStaticPropHas)(void *home, TsString *name);
void ts_function_set_statics(void *value, TsStaticPropGet get, TsStaticPropHas has);
void tsi_function_properties_finish(void);
// State a runtime file keeps per thread and allocates on first use, let go of
// when a worker's thread ends. A file registers its finisher from that first
// use, so a program that never reaches the file carries none of it.
void tsi_thread_finisher(void (*fn)(void));
void tsi_thread_finish(void);
void ts_check_initialized(void *value, TsString *message);
extern const TsElemOps ts_elem_closure;

int64_t ts_array_key_index(TsString *s);
int64_t ts_array_num_index(double v);
[[noreturn]] void ts_array_key_property(TsString *key);
[[noreturn]] void ts_oob(int64_t index, int64_t len);
// Bytes from the operating system's generator, through whichever name the
// platform has for it. `core.c` says why it is not in `crypto.c`.
void tsi_random_bytes(void *p, size_t n);

// The parking lot behind `Atomics.wait` and `notify`, over a host address:
// what a wasm module's `memory.atomic.wait32` and `notify` are too. `wait`
// answers 0 woken, 1 not equal and 2 timed out, a timeout below zero being
// forever.
int32_t tsi_atomic_wait_at(void *p, int64_t expected, int32_t bits, int64_t timeout_ns);
int64_t tsi_atomic_notify_at(void *p, int64_t count);

[[noreturn]] static inline void trap(const char *msg) {
  fprintf(stderr, "ferrits: %s\n", msg);
  exit(1);
}

// What each allocation was for. Knowing that a workload is 90% string
// headers and 10% array payload decides which one is worth fixing first.
enum TsAllocKind {
  TS_K_OBJECT, TS_K_STR_HDR, TS_K_STR_DATA, TS_K_ARRAY_HDR, TS_K_ARRAY_DATA,
  TS_K_MAP, TS_K_TASK, TS_K_MISC, TS_K__N
};

// What the counting costs at run time, by the entry point a program reaches:
// each call is a dup or a drop, and the two outcomes worth separating from a
// plain count change are a call that did nothing (null, or a persistent
// value) and a drop that freed. The collector's work is counted beside it.
enum TsRcStatKind { TS_RCS_OBJ, TS_RCS_STR, TS_RCS_ARR, TS_RCS_MAP, TS_RCS_PROMISE, TS_RCS__N };
enum TsRcStatOp { TS_RCS_DUP, TS_RCS_DROP, TS_RCS_INERT, TS_RCS_FREED, TS_RCS__OPS };
enum TsCycStat { TS_CYS_BUFFERED, TS_CYS_COLLECTIONS, TS_CYS_TRACED, TS_CYS_FOUND, TS_CYS__N };

#ifdef TS_STATS
void tsi_stat_req_k(size_t n, enum TsAllocKind k);
void tsi_stat_reserve(size_t n);
void tsi_stat_release(size_t n);
void tsi_stat_rc(enum TsRcStatKind k, enum TsRcStatOp op);
void tsi_stat_cycle(enum TsCycStat what, size_t n);
#else
#define tsi_stat_req_k(n, k) ((void)0)
#define tsi_stat_reserve(n)  ((void)0)
#define tsi_stat_release(n)  ((void)0)
#define tsi_stat_rc(k, op)   ((void)0)
#define tsi_stat_cycle(w, n) ((void)0)
#endif
uint64_t ts_stats_live(void);

#ifdef TS_RC_CHECK
#define TS_POISON 0xDD
// Every counted type checks its own count, so this is reached from four units
// and inlines into each rather than becoming a symbol every binary carries.
[[noreturn]] static inline void rc_fail(const char *what, const void *p) {
  fprintf(stderr, "ferrits: reference counting bug: %s (%p)\n", what, p);
  abort();
}
#endif

void *tsi_xalloc_k(size_t n, enum TsAllocKind k);
// The same, with the bytes left as they came: for a caller that writes every
// byte it will read, which a hash table's inline entries are.
void *tsi_xalloc_uninit_k(size_t n, enum TsAllocKind k);
#define xalloc(n) tsi_xalloc_k((n), TS_K_MISC)
void *tsi_bump_k_at(size_t n, enum TsAllocKind k, const char *file, int line);
// The allocation site travels with the block under `--rc-check`, so a free by
// the wrong measure names the line that decided the size rather than only the
// line that got it wrong.
#define tsi_bump_k(n, k) tsi_bump_k_at((n), (k), __FILE__, __LINE__)
#define bump(n) tsi_bump_k((n), TS_K_MISC)
void tsi_bump_free(void *p, size_t n);
void *tsi_bump_grow(void *p, size_t old_n, size_t new_n, enum TsAllocKind k);

// A thread that is ending hands its chunk and its free lists back, and one
// starting takes them.
//
// The arena is per thread and a chunk can never be unmapped: a block moved
// across a port is freed by the thread that received it, and a block this
// thread allocated may still be alive somewhere else. So what a worker's
// arena can be is reused, not returned, and this bounds the two megabytes a
// worker costs at the peak number of threads alive at once rather than at the
// number ever started.
void tsi_arena_retire(void);
void tsi_arena_adopt(void);
// Called before a thread this program runs is started: from then each
// thread allocates from an arena of its own (`core.c`).
void tsi_threads_will_start(void);

// State one per thread that the hot paths read: a plain global for the main
// thread, and a `_Thread_local` for every other. On Darwin each access to a
// `_Thread_local` is a call through its descriptor, which the release of a
// string and every turn of the loop made; until a second thread starts, the
// main thread is the only one and asks nothing.
extern int tsi_threads_started;
int tsi_on_main_slow(void);
// The thread-local half is out of line: an address in a select is computed
// on both arms, and `str_free` called four descriptors in its prologue to
// throw three of their answers away. The declaration after the body is what
// the semicolon at the use closes.
#define TSI_PER_THREAD(type, name, ...) \
  static type name##_main = __VA_ARGS__; \
  static _Thread_local type name##_tls = __VA_ARGS__; \
  __attribute__((noinline, cold)) static type *name##_threaded(void) { \
    return tsi_on_main_slow() ? &name##_main : &name##_tls; \
  } \
  static type *name##_threaded(void)
#define TSI_HERE(name) \
  (__builtin_expect(!__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED), 1) ? &name##_main \
                                                                                 : name##_threaded())

// A buffer large enough to hold a file. Safe from any thread, unlike every
// other allocator here, because a pool thread fills the buffer a file read
// hands to a string and the loop thread is what releases it. Answers NULL only
// when `malloc` does.
void *tsi_big_alloc(size_t n);
void tsi_big_free(void *p, size_t n);

// The program's `null`, which is a singleton the compiler emits rather than a
// null pointer: `undefined` is the null pointer, so the two are distinguishable
// the way JavaScript needs them to be. A runtime helper answering `T | null`
// has no other way to spell it, and `Headers.get` is the first that has to.
// Handed over at startup, exactly as the `Error` layout is.
extern void *tsi_null;
void ts_set_null(void *singleton);

// How an `unknown` holds its member, which is the encoding `crates/ferrits/src/ty.rs` calls a
// sum: a pointer whose low three bits name one of six shapes. A string, an
// array and a record carry the tag in themselves and allocate nothing; `null`
// is the singleton above, whose low bits are already zero; `true` and `false`
// are two more singletons the emitted module owns; and a `number` keeps an
// eight-byte cell because it needs all sixty-four bits.
//
// The numbers are `ty::sum_slots`'s and not chosen here. It hands tags out by
// what retaining each member costs, so that a retain is two comparisons rather
// than a table, and the answer would move if the member list or
// `rc_before_pointer` did. The emitter passes them at startup exactly as it
// passes the `Error` layout, so there is no second source to drift.
enum {
  TSI_UNK_STR,
  TSI_UNK_NUM,
  TSI_UNK_BOOL,
  TSI_UNK_NULL,
  TSI_UNK_ARR,
  TSI_UNK_REC,
  // The seventh, which `unknown_members` does not list: a value of a type the
  // tag alone cannot name, in a box holding that type's id beside it. The
  // emitter appends it for a program that has one, and passes -1 here for a
  // program that has none, so a program that never boxes still narrows against
  // the six it can reach.
  TSI_UNK_DESC,
  TSI_UNK__N
};
extern uintptr_t tsi_unknown_tag[TSI_UNK__N];
// The same mapping the other way, so reading a value is one load and a switch
// rather than a compare against each of the six in turn.
extern unsigned char tsi_unknown_slot[8];
extern void *tsi_unknown_true;
extern void *tsi_unknown_false;
// The element operations the compiler emitted for an `unknown`, which is what
// an array or a record of them walks its payload through. Nothing here could
// write that pair: releasing one is a switch over the tags above and the
// member's own release, both of which are the emitter's.
extern const TsElemOps *tsi_unknown_ops;
void ts_set_unknown_layout(void *true_v, void *false_v, const int32_t *tags,
                           const TsElemOps *ops);

// A value in a described box, tagged as an `unknown`. The box takes the
// reference the caller was holding, which is the same rule the emitted widening
// keeps.
void *tsi_unknown_desc(void *v, int64_t id);
// Mapping from `TS_OBJ_PLAIN` layout id (bits 8..26 of `TsHeader.kind`) to
// `desc_id` (`-1` when not inlineable, `-2` for inline `TsClosureRef` carrying
// its `sig_desc` in the struct). Non-native classes, unique shapes, and
// matching closures travel directly under `TSI_UNK_DESC` with zero 16-byte
// wrapper allocation.
extern const TsElemOps *const tsi_desc_ops[];
extern const int32_t tsi_desc_count;
extern const int64_t tsi_layout_to_desc[];
extern const int32_t tsi_layout_to_desc_count;
static inline void tsi_desc_unpack(void *bare, int64_t *id, void **held) {
  if (!bare) {
    *id = -1;
    *held = NULL;
    return;
  }
  const TsHeader *h = ts_header(bare);
  if ((h->kind & TS_KIND_MASK) == TS_OBJ_PLAIN) {
    int32_t lid = TS_KIND_TAG(h->kind);
    int64_t d = (lid >= 0 && lid < tsi_layout_to_desc_count) ? tsi_layout_to_desc[lid] : -1;
    *id = d == -2 ? (int64_t)((const TsClosureRef *)bare)->sig_desc : d;
    *held = bare;
    return;
  }
  memcpy(id, bare, sizeof *id);
  memcpy(held, (const char *)bare + 8, sizeof *held);
}
// A number as an `unknown`, `tsi_num_put`'s word, or `undefined` and `null`
// for the two payloads an optional number spells them with.
void *tsi_unknown_num(double v);

// Two tagged values compared by what their slots hold, each with the table
// `ty::sum_kinds` wrote for its own type. Modes are strict equality (0),
// SameValueZero (1), and SameValue (2).
int32_t ts_sum_eq(void *a, void *b, int64_t sa, int64_t sb, int32_t mode);
int32_t ts_num_same_value(double a, double b);
// The hash that agrees with it: two values it calls equal land in one bucket.
uint32_t tsi_sum_hash(void *p, int64_t slots);
// Which described-box id holds a `bigint`, or -1 where no box does. It is the
// one type in a box whose equality is not the address it sits at.
extern int64_t tsi_bigint_desc;
void ts_set_bigint_desc(int64_t id);

// Whether the emitter handed the encoding over.
//
// It does that for a program that reaches a helper carrying `Flag::UNKNOWN`,
// and nothing checks the two halves against each other: a helper that builds
// an `unknown` without the flag would find the tags all zero and the counting
// operations null, which is a document read as six `null`s and a leak rather
// than a crash. So the helpers that build one ask, and a missing flag is a
// message naming itself.
static inline int tsi_unknown_ready(void);

// Whether the container a tagged `unknown` holds is one whose slots are
// `unknown`s. The tag says which of the two shapes it is and nothing about
// what is inside, so every reading of the payload asks this first and a
// container that reached the `unknown` from a typed value stops the program.
void tsi_unknown_array_check(const void *bare);
void tsi_unknown_record_check(const void *bare);
// A described box reaching a walk with no arm for what is inside it, which
// stops by name rather than reading the box as a shape it is not.
_Noreturn void ts_unknown_opaque(void);
void ts_array_require_unknown_slots(void *a);

// A pointer under one of those tags. The block is sixteen-byte aligned and the
// payload eight past one, so the bits are free.
static inline void *tsi_unknown(const void *p, int slot) {
  return (void *)((uintptr_t)p | tsi_unknown_tag[slot]);
}

static inline int tsi_unknown_ready(void) { return tsi_unknown_ops != NULL; }

void *ts_alloc(int64_t size);
void *ts_region_new(void);
void *ts_region_alloc(void *region, int64_t size);
void ts_region_adopt(void *region, void *obj, void (*fin)(void *));
void ts_region_reset(void *region);
void ts_region_free(void *region);
void ts_region_dup(void *region);
// The region a member was bumped out of, read off the block it sits in, and
// bytes of the region's with no header, for a member's payload.
void *tsi_region_of(const void *member);
void *tsi_region_raw(void *region, size_t n);
void *tsi_region_realloc_raw(void *region, void *old, size_t old_cap_bytes, size_t used_bytes, size_t new_bytes);
void *ts_alloc_raw(int64_t size, int32_t kind);
void ts_free(void *p, int64_t size);
void ts_obj_dup(void *p);

// A number under the tag a tagged union holds one at: an `unknown`, or a sum
// with a `number` among its members. An integer the word can carry is the
// word itself, with the top bit set, the value above the tag and the tag
// below; anything else is an eight-byte cell, as every number used to be.
// No pointer to user memory has the top bit set on any 64-bit target this
// runs on, which is what tells the two apart, and a 32-bit word has no bit to
// spare, so there every number keeps its cell. `crates/ferrits/src/emit.rs`
// writes the same encoding inline: `num_word` and `num_of_word`.
// A number whose IEEE-754 f64 representation has zero bottom four mantissa
// bits (`(bits & 0xF) == 0`) travels in the sixty bits between the top mark
// bit and the low three-bit sum tag — covering every integer up to +-2^49,
// every Float32 value, every dyadic fraction like 0.5/0.25/0.125, -0.0,
// +-Infinity, and canonical NaN with zero heap allocation.
#if UINTPTR_MAX > 0xffffffffu
#define TSI_NUM_INLINE 1
#define TSI_NUM_MARK ((uintptr_t)1 << 63)
#else
#define TSI_NUM_INLINE 0
#endif

// Whether a tagged number is a cell, which is what has a count and is freed.
static inline int tsi_num_is_cell(const void *word) {
#if TSI_NUM_INLINE
  return !((uintptr_t)word & TSI_NUM_MARK);
#else
  (void)word;
  return 1;
#endif
}

// The number a tagged word holds, either way.
static inline double tsi_num_get(const void *word) {
  const uintptr_t w = (uintptr_t)word;
#if TSI_NUM_INLINE
  if (w & TSI_NUM_MARK) {
    const uint64_t raw = ((uint64_t)w << 1) & ~UINT64_C(0xF);
    double d;
    memcpy(&d, &raw, sizeof d);
    return d;
  }
#endif
  double d;
  memcpy(&d, (const void *)(w & ~(uintptr_t)7), sizeof d);
  return d;
}

// A number under `tag`: in the word when its bottom four IEEE-754 mantissa
// bits are zero, and otherwise in an eight-byte heap cell.
static inline void *tsi_num_put(double v, uintptr_t tag) {
#if TSI_NUM_INLINE
  uint64_t bits;
  memcpy(&bits, &v, sizeof bits);
  if ((bits & UINT64_C(0xF)) == 0) {
    return (void *)(TSI_NUM_MARK | (uintptr_t)(bits >> 1) | tag);
  }
#endif
  void *cell = ts_alloc_raw(8, TS_OBJ_PLAIN);
  memcpy(cell, &v, sizeof v);
  return (void *)((uintptr_t)cell | tag);
}

// Hand a value to the threads: its own count first, then whatever it holds.
//
// The mark is the count. Sharing is one way and never undone, so a count that
// is already negative says the walk under it is done, which is what makes this
// need no memo where the structured clone beside it does. Two spellings
// because the count lives in two places: before the pointer for a value the
// compiler laid out, and as the first field for one the runtime did.
int32_t ts_share_mark(void *p);
int32_t ts_share_head(void *p);
void ts_share_value(void *p, void (*f)(void *));
int32_t ts_obj_release(void *p);
extern int32_t tsi_dyn_fn_mutated;
extern uint64_t tsi_dyn_fn_prop_epoch;
void ts_obj_mark_traced(void *obj, void *val);
void ts_obj_promote_if_cyclic(void *obj, void *val, int32_t child);

// Whether a `TS_OBJ_PLAIN` layout with `kind` can participate in a collectable
// cycle (now or after future mutation). An already-traced object returns 1.
// An untraced object whose layout is in `tsi_trace_table` returns 0 iff its
// entry carries `TS_TRACE_IMMUTABLE` (provably never mutated after construction
// and never escaping before initialization completes); mutable lazy layouts
// conservatively return 1 because they may later be mutated to close a cycle.
static inline int tsi_plain_may_cycle(uint32_t kind) {
  if (kind & TS_TRACED) return 1;
  const int32_t id = TS_KIND_TAG(kind);
  if (id >= 0 && id < tsi_trace_count) {
    const TsTraceEntry *e = &tsi_trace_table[id];
    if (e->release != NULL || e->trace != NULL) {
      return (e->flags & TS_TRACE_IMMUTABLE) == 0;
    }
  }
  if (__builtin_expect(__atomic_load_n(&tsi_dyn_fn_mutated, __ATOMIC_RELAXED) != 0, 0)
      && (id != 0 || (tsi_trace_count > 0 && tsi_trace_table[0].release != NULL)))
    return 1;
  return 0;
}
void *ts_closure_new(void *code, void *env);

// A witness: a value and the table of its methods bound to it.
//
// A value satisfies a structural type by having its methods, and its own
// layout is not that type's, so a slot of that type holds one of these rather
// than the value. The pair is behind a pointer so every slot stays eight
// bytes, and `data` is the value that crossed in, which is what makes
// `sink === process.stdout` the comparison it looks like.
//
// Slot zero holds the element operations for `data`; slot one returns its canonical
// identity; slot two returns an owned unknown through the receiver adapter.
// A property read or presence test through a prototype, as a witness slot
// and as the C callbacks a function's prototype chain keeps: the receiver,
// the key, and the count a slot call passes, which is one. One signature
// for both callers because a WebAssembly `call_indirect` holds a callee to
// the type it is called at, and the same entry is called both ways.
typedef void *(*TsPropertyGet)(void *, TsString *, int64_t);
typedef int64_t (*TsPropertyHas)(void *, TsString *, int64_t);

// Member entries begin at three (mir::WitnessTable::HEADER_SLOTS).
// The identity operation borrows the receiver and the returned pointer.
typedef struct TsIface {
  void *data;
  void *const *vt;
} TsIface;
void ts_require_property_receiver(void *value);
void *ts_iface_identity(void *w);
void *ts_unknown_identity(void *p);
void *ts_iface_value(void *w);
int32_t ts_iface_is_wrapped(void *w);
int32_t ts_iface_unwrap(void *w, void **out);
void ts_iface_drop(void *p);
void tsi_plain_drop(void *p);
void *tsi_plain_clone(void *p, void *memo);
void tsi_desc_drop(void *p);
void tsi_desc_boxed_drop(void *p);
void tsi_desc_maybe_buffer(void *p);
void *tsi_iface_desc_to_unknown(void *p);
int32_t tsi_iface_desc_is_wrapped(void *p);
int32_t tsi_iface_desc_unwrap(void *p, void **out);
extern const TsElemOps ts_elem_iface;
void ts_closure_drop(void *p);
void ts_box_drop(void *p);

// A table holds `void (*)(void *)`, and the counting functions take their own
// pointer type. Casting between the two is undefined even where every ABI
// passes pointers the same way, and it is what control-flow integrity checks
// for, so each entry gets a shim the optimiser inlines rather than a cast.
#define TS_ELEM_OPS_CHILD(table, type, dup, drop, any, child) \
  static void table##_dup(void *p) { dup((type *)p); }        \
  static void table##_drop(void *p) { drop((type *)p); }      \
  extern const TsElemOps table;                               \
  const TsElemOps table = { table##_dup, table##_drop, any, child, 0, -1 }

#define TS_ELEM_OPS_ANY(table, type, dup, drop, any) \
  TS_ELEM_OPS_CHILD(table, type, dup, drop, any, TS_CHILD_NONE)

#define TS_ELEM_OPS(table, type, dup, drop) \
  TS_ELEM_OPS_ANY(table, type, dup, drop, TSI_ANY_NONE)

#endif
