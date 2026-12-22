// Reference counting, the bump allocator the counts hand blocks back to, and
// the allocation statistics `--stats` reads.
#include "rt.h"
#include "bigint.h"
#include "collections.h"
#include "except.h"
#include "symbol.h"
#include "text.h"

#include <errno.h>
#include <pthread.h>
#if defined(__linux__)
#include <sys/mman.h>
#include <sys/random.h>
#endif

// Bytes from the operating system's generator.
//
// One helper because there were two callers of `arc4random_buf`, and that is a
// BSD name: macOS has it, glibc has had it since 2.36, and musl does not
// declare it at all. `getrandom` is the Linux call underneath it either way,
// so this is the same source through the name each platform has for it rather
// than a second source for one of them.
//
// Here rather than in `crypto.c` because `Math.random` seeds itself from it
// and `crypto.c` reaches BoringSSL: naming one symbol there would put 1.2 MB
// of SSL layer into every program that calls `Math.random`, which is what the
// note about `http.c` and `net.c` is for.
void tsi_random_bytes(void *p, size_t n) {
#if defined(__linux__)
  // A short read and `EINTR` are both allowed, which is the whole difference
  // from the BSD name: that one cannot fail and this one can.
  unsigned char *at = p;
  while (n) {
    ssize_t got = getrandom(at, n, 0);
    if (got < 0) {
      if (errno == EINTR) continue;
      trap("the operating system would not give us random bytes");
    }
    at += (size_t)got;
    n -= (size_t)got;
  }
#else
  arc4random_buf(p, n);
#endif
}

__attribute__((cold)) [[noreturn]] void ts_oob(int64_t index, int64_t len) {
  fprintf(stderr, "ferrits: array index %lld out of range (length %lld)\n",
          (long long)index, (long long)len);
  exit(1);
}

// `E[value]` where no member of the enum holds the value. JavaScript answers
// `undefined` and the lookup is typed `string`, as `tsc` types it, so there is
// no value of that type to answer with.
__attribute__((cold)) [[noreturn]] void ts_enum_missing(double value) {
  fprintf(stderr,
          "ferrits: this enum has no member with the value %g. JavaScript answers `undefined` "
          "there, which the `string` a reverse lookup is typed as cannot hold\n",
          value);
  exit(1);
}

// A store through an index that is not a whole number.
//
// `a[1.5] = v` puts a property named "1.5" on the array in JavaScript, leaving
// every element and the length where they were. There are no string-keyed
// properties on an array here, so what node does cannot be reproduced and the
// alternative to a divergence is stopping. A *read* needs none of this: it
// answers `undefined`, which is node's answer exactly.
__attribute__((cold)) [[noreturn]] void ts_frac_index(double index) {
  fprintf(stderr,
          "ferrits: an array index has to be a whole number to name an element, and this is "
          "%g. JavaScript would put a property of that name on the array, which this compiler "
          "does not have\n",
          index);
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
// Named here rather than inside the stats guard because the allocation check
// reports one too, and two copies of the list are two places for it to stop
// matching `enum TsAllocKind`.
[[maybe_unused]] static const char *const ts_kind_name[TS_K__N] = {
  "object", "str.hdr", "str.data", "arr.hdr", "arr.data", "map", "task", "misc"
};

#ifdef TS_STATS
// Every counter is atomic, and relaxed is all any of them needs: each is a sum
// nothing else is published alongside, and what is read is the total at exit
// rather than a value some other write is ordered against.
//
// A worker allocates on its own thread through the same accounting, so a plain
// increment here is a lost update and `live=` is then a number that means
// nothing. It read 408 at five hundred turns and 344 at a thousand, which is
// the leak check reporting a leak that runs backwards. Nothing outside
// `--stats` pays for this: an ordinary build compiles the three below to
// nothing at all.
static struct {
  uint64_t allocs;
  uint64_t bytes;
  uint64_t reserved;
  uint64_t live;
  uint64_t peak;
  uint64_t k_allocs[TS_K__N];
  uint64_t k_bytes[TS_K__N];
  uint64_t rc[TS_RCS__N][TS_RCS__OPS];
  uint64_t cycle[TS_CYS__N];
} ts_stats;

void tsi_stat_rc(enum TsRcStatKind k, enum TsRcStatOp op) {
  __atomic_fetch_add(&ts_stats.rc[k][op], 1, __ATOMIC_RELAXED);
}
void tsi_stat_cycle(enum TsCycStat what, size_t n) {
  __atomic_fetch_add(&ts_stats.cycle[what], n, __ATOMIC_RELAXED);
}

void tsi_stat_req_k(size_t n, enum TsAllocKind k) {
  __atomic_fetch_add(&ts_stats.allocs, 1, __ATOMIC_RELAXED);
  __atomic_fetch_add(&ts_stats.bytes, n, __ATOMIC_RELAXED);
  uint64_t live = __atomic_add_fetch(&ts_stats.live, n, __ATOMIC_RELAXED);
  // The high-water mark, which is the one counter a fetch-and-add cannot
  // carry: it is a maximum rather than a sum, so it is a compare-exchange
  // until this thread's reading is no longer the larger.
  uint64_t peak = __atomic_load_n(&ts_stats.peak, __ATOMIC_RELAXED);
  while (live > peak
         && !__atomic_compare_exchange_n(&ts_stats.peak, &peak, live, 1,
                                         __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {
  }
  __atomic_fetch_add(&ts_stats.k_allocs[k], 1, __ATOMIC_RELAXED);
  __atomic_fetch_add(&ts_stats.k_bytes[k], n, __ATOMIC_RELAXED);
}
void tsi_stat_reserve(size_t n) {
  __atomic_fetch_add(&ts_stats.reserved, n, __ATOMIC_RELAXED);
}
void tsi_stat_release(size_t n) {
  __atomic_fetch_sub(&ts_stats.live, n, __ATOMIC_RELAXED);
}

static void ts_stats_dump(void) {
  fprintf(stderr,
          "ferrits-stats allocs=%llu bytes=%llu reserved=%llu peak=%llu live=%llu\n",
          (unsigned long long)ts_stats.allocs, (unsigned long long)ts_stats.bytes,
          (unsigned long long)ts_stats.reserved, (unsigned long long)ts_stats.peak,
          (unsigned long long)ts_stats.live);
  for (int i = 0; i < TS_K__N; i++) {
    if (!ts_stats.k_allocs[i]) continue;
    fprintf(stderr, "ferrits-stats   %-9s allocs=%-10llu bytes=%llu\n",
            ts_kind_name[i], (unsigned long long)ts_stats.k_allocs[i],
            (unsigned long long)ts_stats.k_bytes[i]);
  }
  static const char *const rc_name[TS_RCS__N] = {"object", "string", "array", "map", "promise"};
  for (int i = 0; i < TS_RCS__N; i++) {
    const uint64_t *r = ts_stats.rc[i];
    if (!r[TS_RCS_DUP] && !r[TS_RCS_DROP]) continue;
    fprintf(stderr, "ferrits-stats   rc %-7s dup=%-10llu drop=%-10llu inert=%-10llu freed=%llu\n", rc_name[i],
            (unsigned long long)r[TS_RCS_DUP], (unsigned long long)r[TS_RCS_DROP],
            (unsigned long long)r[TS_RCS_INERT], (unsigned long long)r[TS_RCS_FREED]);
  }
  if (ts_stats.cycle[TS_CYS_BUFFERED])
    fprintf(stderr, "ferrits-stats   cycle buffered=%llu collections=%llu traced=%llu found=%llu\n",
            (unsigned long long)ts_stats.cycle[TS_CYS_BUFFERED],
            (unsigned long long)ts_stats.cycle[TS_CYS_COLLECTIONS],
            (unsigned long long)ts_stats.cycle[TS_CYS_TRACED],
            (unsigned long long)ts_stats.cycle[TS_CYS_FOUND]);
}
__attribute__((constructor)) static void ts_stats_install(void) {
  atexit(ts_stats_dump);
}
uint64_t ts_stats_live(void) { return ts_stats.live; }
#else
uint64_t ts_stats_live(void) { return 0; }
#define tsi_stat_req_k(n, k) ((void)0)
#define tsi_stat_reserve(n)  ((void)0)
#define tsi_stat_release(n)  ((void)0)
#endif

// The same block with its bytes left alone, for a caller that writes the ones
// it is going to read.
//
// A table is the caller this exists for: it now carries room for its first
// eight entries and its index inside itself, and `calloc` of that is four
// hundred bytes of zeroing where only the index has to be zero. A page of
// records is a hundred tables, so it was a hundred pointless memsets per
// parse.
void *tsi_xalloc_uninit_k(size_t n, [[maybe_unused]] enum TsAllocKind k) {
  void *p = malloc(n ? n : 1);
  if (!p) {
    fputs("ferrits: out of memory\n", stderr);
    exit(1);
  }
  tsi_stat_req_k(n ? n : 1, k);
  tsi_stat_reserve(n ? n : 1);
  return p;
}

void *tsi_xalloc_k(size_t n, [[maybe_unused]] enum TsAllocKind k) {
  void *p = calloc(1, n ? n : 1);
  if (!p) {
    fputs("ferrits: out of memory\n", stderr);
    exit(1);
  }
  tsi_stat_req_k(n ? n : 1, k);
  tsi_stat_reserve(n ? n : 1);
  return p;
}

// Object allocation is a pointer bump inside a chunk rather than a malloc
// call. Escaping objects and rope nodes both come from here.
//
// The chunk is two megabytes and aligned to two megabytes, which is what makes
// the kernel able to back it with one page rather than five hundred and
// twelve. It is not a memory decision, it is a translation one: five million
// particles walked in an order that is not the order they were allocated in
// spent 30.5 million of its 20 million reads in the page walker, against 3,633
// for the same walk over one large mapping. A one-megabyte chunk can never be
// a huge page whatever the system is set to, so this is the whole of the
// difference. Nothing here is touched until it is written, so the reservation
// is address space rather than memory and the resident size is unchanged.
#define TS_CHUNK (2u << 20)

// One chunk from the OS, aligned so it can be a huge page.
//
// `aligned_alloc` needs a size that is a multiple of the alignment, which
// every caller here already gives it. Where it fails, plain `malloc` is the
// answer that was there before and costs only the translations.
// `noinline` because `raw_alloc` is inlined into every allocation site by the
// link-time pass, and what decides whether it still is is how big it is. With
// this body in line the whole allocator stopped being inlined and `alloc.ts`
// paid a call and nineteen instructions an object, which is 36% of it.
#if defined(__linux__) && defined(MADV_HUGEPAGE)
// Whether a chunk has to ask for huge pages to get them, which is the case
// only where `transparent_hugepage/enabled` says `madvise`.
//
// Asking where the kernel says `always` is not free. It already backs an
// aligned chunk with a huge page whenever one is to hand, and the advice
// changes only what happens when none is: under the default `defrag` of
// `madvise`, an advised fault stops and compacts memory until one exists.
// tsc-ts checking its own source on thirty-two threads spent 0.6 s of system
// time in those stalls against 0.17 s without the advice, and 165 ms of wall
// clock against 130.
static pthread_once_t thp_once = PTHREAD_ONCE_INIT;
static int thp_ask;

static void thp_read(void) {
  FILE *f = fopen("/sys/kernel/mm/transparent_hugepage/enabled", "r");
  if (!f) return;
  char mode[64] = {0};
  if (fgets(mode, sizeof mode, f)) thp_ask = strstr(mode, "[madvise]") != NULL;
  fclose(f);
}
#endif

__attribute__((noinline, cold)) static char *bump_chunk(size_t bytes) {
  size_t want = (bytes + (TS_CHUNK - 1)) & ~(size_t)(TS_CHUNK - 1);
  char *p = aligned_alloc(TS_CHUNK, want);
  if (!p) return malloc(bytes);
#if defined(__linux__) && defined(MADV_HUGEPAGE)
  pthread_once(&thp_once, thp_read);
  if (thp_ask) (void)madvise(p, want, MADV_HUGEPAGE);
#endif
  return p;
}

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
//
// The classes are eight bytes apart rather than sixteen. A block is a payload
// behind an eight-byte header, so the common object sizes land one word past a
// multiple of sixteen and every one of them used to round up: two numbers is
// 24 bytes and reserved 32. What that costs is not the memory, which is a
// chunk either way, but the stride, and a walk over millions of objects is
// bound by how many of them share a cache line. Eight is the smallest class
// that can still hold the free list's own next pointer.
#define TS_SMALL_MAX 1024
#define TS_NCLASS    (TS_SMALL_MAX / TS_GRAIN + 1)
// Under `--rc-check` every block carries the size it was asked for and the
// kind that asked, in two words in front of the payload, so a free by a
// different measure than the allocation is a report rather than a corrupt free
// list later. In front rather than behind: a free with too large a size would
// read off the end of the mapping looking for a tag placed after it.
#ifdef TS_RC_CHECK
#define TS_SIZE_TAG (4 * TS_GRAIN)
#else
#define TS_SIZE_TAG 0
#endif

// The chunk and the lists, per thread.
//
// A worker runs this program's own compiled code, so every `new` on a second
// thread comes through here and two threads bumping one pointer is a torn
// allocation with no lock to stop it.
//
// One struct rather than three thread-local variables, because what is per
// thread is one thing: a thread's arena. The three fields are read together at
// every allocation and retired together when the thread ends.
//
// What being per thread costs is the addressing mode. A `%fs:`-prefixed load
// does not take the level-one cache's fast path, and `raw_alloc` does two or
// three of them. Measured on `benchmarks/micro/await.ts` at twenty million
// awaits, against the same binary with a file-scope arena and a file-scope
// loop: 1,543 million cycles against 1,567, which is 1.6% for the pair, on
// 1.2% *fewer* instructions. That is the price of there being a second thread
// at all and it is charged to every program.
//
// `perf stat -e cycles` rather than a stopwatch, because three worktrees share
// this machine: the cycle counts above span seven million across three runs
// and the wall clock spans a fifth of the total.
//
// A block allocated on one thread and freed on another joins the freeing
// thread's list, which is what a value moved across a port does. That is
// correct because a chunk is never unmapped and the memory outlives every
// thread in the process, and rare because the only values that cross are the
// ones a `postMessage` hands over.
typedef struct TsRegionFin {
  void *obj;
  void (*fin)(void *);
} TsRegionFin;

typedef struct TsArena {
  char *bump_ptr;
  size_t bump_left;
  void *free_list[TS_NCLASS];
  // Region blocks a freed region gave back, linked through their first word.
  void *region_blocks;
  // Recycled finalizer table from the last freed region so repeated region
  // loops avoid realloc/free churn on every iteration.
  TsRegionFin *region_fins;
  size_t region_fins_cap;
  // Only ever set while this arena is on the retired list below, which is to
  // say while no thread is allocating from it.
  struct TsArena *next;
} TsArena;
// A program that never starts a second thread allocates from a plain global.
// On Darwin a `_Thread_local` is a call through the variable's descriptor
// on every access, and every allocation and release made one: six percent
// of a Hono request. The first thread a program starts sets
// `tsi_threads_started` before it runs, and from then each thread finds
// its own through the thread-local pointer, the main thread still this one.
int tsi_threads_started;
static TsArena main_arena;
static _Thread_local TsArena *thread_arena;
static _Thread_local TsArena own_arena;
static pthread_t main_thread;
__attribute__((constructor)) static void note_main_thread(void) { main_thread = pthread_self(); }

void tsi_threads_will_start(void) { __atomic_store_n(&tsi_threads_started, 1, __ATOMIC_RELEASE); }

int tsi_on_main_slow(void) { return pthread_equal(pthread_self(), main_thread); }

__attribute__((noinline)) static TsArena *threaded_arena(void) {
  TsArena *a = thread_arena;
  if (!a) {
    a = pthread_equal(pthread_self(), main_thread) ? &main_arena : &own_arena;
    thread_arena = a;
  }
  return a;
}

static inline TsArena *the_arena(void) {
  if (__builtin_expect(!__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED), 1)) return &main_arena;
  return threaded_arena();
}

// Arenas whose thread has ended, waiting for one that has not started.
//
// A chunk cannot go back to the OS, so the only thing a finished worker's
// arena can be is the next worker's. The list is short by construction, one
// entry per thread that ended and has not been replaced, and it is touched
// twice in a thread's life.
static pthread_mutex_t retired_lock = PTHREAD_MUTEX_INITIALIZER;
static TsArena *retired;

void tsi_arena_retire(void) {
  TsArena *a = the_arena();
  if (!a->bump_ptr && !a->region_blocks) return;
  TsArena *keep = malloc(sizeof *keep);
  // Nothing is lost by giving up here: the chunk stays mapped and the blocks
  // in it stay valid, which is the same state a thread that never retired
  // would have left them in.
  if (!keep) return;
  *keep = *a;
  memset(a, 0, sizeof *a);
  pthread_mutex_lock(&retired_lock);
  keep->next = retired;
  retired = keep;
  pthread_mutex_unlock(&retired_lock);
}

void tsi_arena_adopt(void) {
  pthread_mutex_lock(&retired_lock);
  TsArena *got = retired;
  if (got) retired = got->next;
  pthread_mutex_unlock(&retired_lock);
  if (!got) return;
  TsArena *mine = the_arena();
  *mine = *got;
  mine->next = NULL;
  free(got);
}

// The tail of a retired chunk would otherwise be stranded. Cutting it into
// the free list for its own size class costs one push and reclaims what a
// large allocation arriving at an awkward moment used to waste.
static void bump_retire_tail(TsArena *a) {
  size_t left = a->bump_left & ~(size_t)(TS_GRAIN - 1);
  if (left < TS_GRAIN || left >= TS_SMALL_MAX) return;
  size_t c = left / TS_GRAIN;
  ts_store_ptr(a->bump_ptr, a->free_list[c]);
  a->free_list[c] = a->bump_ptr;
}

// Under the address sanitiser every block is the C library's own, so a
// write through a pointer to one already freed is reported where it is made
// rather than surfacing later as a free list that hands out rubbish.
#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define TSI_ASAN 1
#endif
#endif
#if defined(__SANITIZE_ADDRESS__)
#define TSI_ASAN 1
#endif

// What the inline half of `raw_alloc` cannot answer: a block past the size
// classes, or a chunk that has run out. Once per two megabytes of small
// blocks, so it stays a call and the half every allocation inlines is a pop
// or a bump.
__attribute__((noinline, cold)) static void *raw_alloc_refill(TsArena *a, size_t n) {
  if (n / TS_GRAIN >= TS_NCLASS) {
    void *p = malloc(n);
    if (!p) {
      fputs("ferrits: out of memory\n", stderr);
      exit(1);
    }
    tsi_stat_reserve(n);
    return p;
  }
  bump_retire_tail(a);
  size_t chunk = n > TS_CHUNK ? n : TS_CHUNK;
  a->bump_ptr = bump_chunk(chunk);
  if (!a->bump_ptr) {
    fputs("ferrits: out of memory\n", stderr);
    exit(1);
  }
  // What `bump_chunk` rounded up to, so the tail is not stranded.
  a->bump_left = (chunk + (TS_CHUNK - 1)) & ~(size_t)(TS_CHUNK - 1);
  tsi_stat_reserve(a->bump_left);
  void *p = a->bump_ptr;
  a->bump_ptr += n;
  a->bump_left -= n;
  return p;
}

static inline void *raw_alloc(size_t n) {  // `n` is already a multiple of TS_GRAIN
#ifdef TSI_ASAN
  void *own = malloc(n);
  if (!own) {
    fputs("ferrits: out of memory\n", stderr);
    exit(1);
  }
  return own;
#endif
  TsArena *a = the_arena();
  size_t c = n / TS_GRAIN;
  if (__builtin_expect(c < TS_NCLASS, 1)) {
    void *p = a->free_list[c];
    if (__builtin_expect(p != NULL, 1)) {
      a->free_list[c] = ts_load_ptr(p);
      return p;
    }
    if (n <= a->bump_left) {
      p = a->bump_ptr;
      a->bump_ptr += n;
      a->bump_left -= n;
      return p;
    }
  }
  return raw_alloc_refill(a, n);
}

// Under -DTS_RC_CHECK a freed block is filled with a pattern before it goes
// back on the list, so a read through a stale pointer returns something that
// cannot be mistaken for a live value, and the count is checked for going
// negative. Emitting dup and drop from the compiler is the part most likely to
// be wrong, and without this a mistake is silent corruption rather than a
// failing test.

static inline void raw_free(void *p, size_t n) {
  n = (n + (TS_GRAIN - 1)) & ~(size_t)(TS_GRAIN - 1);
#ifdef TS_RC_CHECK
  // Past the tag, so a block freed twice still says what it was: poisoning the
  // tag would turn the second free into a rubbish size rather than a repeat.
  if (n > TS_SIZE_TAG) memset((char *)p + TS_SIZE_TAG, TS_POISON, n - TS_SIZE_TAG);
#endif
  size_t c = n / TS_GRAIN;
#ifdef TSI_ASAN
  c = TS_NCLASS;
#endif
  if (__builtin_expect(c < TS_NCLASS, 1)) {
    TsArena *a = the_arena();
    ts_store_ptr(p, a->free_list[c]);
    a->free_list[c] = p;
    return;
  }
  free(p);
}

// A block freed by a different measure than it was allocated by goes back to
// the wrong size class. That is not a crash where it happens: the block is
// handed out again at the wrong size and the damage appears somewhere else, or
// it is simply lost and reads as a leak. Two of them reached the tree, a tuple
// whose layout gained a word its release did not know about and a decoder that
// allocates a worst case and frees by what it used, and both were invisible
// while the classes were coarse enough to round the two sizes together.
//
// Under `--rc-check` every block carries the size it was asked for, in the
// eight bytes after the payload, so a mismatch traps at the free that is wrong
// rather than at whatever runs into it later. The payload does not move, so
// nothing else has to know. `just rc` runs every program this way.
#ifdef TS_RC_CHECK
// WASI has no `backtrace`; the engine prints one of its own when the
// `abort` below traps, which is where the report ends either way.
#ifndef __wasi__
#include <execinfo.h>
#endif
static void tag_size(void *raw, size_t n, enum TsAllocKind k, const char *file, int line) {
  ts_store_ptr((char *)raw, (void *)n);
  ts_store_ptr((char *)raw + TS_GRAIN, (void *)(size_t)k);
  ts_store_ptr((char *)raw + 2 * TS_GRAIN, (void *)(uintptr_t)file);
  ts_store_ptr((char *)raw + 3 * TS_GRAIN, (void *)(uintptr_t)line);
}
// What is still allocated, by the place that allocated it, for a leak that
// `--stats` can only count. `FERRITS_LIVE_SITES=1` on a program built
// `--rc-check` prints every site with blocks left at exit, the most bytes
// first. A block the compiler laid out names `ts_alloc`, so the kind and the
// size are what tell those apart.
typedef struct {
  const char *file;
  int line;
  int kind;
  size_t size;
  long live;
} LiveSite;

enum { LIVE_SITES = 8192 };
static LiveSite live_sites[LIVE_SITES];
static pthread_mutex_t live_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_once_t live_once = PTHREAD_ONCE_INIT;

static int live_order(const void *a, const void *b) {
  const LiveSite *x = a;
  const LiveSite *y = b;
  size_t bx = x->size * (size_t)(x->live > 0 ? x->live : 0);
  size_t by = y->size * (size_t)(y->live > 0 ? y->live : 0);
  return bx < by ? 1 : bx > by ? -1 : 0;
}

static void live_report(void) {
  pthread_mutex_lock(&live_lock);
  qsort(live_sites, LIVE_SITES, sizeof *live_sites, live_order);
  for (int i = 0; i < LIVE_SITES && live_sites[i].live > 0; i++) {
    const LiveSite *e = &live_sites[i];
    fprintf(stderr, "ferrits-live %6ld x %6zu bytes  %-9s %s:%d\n", e->live, e->size,
            (size_t)e->kind < TS_K__N ? ts_kind_name[e->kind] : "?", e->file, e->line);
  }
  pthread_mutex_unlock(&live_lock);
}

static void live_register(void) {
  if (getenv("FERRITS_LIVE_SITES")) atexit(live_report);
}

static void live_note(const char *file, int line, int kind, size_t size, long delta) {
  pthread_once(&live_once, live_register);
  uintptr_t h = (uintptr_t)file * 31u + (uintptr_t)line * 131u + (uintptr_t)kind * 7u + size;
  pthread_mutex_lock(&live_lock);
  for (size_t i = 0; i < LIVE_SITES; i++) {
    LiveSite *e = &live_sites[(h + i) % LIVE_SITES];
    if (e->file == NULL) {
      *e = (LiveSite){file, line, kind, size, 0};
    } else if (e->file != file || e->line != line || e->kind != kind || e->size != size) {
      continue;
    }
    e->live += delta;
    break;
  }
  pthread_mutex_unlock(&live_lock);
}

static void check_size(void *raw, size_t n) {
  size_t was = (size_t)ts_load_ptr((char *)raw);
  if (was == n) return;
  size_t k = (size_t)ts_load_ptr((char *)raw + TS_GRAIN);
  const char *file = (const char *)ts_load_ptr((char *)raw + 2 * TS_GRAIN);
  int line = (int)(uintptr_t)ts_load_ptr((char *)raw + 3 * TS_GRAIN);
  fprintf(stderr,
          "ferrits: allocation bug: block %p was allocated as %zu bytes (%s) at %s:%d and is "
          "being freed as %zu\n",
          (void *)((char *)raw + TS_SIZE_TAG), was, k < TS_K__N ? ts_kind_name[k] : "?",
          file ? file : "?", line, n);
#ifndef __wasi__
  void *fr[16];
  int nf = backtrace(fr, 16);
  backtrace_symbols_fd(fr, nf, 2);
#endif
  fflush(stderr);
  abort();
}
#endif

void *tsi_bump_k_at(size_t n, [[maybe_unused]] enum TsAllocKind k,
                    [[maybe_unused]] const char *file, [[maybe_unused]] int line) {
  // A block has to hold the free list's own next pointer, so nothing smaller
  // than one grain exists. Asking for zero, which an empty payload does, used
  // to answer a block of no bytes that `raw_free` then wrote eight into.
  if (n < TS_GRAIN) n = TS_GRAIN;
  n = (n + (TS_GRAIN - 1)) & ~(size_t)(TS_GRAIN - 1);
  char *raw = raw_alloc(n + TS_SIZE_TAG);
#ifdef TS_RC_CHECK
  tag_size(raw, n, k, file, line);
  live_note(file, line, (int)k, n, 1);
#endif
  tsi_stat_req_k(n, k);
  return raw + TS_SIZE_TAG;
}

// A block from `tsi_bump_k` at `new_n` bytes, its first `old_n` kept and the
// rest as it lies. Within the size classes that is a block of the new class,
// a copy and the old block back on its list, which is a load and a store
// either side of the `memcpy`; past them both are the C library's, and
// `realloc` may move the pages rather than copy them. An array growing from
// empty to sixty-four elements took four `realloc`s of the C library's when its
// payload was there, and `grow_to` was 3% of a compiled checker's run.
void *tsi_bump_grow(void *p, size_t old_n, size_t new_n, enum TsAllocKind k) {
#if !defined(TS_RC_CHECK) && !defined(TSI_ASAN)
  if (old_n > TS_SMALL_MAX && new_n > TS_SMALL_MAX) {
    const size_t now = (new_n + (TS_GRAIN - 1)) & ~(size_t)(TS_GRAIN - 1);
    void *q = realloc(p, now);
    if (!q) {
      fputs("ferrits: out of memory\n", stderr);
      exit(1);
    }
    tsi_stat_req_k(now - ((old_n + (TS_GRAIN - 1)) & ~(size_t)(TS_GRAIN - 1)), k);
    tsi_stat_reserve(now - ((old_n + (TS_GRAIN - 1)) & ~(size_t)(TS_GRAIN - 1)));
    return q;
  }
#endif
  void *q = tsi_bump_k_at(new_n, k, __FILE__, __LINE__);
  memcpy(q, p, old_n < new_n ? old_n : new_n);
  tsi_bump_free(p, old_n);
  return q;
}

// Paired with tsi_bump_k: releases an allocation back to its size class.
void tsi_bump_free(void *p, size_t n) {
  if (n < TS_GRAIN) n = TS_GRAIN;
  n = (n + (TS_GRAIN - 1)) & ~(size_t)(TS_GRAIN - 1);
  char *raw = (char *)p - TS_SIZE_TAG;
#ifdef TS_RC_CHECK
  check_size(raw, n);
  live_note((const char *)ts_load_ptr(raw + 2 * TS_GRAIN), (int)(uintptr_t)ts_load_ptr(raw + 3 * TS_GRAIN),
            (int)(size_t)ts_load_ptr(raw + TS_GRAIN), n, -1);
#endif
  tsi_stat_release(n);
  raw_free(raw, n + TS_SIZE_TAG);
}

// ------------------------------------------------------- large buffers
//
// A buffer big enough to hold a file, kept rather than given back.
//
// `malloc` of a few megabytes is a fresh anonymous mapping, and every page of
// it is zero-filled by the kernel the first time it is touched. Reading an
// eight megabyte file therefore pays for eight megabytes of zeroing that the
// read is about to overwrite, and pays it again on the next read because the
// mapping went back to the OS in between. Measured on this machine, the same
// read into a buffer that was already faulted in is a third faster:
// `runtime/probes/read_strategies.c` is the measurement.
//
// So blocks of that size go through a small cache instead. It is guarded by a
// lock because a pool thread allocates the buffer and the loop thread releases
// it, and it is bounded both ways: nothing above the block cap is cached at
// all, and the total is capped so a program that reads one enormous file does
// not hold onto it for ever.
#define TS_BIG_MIN ((size_t)1 << 16)
#define TS_BIG_BLOCK_MAX ((size_t)32 << 20)
#define TS_BIG_TOTAL_MAX ((size_t)64 << 20)
#define TS_BIG_SLOTS 8

static pthread_mutex_t big_lock = PTHREAD_MUTEX_INITIALIZER;
static struct {
  void *p;
  size_t n;
} big_cache[TS_BIG_SLOTS];
static size_t big_held;

void *tsi_big_alloc(size_t n) {
  if (n >= TS_BIG_MIN) {
    pthread_mutex_lock(&big_lock);
    // Close enough to reuse rather than exactly right: reading a directory of
    // similar files would otherwise miss on every one of them. A quarter over
    // is the most that is worth holding for a caller that asked for less.
    // Exactly the size asked for, not merely big enough. A block handed out
    // as smaller than it is would be recorded smaller when it came back, and
    // the record is what bounds how much this holds.
    for (int i = 0; i < TS_BIG_SLOTS; i++) {
      if (!big_cache[i].p || big_cache[i].n != n) continue;
      void *p = big_cache[i].p;
      big_held -= big_cache[i].n;
      big_cache[i].p = NULL;
      big_cache[i].n = 0;
      pthread_mutex_unlock(&big_lock);
      return p;
    }
    pthread_mutex_unlock(&big_lock);
  }
  return malloc(n);
}

void tsi_big_free(void *p, size_t n) {
  if (!p) return;
  if (n >= TS_BIG_MIN && n <= TS_BIG_BLOCK_MAX) {
    pthread_mutex_lock(&big_lock);
    if (big_held + n <= TS_BIG_TOTAL_MAX) {
      for (int i = 0; i < TS_BIG_SLOTS; i++) {
        if (big_cache[i].p) continue;
        big_cache[i].p = p;
        big_cache[i].n = n;
        big_held += n;
        pthread_mutex_unlock(&big_lock);
        return;
      }
    }
    pthread_mutex_unlock(&big_lock);
  }
  free(p);
}



// The program's `null`. See `rt.h`: a runtime helper cannot spell it any other
// way, because the singleton is a global of the emitted module rather than
// something this side could define.
void *tsi_null = NULL;

void ts_set_null(void *singleton) {
  tsi_null = singleton;
  // Every program calls this once before anything else runs, which is where
  // the one-character strings are built.
  tsi_ascii_init();
}

// The `unknown` encoding, handed over at startup for the reason the `Error`
// layout is: the tags fall out of `ty::sum_slots` and the singletons are
// globals of the emitted module, so neither is something this side could
// write down without becoming a second source for it.
uintptr_t tsi_unknown_tag[TSI_UNK__N];
unsigned char tsi_unknown_slot[8];
void *tsi_unknown_true = NULL;
void *tsi_unknown_false = NULL;
const TsElemOps *tsi_unknown_ops = NULL;

void ts_set_unknown_layout(void *true_v, void *false_v, const int32_t *tags,
                           const TsElemOps *ops) {
  tsi_unknown_true = true_v;
  tsi_unknown_false = false_v;
  for (int i = 0; i < TSI_UNK__N; i++) {
    // -1 is a member this program's `unknown` does not have, which is the
    // described box in a program that never puts anything in one. Taking it
    // as a tag would file it under zero and take `null`'s slot with it.
    if (tags[i] < 0) continue;
    tsi_unknown_tag[i] = (uintptr_t)tags[i];
    tsi_unknown_slot[tags[i] & 7] = (unsigned char)i;
  }
  tsi_unknown_ops = ops;
}

// Sixteen bytes holding the type's id and the value, under the described tag.
// The same shape the emitter writes for a widening, written here because a
// caught exception is tagged where it is caught rather than where it was
// thrown: only the throw site knows the type, and only the catch site knows
// that anybody wants one.
// Standalone runtime probes have no emitted module. Compiled programs supply
// the resolver, using the same layout numbers as their ordinary allocations.
int64_t tsi_desc_resolve(void *, int64_t);

void *tsi_unknown_desc(void *v, int64_t id) {
  if (v) {
    const TsHeader *h = ts_header(v);
    if ((h->kind & TS_KIND_MASK) == TS_OBJ_PLAIN) {
      int32_t lid = TS_KIND_TAG(h->kind);
      int64_t d = (lid >= 0 && lid < tsi_layout_to_desc_count) ? tsi_layout_to_desc[lid] : -1;
      if (d >= 0 || (d == -2 && id >= 0 && (int64_t)((const TsClosureRef *)v)->sig_desc == id)) {
        return tsi_unknown(v, TSI_UNK_DESC);
      }
    }
  }
  id = tsi_desc_resolve(v, id);
  const TsElemOps *dops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
  int32_t dkind = TS_OBJ_DESC | ((dops && dops->child != TS_CHILD_NONE) ? TS_TRACED : 0);
  void *box = ts_alloc_raw(16, dkind);
  memcpy(box, &id, sizeof id);
  memcpy((char *)box + 8, &v, sizeof v);
  return tsi_unknown(box, TSI_UNK_DESC);
}

// A tagged value compared with one of its members, where the member's own
// equality is not the pointer's.
//
// Two strings are equal by their contents, so comparing the tagged word
// against a string answered false for two equal strings built separately. A
// number lives in a cell of its own, so every widening makes a fresh address
// and the pointers never matched at all. The tag is passed rather than looked
// up because the same encoding serves every sum and each hands its members
// different numbers.
int32_t ts_sum_eq_str(void *u, TsString *s, int32_t tag) {
  if (!u || !s) return u == (void *)s;
  if ((int32_t)((uintptr_t)u & 7) != tag) return 0;
  return ts_str_eq((TsString *)((uintptr_t)u & ~(uintptr_t)7), s);
}

// A call through an optional method nothing implemented, `this._final()` on a
// class that declared `_final?()` and an instance that holds none: node's
// `TypeError`, the property being `undefined` there.
__attribute__((cold)) _Noreturn void ts_method_absent(TsString *message);
__attribute__((cold)) _Noreturn void ts_method_absent(TsString *message) { tsi_throw_named("TypeError", tsi_cstr(message)); }

// The number a tagged word holds, for the glue a Node-API addon is called
// through, which is written out of line where the emitter's own bodies read
// the word inline.
double ts_num_of_word(void *word) { return tsi_num_get(word); }

int32_t ts_sum_eq_num(void *u, double d, int32_t tag) {
  if (!u) return 0;
  if ((int32_t)((uintptr_t)u & 7) != tag) return 0;
  return tsi_num_get(u) == d;
}

// The described box's id for `bigint`, or -1 in a program that never puts one
// in a box.
//
// Every other type a box can hold is equal to another exactly when it is the
// same allocation, so the word the box carries answers for all of them. A
// bigint is not: `10n` and `5n + 5n` are two objects and one value, which
// `===` and a map key both have to see. Only the emitter knows which id it
// handed that type, so it says at startup the way it says where an `Error`
// keeps its message.
int64_t tsi_bigint_desc = -1;
void ts_set_bigint_desc(int64_t id) { tsi_bigint_desc = id; }

// The value a described box holds, and which type said so.
static void desc_parts(void *bare, int64_t *id, void **held) {
  tsi_desc_unpack(bare, id, held);
}

// Two tagged values compared as `===` compares them.
//
// The word alone cannot answer: two of the five slots allocate per widening,
// so `const a: unknown = 5` and `const b: unknown = 5` are two cells holding
// one number and their addresses never match. What decides the comparison is
// what the slot holds, which the tag says and `ty::sum_kinds` packs into the
// constant each side is passed beside its word.
//
// The two tables differ where the two sides are differently-typed sums, whose
// tags disagree about which member is which. The kinds do not, which is what
// makes this one function rather than a family: `unknown` and `string | number`
// hand the string different tags and the same kind.
//
// Mode zero is strict equality, one is SameValueZero, and two is SameValue.
// The latter distinguishes signed zeros; both consider NaN equal to itself.
int32_t ts_sum_eq(void *a, void *b, int64_t sa, int64_t sb, int32_t mode) {
  uintptr_t aw = (uintptr_t)a;
  uintptr_t bw = (uintptr_t)b;
  // `undefined` is the null pointer, and it is equal to nothing else.
  if (!a || !b) return a == b;
  int ka = TSI_SUM_KIND(sa, aw & 7);
  int kb = TSI_SUM_KIND(sb, bw & 7);
  void *x = (void *)(aw & ~(uintptr_t)7);
  void *y = (void *)(bw & ~(uintptr_t)7);
  if (ka == TSI_SUM_DESC) {
    int64_t id;
    desc_parts(x, &id, &x);
    x = tsi_desc_identity(x, id);
    ka = id == tsi_bigint_desc ? TSI_SUM_BIGINT : TSI_SUM_WORD;
  } else if (ka == TSI_SUM_FN || ka == TSI_SUM_IFACE) {
    x = ka == TSI_SUM_FN ? ts_closure_identity(x) : ts_iface_identity(x);
    ka = TSI_SUM_WORD;
  }
  if (kb == TSI_SUM_DESC) {
    int64_t id;
    desc_parts(y, &id, &y);
    y = tsi_desc_identity(y, id);
    kb = id == tsi_bigint_desc ? TSI_SUM_BIGINT : TSI_SUM_WORD;
  } else if (kb == TSI_SUM_FN || kb == TSI_SUM_IFACE) {
    y = kb == TSI_SUM_FN ? ts_closure_identity(y) : ts_iface_identity(y);
    kb = TSI_SUM_WORD;
  }
  if (ka != kb) return 0;
  switch (ka) {
    case TSI_SUM_STR: return ts_str_eq(x, y);
    case TSI_SUM_NUM: {
      const double p = tsi_num_get((const void *)aw);
      const double q = tsi_num_get((const void *)bw);
      // `NaN === NaN` is false and `0 === -0` is true, both of which this is
      // already. Comparing the cells instead would answer the first one true
      // for a value copied from a variable. A collection asks the other
      // question, `SameValueZero`, where a key of `NaN` does find itself.
      if (mode == 2) return ts_num_same_value(p, q);
      return p == q || (mode && p != p && q != q);
    }
    case TSI_SUM_BIGINT: return ts_bigint_cmp(x, y) == 0;
    default: return x == y;
  }
}

// Relational comparison (`<`, `<=`, `>`, `>=`) on two `unknown` values,
// following ECMAScript Abstract Relational Comparison:
// returns -1 (`a < b`), 0 (`a == b`), 1 (`a > b`), or 2 (unordered: NaN / undefined).
int32_t ts_unknown_cmp(void *a, void *b);
int32_t ts_unknown_cmp(void *a, void *b) {
#if TSI_NUM_INLINE
  if (__builtin_expect(((uintptr_t)a & (uintptr_t)b & TSI_NUM_MARK) != 0, 1)) {
    double da = tsi_num_get(a), db = tsi_num_get(b);
    return da < db ? -1 : (da > db ? 1 : (da == db ? 0 : 2));
  }
#endif
  if (!a || !b) return 2;
  int sa = tsi_unknown_slot[(uintptr_t)a & 7];
  int sb = tsi_unknown_slot[(uintptr_t)b & 7];
  void *xa = (void *)((uintptr_t)a & ~(uintptr_t)7);
  void *xb = (void *)((uintptr_t)b & ~(uintptr_t)7);

  if (sa == TSI_UNK_STR && sb == TSI_UNK_STR) {
    int32_t c = ts_str_cmp((TsString *)xa, (TsString *)xb);
    return c < 0 ? -1 : (c > 0 ? 1 : 0);
  }

  TsBigInt *ba = NULL;
  TsBigInt *bb = NULL;
  if (sa == TSI_UNK_DESC) {
    int64_t id;
    void *held;
    desc_parts(xa, &id, &held);
    if (id == tsi_bigint_desc) ba = (TsBigInt *)held;
  }
  if (sb == TSI_UNK_DESC) {
    int64_t id;
    void *held;
    desc_parts(xb, &id, &held);
    if (id == tsi_bigint_desc) bb = (TsBigInt *)held;
  }

  if (ba && bb) {
    int32_t c = ts_bigint_cmp(ba, bb);
    return c < 0 ? -1 : (c > 0 ? 1 : 0);
  }

  double da = 0.0;
  double db = 0.0;
  if (!ba) {
    switch (sa) {
      case TSI_UNK_NUM: da = tsi_num_get(a); break;
      case TSI_UNK_BOOL: da = (xa == tsi_unknown_true) ? 1.0 : 0.0; break;
      case TSI_UNK_NULL: da = 0.0; break;
      case TSI_UNK_STR: da = ts_str_to_num((TsString *)xa); break;
      default: return 2;
    }
  }
  if (!bb) {
    switch (sb) {
      case TSI_UNK_NUM: db = tsi_num_get(b); break;
      case TSI_UNK_BOOL: db = (xb == tsi_unknown_true) ? 1.0 : 0.0; break;
      case TSI_UNK_NULL: db = 0.0; break;
      case TSI_UNK_STR: db = ts_str_to_num((TsString *)xb); break;
      default: return 2;
    }
  }
  if (ba) {
    if (db != db) return 2;
    return ts_bigint_cmp_f64(ba, db);
  }
  if (bb) {
    if (da != da) return 2;
    int32_t c = ts_bigint_cmp_f64(bb, da);
    return c == 2 ? 2 : -c;
  }
  if (da != da || db != db) return 2;
  return da < db ? -1 : (da > db ? 1 : 0);
}

// The array or the record a tagged `unknown` holds, checked to be one whose
// slots are `unknown`s.
//
// The tag says an array and nothing about what is in it, which is what lets a
// `string[]` be widened into an `unknown` for the cost of an `or`. Coming back
// out is the other direction and it is not free: the slots of a `string[]` are
// `TsString *`, and reading one as a tagged word answers whatever its low
// three bits happen to be. So the container is asked what it holds, and one
// that holds something else stops the program here rather than answering a
// value it never had.
//
// `ROADMAP.md` carries this under "Divergences, named": node reads the array
// and answers its elements.
void tsi_unknown_array_check(const void *bare) {
  const TsArray *a = bare;
  while (a && ((uint32_t)a->kind & TS_ARRAY_VIEW)) a = ((const TsArrayView *)(const void *)a)->backing;
  if (a && a->eops && a->eops->any == TSI_ANY_UNKNOWN) return;
  tsi_throw_named("TypeError",
                  "this array reached the `unknown` from a typed value, so its "
                  "elements cannot be read back as `unknown`");
}

void ts_array_require_unknown_slots(void *a) { tsi_unknown_array_check(a); }

void tsi_unknown_record_check(const void *bare) {
  const TsMap *m = bare;
  if (m && tsi_map_vops(m) && tsi_map_vops(m)->any == TSI_ANY_UNKNOWN) return;
  tsi_throw_named("TypeError",
                  "this record reached the `unknown` from a typed value, so its "
                  "values cannot be read back as `unknown`");
}

TsArray *ts_unknown_array(void *u) {
  TsArray *a = (TsArray *)((uintptr_t)u & ~(uintptr_t)7);
  // An array of another element type keeps its own slots, and once one can
  // reach an `unknown` the compiler reads and writes every `unknown[]`
  // through the array (`arrays_widened`).
  if (!a || !a->eops || a->eops->any == TSI_ANY_NONE || a->eops->any == TSI_ANY_DESC) tsi_unknown_array_check(a);
  // The convention is that a helper handing a value back is handing back a
  // reference: the caller releases what it is given, and the `unknown` it was
  // read out of is very often released first.
  ts_array_dup(a);
  return a;
}

// A described box reaching a walk that has no arm for what is inside it.
//
// The printer and the JSON writer are emitted over the shapes an `unknown`
// names, and the seventh stands for every type outside those. Until each walk
// carries the switch over the box's id, a value that reaches one stops the
// program by name rather than being read as a shape it is not.
__attribute__((cold)) _Noreturn void ts_unknown_opaque(void) {
  tsi_throw_named("TypeError",
                  "this `unknown` holds a value of a type this walk cannot "
                  "write; narrow it with `instanceof` first");
}

// `x.constructor` on an object whose class is not known while compiling: one
// of a class that has subclasses, a record or an array. The first is the
// object's own to say and the other two are `Object` and `Array`, which are
// not values here, so the read stops by name rather than answer the wrong
// function.
__attribute__((cold)) _Noreturn void ts_constructor_unbuilt(void) {
  tsi_throw_named("TypeError",
                  "the constructor of this object is not known while compiling: it is of "
                  "a class with subclasses, or a record or an array, and reading it is not built");
}

// An `x as T` whose value turned out not to be a `T`.
//
// TypeScript's assertion is unchecked and there is nothing under it at run
// time, so node reads the property off whatever is really there and answers
// `undefined`. Reading a string as a record here is a wrong load rather than
// a wrong answer, so the assertion is checked and a wrong one stops.
__attribute__((cold)) _Noreturn void ts_unknown_cast(void) {
  tsi_throw_named("TypeError",
                  "this value is not the type the assertion named, so reading "
                  "it as one would read memory that is not there");
}

// A store at a position of a union of tuples, into the member with nothing
// there. node lengthens the array, and a tuple here is a layout of its own
// length, so this stops rather than storing into a slot it does not have.
__attribute__((cold)) _Noreturn void ts_tuple_lengthened(int32_t length, int32_t at);
__attribute__((cold)) _Noreturn void ts_tuple_lengthened(int32_t length, int32_t at) {
  char text[160];
  snprintf(text, sizeof text,
           "this tuple has %d elements, and storing at position %d would lengthen it, "
           "which a tuple's layout cannot",
           length, at);
  tsi_throw_named("TypeError", text);
}

// A layout read by a string the program holds, `({ _: "/" })[m]`, under a
// name none of its fields has. node answers what the object inherits there,
// a function for `toString`, which a read typed as the fields' values cannot
// hold, so a name every object inherits stops; any other is `undefined`.
static const char *const inherited_keys[] = {
    "constructor", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable",
    "toLocaleString", "toString", "valueOf", "__proto__", "__defineGetter__",
    "__defineSetter__", "__lookupGetter__", "__lookupSetter__",
};

void ts_layout_key_absent(TsString *key);
void ts_layout_key_absent(TsString *key) {
  const char *bytes = tsi_bytes(key);
  size_t len = (size_t)key->len;
  for (size_t i = 0; i < sizeof inherited_keys / sizeof *inherited_keys; i++) {
    if (strlen(inherited_keys[i]) == len && memcmp(inherited_keys[i], bytes, len) == 0) {
      char text[200];
      snprintf(text, sizeof text,
               "`%s` is a member every object inherits, and this read by a key held at "
               "run time answers only the object's own fields",
               inherited_keys[i]);
      tsi_throw_named("TypeError", text);
    }
  }
}

// A `Function` called with fewer arguments than the function behind it takes.
//
// `Function` is every function, so what a call passes and what the body was
// compiled for are only checked here. node hands the body `undefined` and
// lets it coerce; a body compiled for `(a: string, b: string)` has no
// representation for one, so passing the type's zero would read a null
// pointer as a string. A parameter whose type admits `undefined` takes it,
// and this is what is left.
__attribute__((cold)) _Noreturn void ts_fn_missing_arg(void) {
  tsi_throw_named("TypeError",
                  "this `Function` was called with fewer arguments than the "
                  "function behind it takes, and the parameter left off has a "
                  "type that `undefined` is not one of");
}

TsMap *ts_unknown_record(void *u) {
  TsMap *m = (TsMap *)((uintptr_t)u & ~(uintptr_t)7);
  // A table of values an `unknown` has a shape for keeps its own slots, and
  // once one can reach an `unknown` the compiler reads every record of
  // `unknown`s by asking the table what they are (`records_widened`).
  if (!m || !tsi_map_vops(m) || !ts_map_values_boxable(m)) tsi_unknown_record_check(m);
  ts_map_dup(m);
  return m;
}

// `ada` is what links libstdc++ now, and a program that uses a URL gets the
// C++ personality with it, whose terminate path demangles the type name of an
// uncaught exception. That drags the whole demangler in behind it: ninety
// kilobytes and fifty page faults for a name no program here has. Nothing this
// compiler throws is a C++ exception, and a foreign one is caught by the
// catch-all `emit.rs` writes, so the handler that would print such a name is
// not reachable. Defining the entry point here resolves the reference without
// pulling the archive member in.
//
// A program that mentions no URL reaches none of this: its landing pads name
// `tsi_personality` and it links no C++ at all.
char *__cxa_demangle(const char *name, char *buf, size_t *len, int *status);
char *__cxa_demangle(const char *name, char *buf, size_t *len, int *status) {
  (void)name;
  (void)buf;
  (void)len;
  // -1 is "a memory allocation failure occurred", which is what a caller
  // checks before using the result. Every caller falls back to the raw name.
  if (status) *status = -1;
  return NULL;
}

void *ts_alloc(int64_t size) {
  char *raw = tsi_bump_k((size_t)size + TS_HDR, TS_K_OBJECT);
  memset(raw, 0, (size_t)size + TS_HDR);
  TsHeader *h = ts_header(raw + TS_HDR);
  h->rc = 1;
  h->kind = TS_OBJ_PLAIN;
  return raw + TS_HDR;
}

// The same block with its payload left alone, for a caller that writes every
// byte of it before anything reads one.
//
// A union's cell is that caller: it stores its member and its tag immediately,
// so zeroing the eight bytes first is a write nothing reads. It is one call
// per union a program builds, which is the whole of what a union costs over a
// value an engine would have tagged in a register.
void *ts_alloc_raw(int64_t size, int32_t kind) {
  char *raw = tsi_bump_k((size_t)size + TS_HDR, TS_K_OBJECT);
  TsHeader *h = ts_header(raw + TS_HDR);
  h->rc = 1;
  h->kind = kind;
  return raw + TS_HDR;
}

// Shared-RC atomic dup slow path split out of `ts_obj_dup` so inlined retain
// sites only emit the thread-local fast increment (~14 B instead of ~31 B).
static __attribute__((noinline, cold)) void obj_dup_shared(TsHeader *h) {
  __atomic_fetch_sub(&h->rc, 1, __ATOMIC_RELAXED);
}

void ts_obj_dup(void *p) {
  tsi_stat_rc(TS_RCS_OBJ, TS_RCS_DUP);
  if (!p) {
    tsi_stat_rc(TS_RCS_OBJ, TS_RCS_INERT);
    return;
  }
  TsHeader *h = ts_header(p);
  // Persistent first and the kind after, which is the order this always had
  // and is not a detail: a value the emitter wrote into read-only memory
  // carries a count of zero and a kind of its own, and asking about the kind
  // before the count refused every one of them.
  //
  // The poisoned-block case is still caught. `--rc-check` fills a freed block
  // with 0xDD, which is not zero, so it falls through to the kind check rather
  // than into the count.
  int32_t n = tsi_rc_read(&h->rc);
  if (n == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_OBJ, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if ((h->kind & TS_KIND_MASK) != TS_OBJ_PLAIN &&
      (h->kind & TS_KIND_MASK) != TS_OBJ_DESC &&
      (h->kind & TS_KIND_MASK) != TS_OBJ_IFACE)
    rc_fail("dup of an object with a corrupt kind, probably already freed", p);
#endif
  if (__builtin_expect(n > 0, 1)) {
    h->rc = n + 1;
    return;
  }
  obj_dup_shared(h);
}

/// Drops one reference and answers whether that was the last one. The fields a
/// layout has to release before it goes back are emitted by the compiler,
/// which knows them; only the count lives here.
int32_t ts_obj_release(void *p) {
  tsi_stat_rc(TS_RCS_OBJ, TS_RCS_DROP);
  if (!p) {
    tsi_stat_rc(TS_RCS_OBJ, TS_RCS_INERT);
    return 0;
  }
  TsHeader *h = ts_header(p);
  int32_t n = tsi_rc_read(&h->rc);
  if (n == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_OBJ, TS_RCS_INERT);
    return 0;
  }
#ifdef TS_RC_CHECK
  if ((h->kind & TS_KIND_MASK) != TS_OBJ_PLAIN &&
      (h->kind & TS_KIND_MASK) != TS_OBJ_DESC &&
      (h->kind & TS_KIND_MASK) != TS_OBJ_IFACE)
    rc_fail("drop of an object with a corrupt kind, probably already freed", p);
#endif
  int32_t dead = tsi_rc_release_read(&h->rc, n);
  if (dead) tsi_stat_rc(TS_RCS_OBJ, TS_RCS_FREED);
  return dead;
}

// A method read `this` through a view its object has no table for, which
// is a value of a layout the program never wrote into that type, or no
// object at all: `undefined` calling a method off its object.
__attribute__((cold)) [[noreturn]] void ts_view_missing(void *p) {
  if (!p) tsi_throw_named("TypeError", "Cannot read properties of undefined");
  tsi_throw_named("TypeError", "this object has no view of the type its method reads it as");
}

// Hand a value to the threads, one layout at a time.
//
// The *walk* is the emitter's, for the reason the structured clone's is: it is
// the fields of a layout and their types, and the compiler is the side that
// knows them. What is here is the mark, and the mark is the count itself.
//
// That is what makes this need no memo where the clone needs one. Sharing is
// one way and never undone, so a count that is already negative has been
// walked: a value that reaches itself stops on its second visit, and a value
// two fields hold is shared once. A persistent count answers the same and for
// a stronger reason, what the emitter wrote into read-only memory holding
// nothing that is not also there.
//
// Two spellings because the count lives in two places. A value the compiler
// laid out carries it in the eight bytes before the pointer; one the runtime
// laid out carries it as its first field.
static int32_t share_rc(int32_t *rc) {
  int32_t n = tsi_rc_read(rc);
  if (n <= 0) return 1;
  __atomic_store_n(rc, -n, __ATOMIC_RELEASE);
  return 0;
}

int32_t ts_share_mark(void *p) {
  if (!p) return 1;
  return share_rc(&ts_header(p)->rc);
}

int32_t ts_share_head(void *p) {
  if (!p) return 1;
  return share_rc(&((TsCounted *)p)->rc);
}


// The one call a caller outside the emitted walks makes. A trampoline because
// the walk is a symbol the emitter wrote and the MIR has no way to call one
// through an address of its own.
void ts_share_value(void *p, void (*f)(void *)) {
  if (p && f) f(p);
}

static int32_t error_props_active = 0;
static void error_props_forget(void *err);

void ts_free(void *p, int64_t size) {
  if (!p) return;
  if (__builtin_expect(__atomic_load_n(&error_props_active, __ATOMIC_RELAXED) != 0, 0))
    error_props_forget(p);
  tsi_bump_free((char *)p - TS_HDR, (size_t)size + TS_HDR);
}

// A region: objects built together and dropped together, which the compiler
// proved nothing outside the region's scope can reach. Each is bumped out of
// a block with a count of zero, so every count operation on it is the
// persistent no-op and the collector never sees one, cycles among them
// included. Freeing the region runs the finalizers its members registered,
// which release what they hold outside it, and gives the blocks back whole.
//
// A block starts with the next block, its own size and the region it is
// part of, then the bytes. The region's own bookkeeping sits at the front of
// its first block. Blocks are aligned to their size, so a member finds its
// region from its own address: a member's header is always in the first
// block-sized stretch of its block, a block bigger than that holding one
// allocation at its front.
#define TS_REGION_BLOCK ((size_t)64 << 10)
#define TS_REGION_HEAD (4 * sizeof(void *))

typedef struct TsRegion {
  char *bump;
  char *limit;
  char *blocks;
  TsRegionFin *fin_cur;
  TsRegionFin *fin_end;
  TsRegionFin *fins;
} TsRegion;

static void region_set_size(char *b, size_t n) { memcpy(b + sizeof(void *), &n, sizeof n); }

static char *region_block(size_t n) {
  if (n == TS_REGION_BLOCK) {
    TsArena *a = the_arena();
    char *b = a->region_blocks;
    if (b) {
      a->region_blocks = ts_load_ptr(b);
      tsi_stat_req_k(n, TS_K_MISC);
      return b;
    }
  }
  size_t whole = (n + TS_REGION_BLOCK - 1) & ~(TS_REGION_BLOCK - 1);
  char *b = aligned_alloc(TS_REGION_BLOCK, whole);
  if (!b) {
    fputs("ferrits: out of memory\n", stderr);
    exit(1);
  }
  tsi_stat_reserve(n);
  tsi_stat_req_k(n, TS_K_MISC);
  return b;
}

static void region_set_owner(char *b, void *r) { ts_store_ptr(b + 2 * sizeof(void *), r); }

void *tsi_region_of(const void *member) {
  const char *b = (const char *)((uintptr_t)member & ~(uintptr_t)(TS_REGION_BLOCK - 1));
  return ts_load_ptr(b + 2 * sizeof(void *));
}

void *ts_region_new(void) {
  char *b = region_block(TS_REGION_BLOCK);
  ts_store_ptr(b, NULL);
  region_set_size(b, TS_REGION_BLOCK);
  TsRegion *r = (TsRegion *)(void *)(b + TS_REGION_HEAD);
  region_set_owner(b, r);
  r->blocks = b;
  r->bump = b + TS_REGION_HEAD + TS_ROUND(sizeof(TsRegion));
  r->limit = b + TS_REGION_BLOCK;
  TsArena *a = the_arena();
  if (a->region_fins) {
    r->fins = a->region_fins;
    r->fin_cur = r->fins;
    r->fin_end = r->fins + a->region_fins_cap;
    a->region_fins = NULL;
    a->region_fins_cap = 0;
  } else {
    r->fins = NULL;
    r->fin_cur = NULL;
    r->fin_end = NULL;
  }
  return r;
}

__attribute__((noinline, cold)) static void region_grow(TsRegion *r, size_t n) {
  size_t size = n + TS_REGION_HEAD > TS_REGION_BLOCK ? n + TS_REGION_HEAD : TS_REGION_BLOCK;
  char *b = region_block(size);
  region_set_size(b, size);
  region_set_owner(b, r);
  ts_store_ptr(b, r->blocks);
  r->blocks = b;
  r->bump = b + TS_REGION_HEAD;
  r->limit = b + size;
}

void *ts_region_alloc(void *region, int64_t size) {
  TsRegion *r = region;
  size_t n = TS_ROUND((size_t)size + TS_HDR);
  if (__builtin_expect(n > (size_t)(r->limit - r->bump), 0)) region_grow(r, n);
  char *raw = r->bump;
  r->bump = raw + n;
  memset(raw, 0, n);
  TsHeader *h = ts_header(raw + TS_HDR);
  h->rc = TS_RC_PERSISTENT;
  h->kind = TS_OBJ_PLAIN;
  return raw + TS_HDR;
}

void *tsi_region_raw(void *region, size_t size) {
  TsRegion *r = region;
  size_t n = TS_ROUND(size);
  if (__builtin_expect(n > (size_t)(r->limit - r->bump), 0)) region_grow(r, n);
  char *raw = r->bump;
  r->bump = raw + n;
  return raw;
}

void *tsi_region_realloc_raw(void *region, void *old, size_t old_cap_bytes, size_t used_bytes, size_t new_bytes) {
  TsRegion *r = region;
  const size_t old_round = TS_ROUND(old_cap_bytes);
  const size_t new_round = TS_ROUND(new_bytes);
  if (old && (char *)old + old_round == r->bump && (size_t)(r->limit - r->bump) >= new_round - old_round) {
    r->bump += new_round - old_round;
    return old;
  }
  char *d = tsi_region_raw(r, new_bytes);
  if (used_bytes) {
    if (used_bytes <= 256 && ((used_bytes | (uintptr_t)d | (uintptr_t)old) & 7u) == 0) {
      uint64_t *dst = (uint64_t *)(void *)d;
      const uint64_t *src = (const uint64_t *)old;
      for (size_t i = 0, words = used_bytes >> 3; i < words; i++) dst[i] = src[i];
    } else {
      memcpy(d, old, used_bytes);
    }
  }
  return d;
}

__attribute__((noinline, cold)) static TsRegionFin *region_adopt_grow(TsRegion *r) {
  const size_t len = (size_t)(r->fin_cur - r->fins);
  const size_t old_cap = (size_t)(r->fin_end - r->fins);
  const size_t cap = old_cap ? old_cap * 2 : 16;
  TsRegionFin *fins = realloc(r->fins, cap * sizeof(TsRegionFin));
  if (!fins) {
    fputs("ferrits: out of memory\n", stderr);
    exit(1);
  }
  r->fins = fins;
  r->fin_cur = fins + len;
  r->fin_end = fins + cap;
  return r->fin_cur;
}

// A member whose fields may hold something outside the region, or whose
// payload is its own allocation, says so here, and the region's free runs
// `fin` on it before the blocks go.
void ts_region_adopt(void *region, void *obj, void (*fin)(void *)) {
  TsRegion *r = region;
  TsRegionFin *p = r->fin_cur;
  if (__builtin_expect(p == r->fin_end, 0)) p = region_adopt_grow(r);
  p->obj = obj;
  p->fin = fin;
  r->fin_cur = p + 1;
}

// A region has one owner, the local that made it, so taking a second
// reference is the compiler's mistake rather than the program's.
void ts_region_dup(void *region) {
  if (!region) return;
  fputs("ferrits: a region was shared\n", stderr);
  abort();
}

void ts_region_reset(void *region) {
  if (!region) return;
  TsRegion *r = region;
  if (r->fin_cur != r->fins) {
    for (TsRegionFin *p = r->fin_cur; p > r->fins;) {
      --p;
      p->fin(p->obj);
    }
    r->fin_cur = r->fins;
  }
  char *base = (char *)r - TS_REGION_HEAD;
  char *b = r->blocks;
  if (b != base) {
    TsArena *a = the_arena();
    while (b && b != base) {
      char *next = ts_load_ptr(b);
      size_t size;
      memcpy(&size, b + sizeof(void *), sizeof size);
      tsi_stat_release(size);
      if (size == TS_REGION_BLOCK) {
        ts_store_ptr(b, a->region_blocks);
        a->region_blocks = b;
      } else {
        free(b);
      }
      b = next;
    }
    r->blocks = base;
    ts_store_ptr(base, NULL);
  }
  r->bump = base + TS_REGION_HEAD + TS_ROUND(sizeof(TsRegion));
  r->limit = base + TS_REGION_BLOCK;
}

void ts_region_free(void *region) {
  if (!region) return;
  TsRegion *r = region;
  if (r->fin_cur != r->fins) {
    for (TsRegionFin *p = r->fin_cur; p > r->fins;) {
      --p;
      p->fin(p->obj);
    }
  }
  TsArena *a = the_arena();
  if (r->fins) {
#if !defined(TSI_ASAN)
    const size_t cap = (size_t)(r->fin_end - r->fins);
    if (!a->region_fins && cap <= 65536) {
      a->region_fins = r->fins;
      a->region_fins_cap = cap;
    } else
#endif
    {
      free(r->fins);
    }
  }
  char *b = r->blocks;
  while (b) {
    char *next = ts_load_ptr(b);
    size_t size;
    memcpy(&size, b + sizeof(void *), sizeof size);
    tsi_stat_release(size);
    if (size == TS_REGION_BLOCK) {
      ts_store_ptr(b, a->region_blocks);
      a->region_blocks = b;
    } else {
      free(b);
    }
    b = next;
  }
}


// Closure environments and boxed cells are counted like any other object; the
// compiler emits their layout and only the count lives here.
//
// The two extra arms are the collector's, and only a closure the compiler
// marked takes either: a release that did not reach zero is the only way a
// cycle running through a captured environment becomes garbage, and a block
// the collector may be holding goes back through it rather than here.
#define TS_FN_PROP_IC_SIZE 8

typedef struct {
  TsString *key;
  uint64_t epoch;
  int64_t slot;
  void *target;
  const TsElemOps *ops;
  TsPropertyGet get;
  TsPropertyHas has;
} FnPropIcEntry;

typedef struct {
  FnPropIcEntry ic[TS_FN_PROP_IC_SIZE];
  TsMap *own;
  void *value;
  const TsElemOps *ops;
  TsPropertyGet get;
  TsPropertyHas has;
  TsStaticPropGet static_get;
  TsStaticPropHas static_has;
  int32_t prototype_set;
  int32_t has_proto_val;
  TsString *proto_key;
  void *proto_val;
  uint8_t ic_next;
  uint8_t own_non_empty;
  uint64_t leaf_epoch;
  void *leaf_target;
  TsPropertyGet leaf_get;
  TsPropertyHas leaf_has;
} ObjectProperties;

uint64_t tsi_dyn_fn_prop_epoch = 1;

static inline void fn_proto_bump_epoch(void) {
  __atomic_fetch_add(&tsi_dyn_fn_prop_epoch, 1, __ATOMIC_RELAXED);
}

void tsi_fn_proto_bump_epoch(void) { fn_proto_bump_epoch(); }

extern int32_t tsi_map_seal_proto_chain(void *p);
#define TS_TRACE_EPOCH_MUTABLE 2u
static inline int plain_seal_for_fn_proto(void *obj, const TsElemOps *ops);
void *ts_map_property_get(void *value, TsString *name, int64_t argc);
void *ts_function_property_get(void *value, TsString *name, int64_t argc);

// Certify that a closure `p` is safe to cache by pointer + `tsi_dyn_fn_prop_epoch`
// in a per-site view-unbox or unknown-sum IC:
// - Single-threaded only (`!tsi_threads_started`).
// - No ABA: either persistent (`rc == 0`) or carries `properties != NULL`
//   (whose `function_properties_drop` unconditionally bumps `tsi_dyn_fn_prop_epoch`).
// - Prototype chain is epoch-guarded: closure links bump epoch on write,
//   `TsMap` chains are sealed via `tsi_map_seal_proto_chain`, and any plain
//   leaf must be `TS_TRACE_IMMUTABLE`.
int32_t tsi_fn_proto_seal_ic(void *p);
int32_t tsi_fn_proto_seal_ic(void *p) {
  if (!p || p == tsi_null) return 0;
  if (__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED)) return 0;
  TsClosureRef *c = (TsClosureRef *)p;
  if (c->identity != NULL) return 0;
  const int32_t rc = tsi_rc_read(&ts_header(c)->rc);
  if (rc != TS_RC_PERSISTENT && c->properties == NULL) return 0;
  TsClosureRef *cur = c;
  for (int hop = 0; hop < 16; hop++) {
    ObjectProperties *props = cur->properties;
    if (!props || !props->prototype_set) return 1;
    if (props->get == ts_function_property_get) {
      if (!props->value) return 1;
      cur = (TsClosureRef *)props->value;
      continue;
    }
    if (props->get == ts_map_property_get && props->value != NULL) {
      return tsi_map_seal_proto_chain(props->value);
    }
    if (plain_seal_for_fn_proto(props->value, props->ops)) return 1;
    return 0;
  }
  return 0;
}

__attribute__((noinline, cold)) static void function_properties_drop(TsClosureRef *closure, int cyclic) {
  ObjectProperties *prototype = closure->properties;
  if (!prototype) return;
  closure->properties = NULL;
  fn_proto_bump_epoch();
  for (int i = 0; i < TS_FN_PROP_IC_SIZE; i++) {
    if (prototype->ic[i].key) ts_str_drop(prototype->ic[i].key);
  }
  if (!cyclic || !tsi_doomed((TsCounted *)prototype->own)) ts_map_drop(prototype->own);
  if (prototype->ops && prototype->ops->drop &&
      (!cyclic || !tsi_doomed(tsi_child_of(prototype->value, prototype->ops->child))))
    prototype->ops->drop(prototype->value);
  ts_free(prototype, sizeof(*prototype));
}

void *ts_function_property_prototype_child(void *value) {
  ObjectProperties *prototype = ((TsClosureRef *)value)->properties;
  return prototype && prototype->ops
      ? tsi_child_of(prototype->value, prototype->ops->child) : NULL;
}

void *ts_function_property_map_child(void *value) {
  ObjectProperties *properties = ((TsClosureRef *)value)->properties;
  return properties ? properties->own : NULL;
}

static void family_forget(TsClosureRef *c);

// What a closure the collector proved unreachable lets go of. Its slot in a
// family's environment goes as well: a function that held itself through a
// property is collected while its family lives on.
void ts_function_property_release_white(void *value) {
  TsClosureRef *c = value;
  family_forget(value);
  // The environment is let go of unless it is doomed with the closure: one
  // still alive, or old during a young collection, is still owed the
  // reference.
  if (c->env && c->edrop && !tsi_doomed(tsi_child_of(c->env, TS_CHILD_OBJECT))) c->edrop(c->env);
  if (__builtin_expect(c->properties != NULL, 0)) function_properties_drop(value, 1);
}

// A family: the functions declared in one body that name one another, over
// one environment.
//
// Each of them reaches the others through that environment, so it cannot
// hold them: a closure holding an environment holding the closure is a cycle
// counting never frees. What it holds instead is where each one is while one
// exists, unowned, so that two reads of one function are one object with one
// identity and one set of properties. The environment starts with its own
// release, then a slot a member, then this function's own address, which is
// what ends them and is what `crates/ferrits/src/mir.rs` calls `FAMILY_HEAD`.
void ts_family_env_drop(void *env) {
  void (*release)(void *) = (void (*)(void *))((void **)env)[0];
  release(env);
}

__attribute__((noinline, cold)) static void family_forget_slow(TsClosureRef *c) {
  for (void **slot = (void **)c->env + 1; *slot != (void *)ts_family_env_drop; slot++) {
    if (*slot == c) {
      *slot = NULL;
      return;
    }
  }
}

// A member that is going, taken out of its slot: the slot is not a reference,
// so nothing else says the closure it names has gone.
static inline void family_forget(TsClosureRef *c) {
  if (__builtin_expect(c->edrop == ts_family_env_drop && c->env != NULL, 0))
    family_forget_slow(c);
}

// One of a family's functions as a value, counted: the closure its slot
// holds, or a new one over the environment where none is live. A new one
// takes a reference to the environment, as every member does.
void *ts_closure_member(void *env, int32_t slot, void *code, int64_t prototype,
                        int32_t kind) {
  void **held = (void **)env + slot;
  if (*held) {
    ts_obj_dup(*held);
    return *held;
  }
  TsClosureRef *c = ts_alloc(sizeof(TsClosureRef));
  if (kind) ts_header(c)->kind = kind;
  ts_obj_dup(env);
  c->code = code;
  c->env = env;
  c->edrop = ts_family_env_drop;
  c->identity = NULL;
  c->properties = NULL;
  c->prototype_desc = (int32_t)prototype;
  c->sig_desc = -1;
  *held = c;
  return c;
}

void tsi_closure_maybe_buffer(void *p) {
  TsClosureRef *cur = (TsClosureRef *)p;
  for (int hop = 0; hop < 4; hop++) {
    if (cur->properties != NULL) break;
    if (cur->env == NULL) {
      if (cur == (TsClosureRef *)p) {
        TsHeader *ph = ts_header(p);
        ph->kind = (int32_t)((uint32_t)ph->kind & ~TS_TRACED);
      }
      return;
    }
    TsHeader *eh = ts_header(cur->env);
    if ((((uint32_t)eh->kind & TS_TRACED) == 0) && tsi_rc_read(&eh->rc) >= 0) return;
    if (cur->edrop == ts_closure_drop) {
      cur = (TsClosureRef *)cur->env;
      continue;
    }
    break;
  }
  tsi_cycle_candidate(tsi_child_of(p, TS_CHILD_OBJECT));
}

void ts_closure_drop(void *p) {
  while (p) {
    TsHeader *h = ts_header(p);
#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
    const int32_t rc = tsi_rc_read(&h->rc);
    if (rc == TS_RC_PERSISTENT) return;
    if (__builtin_expect(rc > 0, 1)) {
      const uint32_t kind = (uint32_t)h->kind;
      if (__builtin_expect(rc == 1, 1)) {
        TsClosureRef *c = p;
        if (__builtin_expect((kind & TS_BUFFERED) == 0 && c->properties == NULL, 1)) {
          h->rc = 0;
          void (*edrop)(void *) = c->edrop;
          void *env = c->env;
          if (__builtin_expect(edrop == ts_family_env_drop && env != NULL, 0))
            family_forget_slow(c);
          ts_free(p, (int64_t)sizeof(TsClosureRef));
          if (edrop == ts_closure_drop) {
            p = env;
            continue;
          }
          if (edrop) edrop(env);
          return;
        }
      } else {
        h->rc = rc - 1;
        if (__builtin_expect((kind & (TS_TRACED | TS_BUFFERED)) == TS_TRACED, 0))
          tsi_closure_maybe_buffer(p);
        return;
      }
    }
#endif
    if (!ts_obj_release(p)) {
      if (((uint32_t)h->kind & (TS_TRACED | TS_BUFFERED)) == TS_TRACED && tsi_rc_read(&h->rc) > 0)
        tsi_closure_maybe_buffer(p);
      return;
    }
    TsClosureRef *c = p;
    void (*edrop)(void *) = c->edrop;
    void *env = c->env;
    if (edrop && edrop == ts_family_env_drop && env != NULL) family_forget_slow(c);
    if (__builtin_expect(c->properties != NULL, 0)) function_properties_drop(c, 0);
    if ((uint32_t)h->kind & TS_BUFFERED) tsi_cycle_free(tsi_child_of(p, TS_CHILD_OBJECT));
    else ts_free(p, (int64_t)sizeof(TsClosureRef));
    if (edrop == ts_closure_drop) {
      p = env;
      continue;
    }
    if (edrop) edrop(env);
    return;
  }
}

// An array of functions is one the collector can walk: a closure is a block
// the compiler allocated, so its count is the eight bytes in front of it.
// Whether the walk follows a particular one is the closure's own to say, and
// `release_white` asks each element exactly that.
TS_ELEM_OPS_CHILD(ts_elem_closure, void, ts_obj_dup, ts_closure_drop, TSI_ANY_NONE,
                  TS_CHILD_OBJECT);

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
// The value a witness carries. A witness that is not there carries nothing,
// which is the null the caller compares against.
static inline int plain_is_closure(uint32_t kind) {
  const int32_t lid = TS_KIND_TAG(kind);
  return lid >= 0 && lid < tsi_layout_to_desc_count && tsi_layout_to_desc[lid] == -2;
}

void *ts_iface_identity(void *p) {
  if (!p || p == tsi_null) return p;
  const uint32_t kind = (uint32_t)ts_header(p)->kind;
  const uint32_t tag = kind & TS_KIND_MASK;
  if (tag == TS_OBJ_PLAIN) {
    if (plain_is_closure(kind)) return ts_closure_identity(p);
    return p;
  }
  if (tag == TS_OBJ_DESC) {
    int64_t id;
    void *bare;
    desc_parts(p, &id, &bare);
    return tsi_desc_identity(bare, id);
  }
  TsIface *w = p;
  void *(*identity)(void *) = (void *(*)(void *))w->vt[1];
  return identity ? identity(w->data) : w->data;
}

void *ts_unknown_identity(void *p) {
  if (!p || p == tsi_null) return p;
  uintptr_t w = (uintptr_t)p;
  int kind = tsi_unknown_slot[w & 7];
  void *bare = (void *)(w & ~(uintptr_t)7);
  if (kind == TSI_UNK_DESC) {
    int64_t id;
    desc_parts(bare, &id, &bare);
    return tsi_desc_identity(bare, id);
  }
  if (kind == TSI_UNK_REC || kind == TSI_UNK_ARR) return bare;
  return p;
}

// Return an owned tagged value through the receiver's normal conversion.
void *ts_iface_value(void *p) {
  if (!p || p == tsi_null) return p;
  const uint32_t tag = (uint32_t)ts_header(p)->kind & TS_KIND_MASK;
  if (tag == TS_OBJ_PLAIN) {
    ts_obj_dup(p);
    return tsi_unknown(p, TSI_UNK_DESC);
  }
  if (tag == TS_OBJ_DESC) return tsi_iface_desc_to_unknown(p);
  TsIface *w = p;
  void *(*value)(void *, int64_t) = (void *(*)(void *, int64_t))w->vt[2];
  return value(w->data, 0);
}

int32_t ts_iface_is_wrapped(void *p) {
  if (!p || p == tsi_null) return 0;
  const uint32_t tag = (uint32_t)ts_header(p)->kind & TS_KIND_MASK;
  if (tag == TS_OBJ_PLAIN) return 0;
  if (tag == TS_OBJ_DESC) return tsi_iface_desc_is_wrapped(p);
  TsIface *w = p;
  return w->vt[1] == (void *)ts_unknown_identity ? 1 : 0;
}

// Whether `val` (read through `child`'s `TS_CHILD_*` encoding) can participate
// in a collectable cycle now or after future mutation. Unwraps `TS_OBJ_IFACE`
// (requiring `TS_TRACED` on the witness) and `TS_OBJ_DESC` up to depth 4 and
// delegates `TS_OBJ_PLAIN` to `tsi_plain_may_cycle`.
static inline int val_may_cycle_child(void *val, int32_t child) {
  for (int depth = 0; depth < 4; depth++) {
    if (!val || val == tsi_null || child == TS_CHILD_NONE) return 0;
    if ((child & 3) == TS_CHILD_TAGGED && !tsi_num_is_cell(val)) return 0;
    TsCounted *c = tsi_child_of(val, child);
    if (!c || tsi_rc_read(&c->rc) <= 0) return 0;
    const uint32_t kind = (uint32_t)c->kind;
    const uint32_t tag = kind & TS_KIND_MASK;
    if (tag == TS_OBJ_IFACE) {
      if (!(kind & TS_TRACED)) return 0;
      const TsIface *w = (const TsIface *)(const void *)((const char *)c + TS_HDR);
      const TsElemOps *ops = (const TsElemOps *)w->vt[0];
      if (!ops || ops->child == TS_CHILD_NONE) return 0;
      val = w->data;
      child = ops->child;
      continue;
    }
    if (tag == TS_OBJ_DESC) {
      const char *box = (const char *)c + TS_HDR;
      int64_t id;
      void *held;
      memcpy(&id, box, sizeof id);
      memcpy(&held, box + 8, sizeof held);
      const TsElemOps *ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      if (!ops || ops->child == TS_CHILD_NONE) return 0;
      val = held;
      child = ops->child;
      continue;
    }
    if (kind & TS_TRACED) return 1;
    if (tag == TS_OBJ_MAP) return 1;
    if (tag == TS_OBJ_PLAIN) {
      if (plain_is_closure(kind)) {
        const TsClosureRef *cl = (const TsClosureRef *)(const void *)((const char *)c + TS_HDR);
        if (cl->properties == NULL && cl->edrop == ts_closure_drop && cl->identity != NULL) {
          val = cl->env;
          child = TS_CHILD_OBJECT;
          continue;
        }
      }
      return tsi_plain_may_cycle(kind);
    }
    return tsi_traceable(c);
  }
  return 1;
}

// Whether a `TS_OBJ_PLAIN` object currently participates in a traceable graph.
// `cycle.c` never traces a `TS_OBJ_PLAIN` whose `TS_TRACED` bit is clear
// (`layout_of` returns NULL), so an untraced plain object always has out-degree
// zero in the cycle graph right now. If a mutable lazy layout or closure is
// later mutated to close a cycle, its barrier sets `TS_TRACED` before the last
// external root can be dropped, and the `TsIface` keeps its own `TS_TRACED`
// bit intact.
static inline int plain_currently_traced(uint32_t kind) {
  return (kind & TS_TRACED) != 0;
}

// Whether an untraced `TS_OBJ_PLAIN` object can never acquire `TS_TRACED` in
// the future: either it has no trace-table entry (`id >= tsi_trace_count` or
// both `release` and `trace` are NULL) or its entry carries `TS_TRACE_IMMUTABLE`.
static inline int plain_cannot_acquire_traced(uint32_t kind) {
  if (kind & TS_TRACED) return 0;
  const int32_t id = TS_KIND_TAG(kind);
  if (id < 0 || id >= tsi_trace_count) return 1;
  const TsTraceEntry *e = &tsi_trace_table[id];
  if (e->release == NULL && e->trace == NULL) return 1;
  return (e->flags & TS_TRACE_IMMUTABLE) != 0;
}

// Like `val_may_cycle_child`, for drop-time `TsIface` candidate buffering:
// unwraps `TsIface` / `TsDesc` wrappers up to depth 4 and returns 0 when the
// wrapped `TS_OBJ_PLAIN` does not currently have `TS_TRACED` set.
static inline int val_currently_may_cycle_child(void *val, int32_t child) {
  for (int depth = 0; depth < 4; depth++) {
    if (!val || val == tsi_null || child == TS_CHILD_NONE) return 0;
    if ((child & 3) == TS_CHILD_TAGGED && !tsi_num_is_cell(val)) return 0;
    TsCounted *c = tsi_child_of(val, child);
    if (!c || tsi_rc_read(&c->rc) <= 0) return 0;
    const uint32_t kind = (uint32_t)c->kind;
    const uint32_t tag = kind & TS_KIND_MASK;
    if (tag == TS_OBJ_IFACE) {
      if (!(kind & TS_TRACED)) return 0;
      const TsIface *w = (const TsIface *)(const void *)((const char *)c + TS_HDR);
      const TsElemOps *ops = (const TsElemOps *)w->vt[0];
      if (!ops || ops->child == TS_CHILD_NONE) return 0;
      val = w->data;
      child = ops->child;
      continue;
    }
    if (tag == TS_OBJ_DESC) {
      const char *box = (const char *)c + TS_HDR;
      int64_t id;
      void *held;
      memcpy(&id, box, sizeof id);
      memcpy(&held, box + 8, sizeof held);
      const TsElemOps *ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      if (!ops || ops->child == TS_CHILD_NONE) return 0;
      val = held;
      child = ops->child;
      continue;
    }
    if (kind & TS_TRACED) return 1;
    if (tag == TS_OBJ_MAP) return 1;
    if (tag == TS_OBJ_PLAIN) return plain_currently_traced(kind);
    return tsi_traceable(c);
  }
  return 1;
}

// Inline `TS_CHILD_OBJECT` check for `iface_maybe_buffer`, unwrapping up to 4
// nested `TS_OBJ_IFACE` hops without an out-of-line call. Only clears
// `TS_TRACED` on `h` when the target can never acquire `TS_TRACED`
// (persistent/shared, untraced `TsIface`, or immutable/non-traceable
// `TS_OBJ_PLAIN`), leaving `TS_TRACED` intact for mutable lazy plain layouts
// and closures that are not currently traced.
static inline void iface_maybe_buffer_obj(TsCounted *h, void *cur) {
  for (int hop = 0; hop < 4; hop++) {
    const TsHeader *dh = ts_header(cur);
    if (tsi_rc_read(&dh->rc) <= 0) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    const uint32_t ck = (uint32_t)dh->kind;
    const uint32_t ctag = ck & TS_KIND_MASK;
    if (__builtin_expect(ctag == TS_OBJ_PLAIN, 1)) {
      if (plain_currently_traced(ck)) {
        tsi_cycle_candidate(h);
      } else if (plain_cannot_acquire_traced(ck)) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      }
      return;
    }
    if (ctag == TS_OBJ_IFACE) {
      if (!(ck & TS_TRACED)) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
        return;
      }
      const TsIface *w2 = (const TsIface *)cur;
      const TsElemOps *ops2 = w2->vt[0];
      if (!ops2 || ops2->child == TS_CHILD_NONE) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
        return;
      }
      void *next = w2->data;
      if (!next || next == tsi_null) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
        return;
      }
      if (ops2->child == TS_CHILD_OBJECT) {
        cur = next;
        continue;
      }
      if (val_currently_may_cycle_child(next, ops2->child)) {
        tsi_cycle_candidate(h);
      }
      return;
    }
    if (val_currently_may_cycle_child(cur, TS_CHILD_OBJECT)) {
      tsi_cycle_candidate(h);
    }
    return;
  }
  tsi_cycle_candidate(h);
}

// Called only when a thread-local `TsIface` with `rc > 0`, `TS_TRACED`, and
// `!TS_BUFFERED` has its count decremented. Clears `TS_TRACED` when `w->data`
// is an immutable scalar/no-child payload so subsequent drops exit immediately,
// and inlines the common `TS_CHILD_OBJECT` / `TS_CHILD_TAGGED` checks before
// falling back to `val_currently_may_cycle_child`.
static inline void iface_maybe_buffer(TsCounted *h, TsIface *w) {
  const TsElemOps *ops = w->vt[0];
  if (!ops || ops->child == TS_CHILD_NONE) {
    h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
    return;
  }
  void *data = w->data;
  if (!data || data == tsi_null) {
    h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
    return;
  }
  const int32_t child = ops->child;
  if (__builtin_expect(child == TS_CHILD_OBJECT, 1)) {
    iface_maybe_buffer_obj(h, data);
    return;
  }
  if ((child & 3) == TS_CHILD_TAGGED) {
    if (!tsi_num_is_cell(data)) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    const uintptr_t word = (uintptr_t)data;
    const int32_t sub = (child >> (2 + 2 * (word & 7u))) & 3;
    if (sub == TS_CHILD_NONE) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    void *bare = (void *)(word & ~(uintptr_t)7u);
    if (!bare) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    const TsCounted *c = sub == TS_CHILD_OBJECT
        ? (const TsCounted *)__builtin_assume_aligned((const char *)bare - TS_HDR, TS_HDR)
        : (const TsCounted *)bare;
    if (tsi_rc_read(&c->rc) <= 0) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    const uint32_t ck = (uint32_t)c->kind;
    const uint32_t ctag = ck & TS_KIND_MASK;
    if (ctag == TS_OBJ_PLAIN) {
      if (plain_currently_traced(ck)) {
        tsi_cycle_candidate(h);
      } else if (plain_cannot_acquire_traced(ck)) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      }
      return;
    }
    if (ctag == TS_OBJ_MAP) {
      tsi_cycle_candidate(h);
      return;
    }
    if (ctag == TS_OBJ_IFACE) {
      if (!(ck & TS_TRACED)) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
        return;
      }
      if (sub == TS_CHILD_OBJECT) {
        iface_maybe_buffer_obj(h, bare);
        return;
      }
    }
    if (val_currently_may_cycle_child(data, child)) {
      tsi_cycle_candidate(h);
    }
    return;
  }
  if (child == TS_CHILD_HEAD) {
    const TsCounted *c = (const TsCounted *)data;
    if (tsi_rc_read(&c->rc) <= 0) return;
    const uint32_t ck = (uint32_t)c->kind;
    if ((ck & TS_TRACED) || (ck & TS_KIND_MASK) == TS_OBJ_MAP) {
      tsi_cycle_candidate(h);
      return;
    }
  }
  if (val_currently_may_cycle_child(data, child)) {
    tsi_cycle_candidate(h);
  }
}

// Called from `ts.desc.boxed_drop` when a thread-local `TS_OBJ_DESC` box with
// `rc >= 1`, `TS_TRACED`, and `!TS_BUFFERED` has its count decremented. Because
// a `TS_OBJ_DESC` box is immutable once constructed, clears `TS_TRACED` whenever
// the wrapped payload can never participate in a collectable cycle (e.g. null,
// scalar, persistent `rc == 0` closures like `Scale`, untraced `TsIface`, or
// immutable/non-traceable `TS_OBJ_PLAIN`), skipping `tsi_cycle_candidate` on
// this and all subsequent drops. Leaves `TS_TRACED` intact (without buffering)
// when wrapping a mutable lazy `TS_OBJ_PLAIN` whose `TS_TRACED` bit is still
// clear, matching `iface_maybe_buffer`.
void tsi_desc_maybe_buffer(void *p) {
  if (!p || p == tsi_null) return;
  TsCounted *h = tsi_child_of(p, TS_CHILD_OBJECT);
  if (tsi_rc_read(&h->rc) <= 0) return;
  int64_t id;
  void *val;
  tsi_desc_unpack(p, &id, &val);
  const TsElemOps *ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
  if (!ops || ops->child == TS_CHILD_NONE) {
    h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
    return;
  }
  int32_t child = ops->child;
  for (int depth = 0; depth < 4; depth++) {
    if (!val || val == tsi_null || child == TS_CHILD_NONE) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    if ((child & 3) == TS_CHILD_TAGGED && !tsi_num_is_cell(val)) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    TsCounted *c = tsi_child_of(val, child);
    if (!c || tsi_rc_read(&c->rc) <= 0) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      return;
    }
    const uint32_t ck = (uint32_t)c->kind;
    const uint32_t ctag = ck & TS_KIND_MASK;
    if (ctag == TS_OBJ_PLAIN) {
      if (plain_currently_traced(ck)) {
        tsi_cycle_candidate(h);
      } else if (plain_cannot_acquire_traced(ck)) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
      }
      return;
    }
    if (ctag == TS_OBJ_IFACE) {
      if (!(ck & TS_TRACED)) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
        return;
      }
      const TsIface *w = (const TsIface *)(const void *)((const char *)c + TS_HDR);
      const TsElemOps *wops = (const TsElemOps *)w->vt[0];
      if (!wops || wops->child == TS_CHILD_NONE) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
        return;
      }
      val = w->data;
      child = wops->child;
      continue;
    }
    if (ctag == TS_OBJ_DESC) {
      const char *box = (const char *)c + TS_HDR;
      int64_t did;
      void *held;
      memcpy(&did, box, sizeof did);
      memcpy(&held, box + 8, sizeof held);
      const TsElemOps *dops = (did >= 0 && did < tsi_desc_count) ? tsi_desc_ops[did] : NULL;
      if (!dops || dops->child == TS_CHILD_NONE) {
        h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
        return;
      }
      val = held;
      child = dops->child;
      continue;
    }
    if ((ck & TS_TRACED) || ctag == TS_OBJ_MAP || tsi_traceable(c)) {
      tsi_cycle_candidate(h);
      return;
    }
    if (ctag != TS_OBJ_STREAM && ctag != TS_OBJ_WRITABLE && ctag != TS_OBJ_STREAM_WRAP) {
      h->kind = (int32_t)((uint32_t)h->kind & ~TS_TRACED);
    }
    return;
  }
  tsi_cycle_candidate(h);
}

void ts_iface_drop(void *p) {
  if (!p || p == tsi_null) return;
  TsCounted *h = tsi_child_of(p, TS_CHILD_OBJECT);
  const uint32_t kind = (uint32_t)h->kind;
  const uint32_t tag = kind & TS_KIND_MASK;
  if (tag == TS_OBJ_PLAIN) {
#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
    const int32_t rc = tsi_rc_read(&h->rc);
    if (rc == TS_RC_PERSISTENT) return;
    if (__builtin_expect(rc > 1, 1)) {
      h->rc = rc - 1;
      if (__builtin_expect((kind & (TS_TRACED | TS_BUFFERED)) == TS_TRACED, 0)) {
        if (plain_is_closure(kind)) tsi_closure_maybe_buffer(p);
        else tsi_cycle_candidate(h);
      }
      return;
    }
#endif
    tsi_plain_drop(p);
    return;
  }
  if (tag == TS_OBJ_DESC) {
    tsi_desc_boxed_drop(p);
    return;
  }
  TsIface *w = p;
#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
  const int32_t rc = tsi_rc_read(&h->rc);
  if (rc == TS_RC_PERSISTENT) return;
  if (__builtin_expect(rc == 1, 1)) {
    h->rc = 0;
    const TsElemOps *ops = w->vt[0];
    if (ops && ops->drop) ops->drop(w->data);
    if (__builtin_expect(((uint32_t)h->kind & TS_BUFFERED) != 0, 0)) tsi_cycle_free(h);
    else ts_free(p, (int64_t)sizeof(TsIface));
    return;
  }
  if (__builtin_expect(rc > 1, 1)) {
    h->rc = rc - 1;
    if (__builtin_expect(((uint32_t)h->kind & (TS_TRACED | TS_BUFFERED)) == TS_TRACED, 0)) {
      iface_maybe_buffer(h, w);
    }
    return;
  }
#endif
  if (!ts_obj_release(p)) {
    if (((uint32_t)h->kind & (TS_TRACED | TS_BUFFERED)) == TS_TRACED
        && tsi_rc_read(&h->rc) > 0) {
      iface_maybe_buffer(h, w);
    }
    return;
  }
  const TsElemOps *ops = w->vt[0];
  if (ops && ops->drop) ops->drop(w->data);
  if ((uint32_t)h->kind & TS_BUFFERED) tsi_cycle_free(h);
  else ts_free(p, (int64_t)sizeof(TsIface));
}

TS_ELEM_OPS_CHILD(ts_elem_iface, void, ts_obj_dup, ts_iface_drop, TSI_ANY_NONE,
                  TS_CHILD_OBJECT);

void *ts_closure_new(void *code, void *env) {
  TsClosureRef *c = ts_alloc(sizeof(TsClosureRef));
  c->code = code;
  c->env = env;
  c->edrop = NULL;
  c->identity = NULL;
  c->properties = NULL;
  c->prototype_desc = -1;
  c->sig_desc = -1;
  return c;
}

void *ts_closure_identity(void *p) {
  if (!p || p == tsi_null) return p;
  TsClosureRef *c = p;
  return c->identity ? c->identity : p;
}

// Which class a constructor value is: every class has one entry, so the code
// a value carries says which, through whatever adapter it arrived in.
int32_t ts_class_is(void *value, void *entry) {
  return ((TsClosureRef *)ts_closure_identity(value))->code == entry;
}

// The constructor a class extends, which its own keeps in the slot after the
// one naming itself. Borrowed: the environment holds the reference.
void *ts_class_base(void *value) {
  TsClosureRef *c = ts_closure_identity(value);
  return ((void **)c->env)[1];
}

// What JavaScript knows of a function's code: its name, its `length`, what
// the printer calls it, and for a class the class it extends. The program
// writes the table where it reads any of it, keyed by the code pointer a
// closure carries; a program that does not links these empty ones.
typedef struct {
  void *code;
  TsString *name;
  int64_t length;
  int64_t kind;
  TsString *base;
} TsFnMeta;

enum { FN_PLAIN, FN_ASYNC, FN_GENERATOR, FN_ASYNC_GENERATOR, FN_CLASS, FN_BOUND };

extern const TsFnMeta *ts_fn_meta_table;
extern int64_t ts_fn_meta_count;
__attribute__((weak)) const TsFnMeta *ts_fn_meta_table = NULL;
__attribute__((weak)) int64_t ts_fn_meta_count = 0;

static TsFnMeta *fn_meta_sorted;
static pthread_once_t fn_meta_once = PTHREAD_ONCE_INIT;

static int fn_meta_order(const void *a, const void *b) {
  const uintptr_t x = (uintptr_t)((const TsFnMeta *)a)->code, y = (uintptr_t)((const TsFnMeta *)b)->code;
  return x < y ? -1 : x > y;
}

static void fn_meta_sort(void) {
  if (!ts_fn_meta_count) return;
  fn_meta_sorted = malloc((size_t)ts_fn_meta_count * sizeof *fn_meta_sorted);
  if (!fn_meta_sorted) trap("out of memory reading a function's name");
  memcpy(fn_meta_sorted, ts_fn_meta_table, (size_t)ts_fn_meta_count * sizeof *fn_meta_sorted);
  qsort(fn_meta_sorted, (size_t)ts_fn_meta_count, sizeof *fn_meta_sorted, fn_meta_order);
}

static const TsFnMeta *fn_meta(void *f) {
  if (!f || f == tsi_null) return NULL;
  pthread_once(&fn_meta_once, fn_meta_sort);
  if (!fn_meta_sorted) return NULL;
  const TsFnMeta key = {.code = ((TsClosureRef *)ts_closure_identity(f))->code};
  return bsearch(&key, fn_meta_sorted, (size_t)ts_fn_meta_count, sizeof *fn_meta_sorted, fn_meta_order);
}

// What a `bind` closed over, which its environment holds first. A bound
// function's row carries how many arguments the `bind` supplied in place of a
// length, and everything else about it is read off this.
static void *fn_bound_target(void *f) {
  TsClosureRef *c = ts_closure_identity(f);
  return c->edrop == ts_closure_drop ? c->env : *(void **)c->env;
}

// The kind of what a function finally calls, through any number of `bind`s.
static int64_t fn_underlying_kind(void *f) {
  for (const TsFnMeta *m = fn_meta(f); m; m = fn_meta(f)) {
    if (m->kind != FN_BOUND) return m->kind;
    f = fn_bound_target(f);
  }
  return FN_PLAIN;
}

TsString *ts_fn_name(void *f) {
  if (f && f != tsi_null && tsi_unknown_ready()) {
    TsClosureRef *c = ts_closure_identity(f);
    ObjectProperties *props = c->properties;
    if (props && props->own_non_empty && props->own) {
      TsString key = {.rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = 4, .data = "name", .u16len = 4, .hash = 0};
      uint64_t *slot = ts_map_slot_str(props->own, &key);
      if (slot) {
        void *val = tsi_word_ptr(*slot);
        if (val && tsi_unknown_slot[(uintptr_t)val & 7] == TSI_UNK_STR) {
          TsString *s = (TsString *)((uintptr_t)val & ~(uintptr_t)7);
          ts_str_dup(s);
          return s;
        }
      }
    }
  }
  const TsFnMeta *m = fn_meta(f);
  if (m && m->kind == FN_BOUND) {
    TsString *bound = ts_str_new_lit("bound ");
    TsString *inner = ts_fn_name(fn_bound_target(f));
    TsString *name = ts_str_concat(bound, inner);
    ts_str_drop(bound);
    ts_str_drop(inner);
    return name;
  }
  return m ? m->name : ts_str_new_lit("");
}

double ts_fn_length(void *f) {
  if (f && f != tsi_null && tsi_unknown_ready()) {
    TsClosureRef *c = ts_closure_identity(f);
    ObjectProperties *props = c->properties;
    if (props && props->own_non_empty && props->own) {
      TsString key = {.rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = 6, .data = "length", .u16len = 6, .hash = 0};
      uint64_t *slot = ts_map_slot_str(props->own, &key);
      if (slot) {
        void *val = tsi_word_ptr(*slot);
        if (val && tsi_unknown_slot[(uintptr_t)val & 7] == TSI_UNK_NUM) {
          return tsi_num_get(val);
        }
      }
    }
  }
  const TsFnMeta *m = fn_meta(f);
  if (m && m->kind == FN_BOUND) {
    const double left = ts_fn_length(fn_bound_target(f)) - (double)m->length;
    return left > 0 ? left : 0;
  }
  return m ? (double)m->length : 0;
}

// What node's printer writes for a function before any properties it has:
// `[Function: f]`, `[Function (anonymous)]`, the three coroutine kinds, and
// `[class C extends B]`.
TsString *ts_fn_inspect(void *f) {
  const TsFnMeta *m = fn_meta(f);
  // A bound function is a `Function` whatever it binds, named `bound f`, and
  // node adds the tag of a coroutine it binds after it.
  if (m && m->kind == FN_BOUND) {
    static const char *const TAGS[] = {"", " AsyncFunction", " GeneratorFunction", " AsyncGeneratorFunction", ""};
    const int64_t under = fn_underlying_kind(f);
    TsString *parts[4] = {ts_str_new_lit("[Function: "), ts_fn_name(f), ts_str_new_lit("]"),
                          ts_str_new_lit(TAGS[under >= 0 && under < 5 ? under : 0])};
    TsString *out = ts_str_concat_n(parts, 4);
    for (int i = 0; i < 4; i++) ts_str_drop(parts[i]);
    return out;
  }
  const char *name = m ? ts_str_flatten(m->name) : "";
  const size_t nl = m ? (size_t)m->name->len : 0;
  const char *base = m && m->base ? ts_str_flatten(m->base) : NULL;
  const size_t bl = base ? (size_t)m->base->len : 0;
  static const char *const KINDS[] = {"Function", "AsyncFunction", "GeneratorFunction", "AsyncGeneratorFunction"};
  const int64_t kind = m ? m->kind : FN_PLAIN;
  char *buf = malloc(nl + bl + 48);
  if (!buf) trap("out of memory printing a function");
  size_t n = 0;
  if (kind == FN_CLASS) {
    memcpy(buf, "[class ", 7);
    n = 7;
    if (nl) {
      memcpy(buf + n, name, nl);
      n += nl;
    } else {
      memcpy(buf + n, "(anonymous)", 11);
      n += 11;
    }
    if (bl) {
      memcpy(buf + n, " extends ", 9);
      memcpy(buf + n + 9, base, bl);
      n += 9 + bl;
    }
  } else {
    const char *k = KINDS[kind >= 0 && kind < 4 ? kind : 0];
    buf[n++] = '[';
    memcpy(buf + n, k, strlen(k));
    n += strlen(k);
    if (nl) {
      memcpy(buf + n, ": ", 2);
      memcpy(buf + n + 2, name, nl);
      n += 2 + nl;
    } else {
      memcpy(buf + n, " (anonymous)", 12);
      n += 12;
    }
  }
  buf[n++] = ']';
  char *bytes = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(bytes, buf, n);
  bytes[n] = 0;
  free(buf);
  int64_t units = tsi_utf8_measure(bytes, n);
  if (units < 0) units = (int64_t)n;
  return tsi_str_known(bytes, (int64_t)n, units);
}

// What node prints for a function with properties past the depth it walks
// to: its constructor's name alone, which for a class is `Function`.
TsString *ts_fn_inspect_brief(void *f) {
  const TsFnMeta *m = fn_meta(f);
  switch (m ? m->kind : FN_PLAIN) {
    case FN_ASYNC: return ts_str_new_lit("[AsyncFunction]");
    case FN_GENERATOR: return ts_str_new_lit("[GeneratorFunction]");
    case FN_ASYNC_GENERATOR: return ts_str_new_lit("[AsyncGeneratorFunction]");
    default: return ts_str_new_lit("[Function]");
  }
}

// Which `prototype` node's printer shows under `showHidden`: none for an
// arrow, a method or a bound function, 1 for an ordinary one whose
// `constructor` is the function again, 2 and 3 for a generator's and an
// async generator's, which are objects of their own with no `constructor`.
int32_t ts_fn_prototype_kind(void *f) {
  if (!f || f == tsi_null) return 0;
  const TsFnMeta *m = fn_meta(f);
  if (m && m->kind == FN_GENERATOR) return 2;
  if (m && m->kind == FN_ASYNC_GENERATOR) return 3;
  return ((TsClosureRef *)ts_closure_identity(f))->prototype_desc != -1;
}

// The `Symbol.toStringTag` a coroutine function carries, and a bound one of
// what it binds; empty for every other function.
TsString *ts_fn_tag(void *f) {
  switch (f && f != tsi_null ? fn_underlying_kind(f) : FN_PLAIN) {
    case FN_ASYNC: return ts_str_new_lit("AsyncFunction");
    case FN_GENERATOR: return ts_str_new_lit("GeneratorFunction");
    case FN_ASYNC_GENERATOR: return ts_str_new_lit("AsyncGeneratorFunction");
    default: return ts_str_new_lit("");
  }
}

typedef struct FunctionPropertiesRoot {
  TsClosureRef *closure;
  struct FunctionPropertiesRoot *next;
} FunctionPropertiesRoot;

static _Thread_local FunctionPropertiesRoot *function_properties_roots;

static _Thread_local void (*thread_finishers[16])(void);
static _Thread_local int thread_finisher_n;

void tsi_thread_finisher(void (*fn)(void)) {
  for (int i = 0; i < thread_finisher_n; i++)
    if (thread_finishers[i] == fn) return;
  if (thread_finisher_n == (int)(sizeof thread_finishers / sizeof thread_finishers[0]))
    trap("too many runtime files keep state for this thread");
  thread_finishers[thread_finisher_n++] = fn;
}

// Last registered first, the order `atexit` keeps.
void tsi_thread_finish(void) {
  while (thread_finisher_n > 0) thread_finishers[--thread_finisher_n]();
}

void tsi_function_properties_finish(void) {
  while (function_properties_roots) {
    FunctionPropertiesRoot *root = function_properties_roots;
    function_properties_roots = root->next;
    function_properties_drop(root->closure, 0);
    ts_free(root, sizeof(*root));
  }
  tsi_collect_cycles();
}

void ts_require_property_receiver(void *value) {
  if (__builtin_expect(!value || value == tsi_null, 0))
    tsi_throw_named("TypeError", "cannot access a property of null or undefined");
}

static TsClosureRef *function_property_receiver(void *value) {
  ts_require_property_receiver(value);
  return ts_closure_identity(value);
}

static TsMap *function_property_map(TsClosureRef *closure, const TsElemOps *ops) {
  if (!closure->properties) {
    ObjectProperties *properties = ts_alloc(sizeof(*properties));
    properties->own = ts_map_new(1, &ts_elem_str, ops);
    closure->properties = properties;
    // Static function values live for the thread. Their properties still own
    // references and must be released when that thread finishes.
    if (ts_header(closure)->rc == 0) {
      if (!function_properties_roots) atexit(tsi_function_properties_finish);
      FunctionPropertiesRoot *root = ts_alloc(sizeof(*root));
      root->closure = closure;
      root->next = function_properties_roots;
      function_properties_roots = root;
    }
  }
  return ((ObjectProperties *)closure->properties)->own;
}

static inline void function_property_note(TsClosureRef *closure, TsString *name, void *property) {
  if (__builtin_expect(name && name->len == 9 && memcmp(ts_str_flatten(name), "prototype", 9) == 0, 0)) {
    ObjectProperties *props = closure->properties;
    if (!props->proto_key) props->proto_key = name;
    props->proto_val = property;
    props->has_proto_val = 1;
  }
}

static inline void function_property_dup_fast(void *v, const TsElemOps *ops) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  ops->dup(v);
#else
  if (!v) return;
  if (__builtin_expect(ops->any == TSI_ANY_UNKNOWN, 1)) {
    if (!tsi_num_is_cell(v)) return;
    const uintptr_t w = (uintptr_t)v;
    const uint32_t tag = (uint32_t)(w & 7u);
    if (__builtin_expect(tag != 0, 1)) {
      const unsigned char slot = tsi_unknown_slot[tag];
      if (slot == TSI_UNK_BOOL || slot == TSI_UNK_NULL) return;
      char *bare = (char *)(w & ~(uintptr_t)7u);
      if (__builtin_expect(bare != NULL, 1)) {
        int32_t *rcp = (slot == TSI_UNK_DESC || slot == TSI_UNK_NUM)
            ? (int32_t *)(void *)(bare - TS_HDR)
            : (int32_t *)(void *)bare;
        int32_t rc = tsi_rc_read(rcp);
        if (rc == TS_RC_PERSISTENT) return;
        if (__builtin_expect(rc > 0, 1)) {
          *rcp = rc + 1;
          return;
        }
      }
    } else if (v == tsi_null) {
      return;
    }
  } else if (v == tsi_null) {
    return;
  }
  ops->dup(v);
#endif
}

int32_t tsi_dyn_fn_mutated = 0;

static inline void mark_traced_plain_fields(int32_t *rc, int32_t *kind, int is_closure) {
  if (tsi_rc_read(rc) <= 0) return;
  uint32_t k = (uint32_t)*kind;
  if ((k & TS_KIND_MASK) != TS_OBJ_PLAIN) return;
  int32_t id = TS_KIND_TAG(k);
  if (id < 0 || id >= tsi_trace_count) return;
  if (is_closure) {
    if (id != 0 && tsi_trace_table[id].trace != NULL) *kind = (int32_t)(k | TS_TRACED);
  } else if (tsi_trace_table[id].release != NULL) {
    *kind = (int32_t)(k | TS_TRACED);
  }
}

static void mark_traced_unknown_at(void *val, int depth) {
  if (depth >= 4 || !val || val == tsi_null || !tsi_unknown_ready()) return;
#if TSI_NUM_INLINE
  if ((uintptr_t)val & TSI_NUM_MARK) return;
#endif
  const int slot = tsi_unknown_slot[(uintptr_t)val & 7];
  void *bare = (void *)((uintptr_t)val & ~(uintptr_t)7);
  if (!bare) return;
  if (slot == TSI_UNK_REC) {
    TsCounted *m = (TsCounted *)bare;
    if (tsi_rc_read(&m->rc) > 0) {
      m->kind = (int32_t)((uint32_t)m->kind | TS_TRACED);
    }
    return;
  }
  if (slot != TSI_UNK_DESC) return;
  TsHeader *h = ts_header(bare);
  uint32_t tag = (uint32_t)h->kind & TS_KIND_MASK;
  if (tag == TS_OBJ_PLAIN) {
    int32_t lid = TS_KIND_TAG(h->kind);
    int is_clo = (lid >= 0 && lid < tsi_layout_to_desc_count && tsi_layout_to_desc[lid] == -2);
    mark_traced_plain_fields(&h->rc, &h->kind, is_clo);
    return;
  }
  const TsElemOps *ops = NULL;
  void *held = NULL;
  if (tag == TS_OBJ_DESC) {
    int64_t id;
    memcpy(&id, bare, sizeof id);
    memcpy(&held, (const char *)bare + 8, sizeof held);
    ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
  } else if (tag == TS_OBJ_IFACE) {
    const TsIface *w = (const TsIface *)(const void *)bare;
    ops = (const TsElemOps *)w->vt[0];
    held = w->data;
  }
  for (; depth < 4 && ops && ops->child != TS_CHILD_NONE && held && held != tsi_null; depth++) {
    if (ops->any == TSI_ANY_UNKNOWN) {
      mark_traced_unknown_at(held, depth + 1);
      return;
    }
    TsCounted *c = tsi_child_of(held, ops->child);
    if (!c || tsi_rc_read(&c->rc) <= 0) return;
    uint32_t ctag = (uint32_t)c->kind & TS_KIND_MASK;
    if (ctag == TS_OBJ_MAP) {
      c->kind = (int32_t)((uint32_t)c->kind | TS_TRACED);
      return;
    }
    if (ctag == TS_OBJ_PLAIN) {
      mark_traced_plain_fields(&c->rc, &c->kind, ops == &ts_elem_closure);
      return;
    }
    if (ctag == TS_OBJ_IFACE) {
      const TsIface *w = (const TsIface *)(const void *)((const char *)c + TS_HDR);
      ops = (const TsElemOps *)w->vt[0];
      held = w->data;
      continue;
    }
    if (ctag == TS_OBJ_DESC) {
      const char *box = (const char *)c + TS_HDR;
      int64_t id;
      memcpy(&id, box, sizeof id);
      memcpy(&held, box + 8, sizeof held);
      ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      continue;
    }
    return;
  }
}

void ts_obj_mark_traced(void *obj, void *val) {
  if (obj && obj != tsi_null) {
    TsHeader *h = ts_header(obj);
    mark_traced_plain_fields(&h->rc, &h->kind, 0);
  }
  mark_traced_unknown_at(val, 0);
}

// Value-guarded lazy `TS_TRACED` promotion barrier for `TS_OBJ_PLAIN` shapes
// and classes allocated without `TS_TRACED`: promotes `obj` iff `val` (decoded
// via `child`) may participate in a collectable cycle.
__attribute__((noinline, cold)) static void obj_promote_if_cyclic_slow(TsHeader *oh, void *val, int32_t child) {
  if (val_may_cycle_child(val, child)) {
    mark_traced_plain_fields(&oh->rc, &oh->kind, 0);
  }
}

void ts_obj_promote_if_cyclic(void *obj, void *val, int32_t child) {
  if (!obj) return;
  TsHeader *oh = ts_header(obj);
  // `tsi_null`, region objects, persistent objects, and shared objects all
  // carry `rc <= 0` and are never promoted.
  if (tsi_rc_read(&oh->rc) <= 0) return;
  if ((uint32_t)oh->kind & TS_TRACED) return;
  obj_promote_if_cyclic_slow(oh, val, child);
}

static void closure_note_mutated(TsClosureRef *closure, void *val, const TsElemOps *ops) {
  if (!closure) return;
  const int non_ctor = closure->prototype_desc == -1;
  if (non_ctor) {
    __atomic_store_n(&tsi_dyn_fn_mutated, 1, __ATOMIC_RELAXED);
  }
  TsHeader *h = ts_header(closure);
  mark_traced_plain_fields(&h->rc, &h->kind, 1);
  if (non_ctor && val && val != tsi_null) {
    if (!ops || ops->any == TSI_ANY_UNKNOWN) {
      mark_traced_unknown_at(val, 0);
    } else if (ops->child != TS_CHILD_NONE) {
      TsCounted *c = tsi_child_of(val, ops->child);
      if (c && (c->kind & TS_KIND_MASK) == TS_OBJ_MAP && tsi_rc_read(&c->rc) > 0) {
        c->kind = (int32_t)((uint32_t)c->kind | TS_TRACED);
      }
    }
  }
}

void *ts_map_property_get(void *value, TsString *name, int64_t argc);

static inline int is_builtin_fn_prop(const TsClosureRef *c, TsString *name) {
  const int64_t len = name->len;
  if (__builtin_expect(len != 4 && len != 6 && len != 9, 1)) return 0;
  const char *s = ts_str_flatten(name);
  if (len == 4) return memcmp(s, "name", 4) == 0;
  if (len == 6) return memcmp(s, "length", 6) == 0;
  return c->prototype_desc != -1 && memcmp(s, "prototype", 9) == 0;
}

__attribute__((noinline, cold)) static int fn_prop_ic_find_eq(
    const ObjectProperties *props, TsString *name, uint64_t epoch) {
  const int64_t nlen = name->len;
  for (int i = 0; i < TS_FN_PROP_IC_SIZE; i++) {
    if (props->ic[i].epoch == epoch && props->ic[i].key != NULL
        && props->ic[i].key->len == nlen && ts_str_eq(props->ic[i].key, name)) {
      return i;
    }
  }
  return -1;
}

static inline int fn_prop_ic_find(const ObjectProperties *props, TsString *name, uint64_t epoch) {
  for (int i = 0; i < TS_FN_PROP_IC_SIZE; i++) {
    if (props->ic[i].key == name && props->ic[i].epoch == epoch) return i;
  }
  return fn_prop_ic_find_eq(props, name, epoch);
}

__attribute__((noinline)) static void fn_prop_ic_store(ObjectProperties *props, TsString *name,
                                                       void *target, const TsElemOps *ops,
                                                       TsPropertyGet get, TsPropertyHas has,
                                                       int64_t slot, uint64_t epoch) {
  int idx = -1;
  int empty_or_stale = -1;
  for (int i = 0; i < TS_FN_PROP_IC_SIZE; i++) {
    if (props->ic[i].key == name) {
      idx = i;
      break;
    }
    if (empty_or_stale < 0 && (!props->ic[i].key || props->ic[i].epoch != epoch)) {
      empty_or_stale = i;
    }
  }
  if (idx < 0) {
    if (empty_or_stale >= 0) {
      idx = empty_or_stale;
    } else {
      static_assert((TS_FN_PROP_IC_SIZE & (TS_FN_PROP_IC_SIZE - 1)) == 0,
                    "TS_FN_PROP_IC_SIZE must be a power of two");
      idx = (int)(props->ic_next & (TS_FN_PROP_IC_SIZE - 1));
      props->ic_next = (uint8_t)((idx + 1) & (TS_FN_PROP_IC_SIZE - 1));
    }
    if (name) ts_str_dup(name);
    if (props->ic[idx].key) ts_str_drop(props->ic[idx].key);
    props->ic[idx].key = name;
  }
  props->ic[idx].target = target;
  props->ic[idx].ops = ops;
  props->ic[idx].get = get;
  props->ic[idx].has = has;
  props->ic[idx].slot = slot;
  props->ic[idx].epoch = epoch;
}

void ts_function_property_set(void *value, TsString *name, void *property,
                              const TsElemOps *ops) {
  TsClosureRef *closure = function_property_receiver(value);
  closure_note_mutated(closure, property, ops);
  ts_map_set_value(function_property_map(closure, ops), 0, name, (uint64_t)(uintptr_t)property);
  ((ObjectProperties *)closure->properties)->own_non_empty = 1;
  function_property_note(closure, name, property);
  fn_proto_bump_epoch();
}

void ts_fn_define_prop(void *value, TsString *name, void *property,
                       const TsElemOps *ops, int32_t enumerable);
void ts_fn_define_prop(void *value, TsString *name, void *property,
                       const TsElemOps *ops, int32_t enumerable) {
  TsClosureRef *closure = function_property_receiver(value);
  closure_note_mutated(closure, property, ops);
  TsMap *own = function_property_map(closure, ops);
  ts_map_set_value(own, 0, name, (uint64_t)(uintptr_t)property);
  ((ObjectProperties *)closure->properties)->own_non_empty = 1;
  tsi_map_set_enumerable(own, name, enumerable);
  function_property_note(closure, name, property);
  fn_proto_bump_epoch();
}

static int function_property_initialize(TsClosureRef *closure, TsString *name) {
  if (!name || closure->prototype_desc == -1 || name->len != 9 ||
      memcmp(ts_str_flatten(name), "prototype", 9) != 0) return 0;
  TsMap *prototype = ts_map_new(1, &ts_elem_str, tsi_unknown_ops);
  if (closure->prototype_desc >= 0) {
    TsString *key = ts_str_new_lit("constructor");
    ts_obj_dup(closure);
    void *constructor = tsi_unknown_desc(closure, closure->prototype_desc);
    ts_map_set_value(prototype, 0, key, (uint64_t)(uintptr_t)constructor);
    tsi_map_set_enumerable(prototype, key, 0);
    tsi_unknown_ops->drop(constructor);
    ts_str_drop(key);
  }
  ts_function_property_set(closure, name, tsi_unknown(prototype, TSI_UNK_REC), tsi_unknown_ops);
  // A function's `prototype` is its own and not enumerable, which is why
  // `Object.keys` of a function nothing was set on is empty in node.
  tsi_map_set_enumerable(ts_function_property_map_child(closure), name, 0);
  ts_map_drop(prototype);
  return 1;
}

// `Object.keys` and `Object.values` of a function: the properties a program
// set on it, in the order it set them. One nothing was set on has no table,
// and answers an empty array.
TsArray *ts_function_property_keys(void *value) {
  TsMap *own = ts_function_property_map_child(function_property_receiver(value));
  return own ? ts_record_keys(own) : ts_array_new(tsi_elem_width(&ts_elem_str), 0, &ts_elem_str);
}

TsArray *ts_function_property_values(void *value) {
  TsMap *own = ts_function_property_map_child(function_property_receiver(value));
  return own ? ts_record_values(own) : ts_array_new(tsi_elem_width(tsi_unknown_ops), 0, tsi_unknown_ops);
}

// Whether a prototype object is a compiler-laid-out `TS_OBJ_PLAIN` whose trace
// entry carries `TS_TRACE_IMMUTABLE` (fields and rest-map provably never
// mutated after construction).
static inline int plain_is_plain(void *obj, const TsElemOps *ops) {
  if (!obj || obj == tsi_null || !ops || ops->child != TS_CHILD_OBJECT
      || ops == &ts_elem_closure)
    return 0;
  const TsHeader *h = ts_header(obj);
  return ((uint32_t)h->kind & TS_KIND_MASK) == TS_OBJ_PLAIN;
}

static inline int plain_seal_for_fn_proto(void *obj, const TsElemOps *ops) {
  if (!obj || obj == tsi_null || !ops || ops->child != TS_CHILD_OBJECT
      || ops == &ts_elem_closure)
    return 0;
  const TsHeader *h = ts_header(obj);
  const uint32_t k = (uint32_t)h->kind;
  if ((k & TS_KIND_MASK) != TS_OBJ_PLAIN) return 0;
  const int32_t id = TS_KIND_TAG(k);
  if (id < 0 || id >= tsi_trace_count) return 0;
  const uint32_t fl = tsi_trace_table[id].flags;
  if (fl & TS_TRACE_IMMUTABLE) return 1;
  if (!(fl & TS_TRACE_EPOCH_MUTABLE)) return 0;
  const uint32_t roff = fl >> 8;
  if (roff != 0) {
    void *rest = ts_load_ptr((const char *)obj + (roff - 8u));
    if (rest != NULL && !tsi_map_seal_proto_chain(rest)) return 0;
  }
  return 1;
}

// Whether a non-NULL `unknown` returned by an immutable prototype's getter is
// safe to cache as a borrowed `slot = -3` pointer (taking no extra refcount):
// inline primitives/singletons carry no RC, and heap values are safe iff
// persistent (`TS_RC_PERSISTENT`) or `rc >= 2` (so the immutable prototype
// holds a live reference besides the one returned to the caller, excluding
// freshly allocated single-owner boxes with `rc == 1`).
static inline int fn_prop_result_borrowable(void *result) {
  if (!result) return 0;
  if (result == tsi_null) return 1;
  if (!tsi_num_is_cell(result)) return 1;
  if (!tsi_unknown_ready()) return 0;
  const uintptr_t w = (uintptr_t)result;
  const uintptr_t tag = w & 7u;
  if (!tag) return 0;
  if (tag == tsi_unknown_tag[TSI_UNK_BOOL]) return 1;
  char *bare = (char *)(w & ~(uintptr_t)7u);
  if (!bare) return 0;
  const int32_t *rcp = NULL;
  if (tag == tsi_unknown_tag[TSI_UNK_DESC] || tag == tsi_unknown_tag[TSI_UNK_NUM]) {
    rcp = (const int32_t *)(const void *)(bare - TS_HDR);
  } else if (tag == tsi_unknown_tag[TSI_UNK_STR] || tag == tsi_unknown_tag[TSI_UNK_REC]
             || tag == tsi_unknown_tag[TSI_UNK_ARR]) {
    rcp = (const int32_t *)(const void *)bare;
  } else {
    return 0;
  }
  const int32_t rc = tsi_rc_read(rcp);
  return rc == TS_RC_PERSISTENT || rc >= 2;
}

void *ts_function_property_get(void *value, TsString *name, int64_t argc);

static _Thread_local void *tsi_prop_get_this = NULL;
static _Thread_local int tsi_prop_get_ran_getter = 0;

void *ts_prop_get_this(void) {
  tsi_prop_get_ran_getter = 1;
  TsClosureRef *root = (TsClosureRef *)tsi_prop_get_this;
  if (!root) return NULL;
  tsi_prop_get_this = NULL;
  int32_t d = root->sig_desc >= 0 ? root->sig_desc : root->prototype_desc;
  if (d >= 0) {
    ts_obj_dup(root);
    return tsi_unknown_desc(root, (int64_t)d);
  }
  return NULL;
}

static inline void *fn_prop_call_get(
    TsClosureRef *root, TsPropertyGet get, void *target, TsString *name,
    int *ran_getter) {
  void *prev_this = tsi_prop_get_this;
  int prev_getter = tsi_prop_get_ran_getter;
  tsi_prop_get_this = (void *)root;
  tsi_prop_get_ran_getter = 0;
  void *res = get(target, name, 1);
  if (ran_getter) *ran_getter = tsi_prop_get_ran_getter;
  tsi_prop_get_this = prev_this;
  tsi_prop_get_ran_getter = prev_getter;
  return res;
}

__attribute__((noinline, cold)) static void *fn_prop_get_slow(
    TsClosureRef *root, ObjectProperties *root_props, TsString *name,
    int single_thread, uint64_t epoch) {
  if (__builtin_expect(root_props != NULL && !root_props->own_non_empty
                       && root_props->static_has == NULL
                       && root->prototype_desc == -1
                       && root_props->get != NULL
                       && root_props->get != ts_function_property_get
                       && root_props->get != ts_map_property_get
                       && !plain_is_plain(root_props->value, root_props->ops), 0)) {
    return fn_prop_call_get(root, root_props->get, root_props->value, name, NULL);
  }
  if (root_props != NULL && name != NULL) {
    if (__builtin_expect(root_props->has_proto_val && name == root_props->proto_key, 0)) {
      void *property = root_props->proto_val;
      const TsElemOps *ops = tsi_map_vops(root_props->own);
      if (single_thread) {
        fn_prop_ic_store(root_props, name, property, ops, NULL, NULL, -1, epoch);
      }
      if (ops && ops->dup) function_property_dup_fast(property, ops);
      return property;
    }
    if (single_thread) {
      int hit = fn_prop_ic_find(root_props, name, epoch);
      if (hit >= 0) {
        FnPropIcEntry *e = &root_props->ic[hit];
        const int64_t slot = e->slot;
        if (slot == -4 || slot == -7) return NULL;
        if (slot == -1 || slot == -3) {
          void *property = e->target;
          const TsElemOps *ops = e->ops;
          if (ops && ops->dup) function_property_dup_fast(property, ops);
          return property;
        }
        if (slot >= 0) {
          TsMap *m = (TsMap *)e->target;
          if (__builtin_expect(slot < tsi_map_slots(m), 1)) {
            double kn;
            void *ks = NULL;
            void *val = NULL;
            if (__builtin_expect(tsi_map_entry(m, slot, &kn, &ks, &val)
                                 && (ks == (void *)name
                                     || (ks != NULL && ts_str_eq((TsString *)ks, name))), 1)) {
              const TsElemOps *ops = tsi_map_vops(m);
              if (__builtin_expect(ops == tsi_unknown_ops, 1)) {
                function_property_dup_fast(val, ops);
                return val;
              }
            }
          }
          e->epoch = 0;
        } else if (slot == -2) {
          return fn_prop_call_get(root, e->get, e->target, name, NULL);
        }
      }
    }
  }
  TsClosureRef *closure = root;
  int all_empty_no_ctor = 1;
  for (;;) {
    ObjectProperties *props = closure->properties;
    if (closure->prototype_desc != -1) all_empty_no_ctor = 0;
    if (__builtin_expect(props != NULL, 1)) {
      if (props->own_non_empty) {
        all_empty_no_ctor = 0;
        if (__builtin_expect(props->has_proto_val && name == props->proto_key, 0)) {
          void *property = props->proto_val;
          const TsElemOps *ops = tsi_map_vops(props->own);
          if (single_thread && root_props && name) {
            fn_prop_ic_store(root_props, name, property, ops, NULL, NULL,
                             closure == root ? -1 : -3, epoch);
          }
          if (ops && ops->dup) function_property_dup_fast(property, ops);
          return property;
        }
        uint64_t *slot = ts_map_slot_str(props->own, name);
        if (slot) {
          void *property;
          memcpy(&property, slot, sizeof(property));
          const TsElemOps *ops = tsi_map_vops(props->own);
          if (single_thread && root_props && name) {
            fn_prop_ic_store(root_props, name, property, ops, NULL, NULL,
                             closure == root ? -1 : -3, epoch);
          }
          if (ops && ops->dup) function_property_dup_fast(property, ops);
          return property;
        }
      }
      if (props->static_has != NULL) {
        all_empty_no_ctor = 0;
        if (name != NULL && props->static_has(closure, name) != 0) {
          return props->static_get(closure, root, name);
        }
      }
    }
    if (function_property_initialize(closure, name)) {
      props = closure->properties;
      void *property = props->proto_val;
      const TsElemOps *ops = tsi_map_vops(props->own);
      if (ops && ops->dup) function_property_dup_fast(property, ops);
      return property;
    }
    if (props && props->get == ts_function_property_get) {
      closure = props->value;
      continue;
    }
    if (!props || !props->get) return NULL;
    tsi_last_prop_rest_map = NULL;
    int ran_getter = 0;
    void *result = fn_prop_call_get(root, props->get, props->value, name, &ran_getter);
    void *rest_map = tsi_last_prop_rest_map;
    tsi_last_prop_rest_map = NULL;
    if (single_thread && root_props && name
        && !__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED)) {
      uint64_t cur_epoch = __atomic_load_n(&tsi_dyn_fn_prop_epoch, __ATOMIC_RELAXED);
      if (cur_epoch == epoch) {
        int cached = 0;
        if (!ran_getter && props->get == ts_map_property_get && props->value != NULL) {
          TsMap *leaf = (TsMap *)props->value;
          if ((ts_map_matches(leaf, 1, &ts_elem_str, tsi_unknown_ops)
               || ts_map_matches(leaf, 1, NULL, tsi_unknown_ops))
              && tsi_rc_read(&((TsCounted *)leaf)->rc) > 0) {
            int64_t nslots = tsi_map_slots(leaf);
            if (nslots > 0 && nslots <= 64) {
              for (int64_t i = 0; i < nslots; i++) {
                double kn;
                void *ks = NULL;
                void *val = NULL;
                if (tsi_map_entry(leaf, i, &kn, &ks, &val)
                    && (ks == (void *)name
                        || (ks != NULL && ts_str_eq((TsString *)ks, name)))) {
                  fn_prop_ic_store(root_props, name, leaf,
                                   props->has ? tsi_unknown_ops : NULL, NULL, NULL, i, epoch);
                  cached = 1;
                  break;
                }
              }
            }
          }
        } else if (!ran_getter && props->get != ts_map_property_get
                   && plain_seal_for_fn_proto(props->value, props->ops)) {
          if (result == NULL) {
            if (props->has != NULL && props->has(props->value, name, 1) == 0) {
              fn_prop_ic_store(root_props, name, NULL, NULL, NULL, NULL, -4, epoch);
              cached = 1;
            }
          } else if (fn_prop_result_borrowable(result)) {
            fn_prop_ic_store(root_props, name, result, tsi_unknown_ops, NULL, NULL, -3, epoch);
            cached = 1;
          }
        } else if (!ran_getter && props->get != ts_map_property_get
                   && rest_map != NULL && rest_map != (void *)(uintptr_t)1
                   && plain_is_plain(props->value, props->ops)
                   && result != NULL && fn_prop_result_borrowable(result)) {
          tsi_map_mark_proto_cached(rest_map);
          fn_prop_ic_store(root_props, name, result, tsi_unknown_ops, NULL, NULL, -3, epoch);
          cached = 1;
        } else if (!ran_getter && all_empty_no_ctor && props->get != ts_map_property_get
                   && !plain_is_plain(props->value, props->ops)) {
          root_props->leaf_target = props->value;
          root_props->leaf_get = props->get;
          root_props->leaf_has = props->has;
          root_props->leaf_epoch = epoch;
          cached = 1;
        }
        if (!cached) {
          fn_prop_ic_store(root_props, name, props->value, NULL, props->get, props->has, -2, epoch);
        }
      }
    }
    return result;
  }
}

__attribute__((noinline)) static void *fn_prop_ic_map_get(
    TsClosureRef *root, ObjectProperties *root_props, FnPropIcEntry *e,
    TsString *name, uint64_t epoch) {
  const int64_t slot = e->slot;
  TsMap *m = (TsMap *)e->target;
  if (__builtin_expect(slot < tsi_map_slots(m), 1)) {
    double kn;
    void *ks = NULL;
    void *val = NULL;
    if (__builtin_expect(tsi_map_entry(m, slot, &kn, &ks, &val)
                         && (ks == (void *)name
                             || (ks != NULL && ts_str_eq((TsString *)ks, name))), 1)) {
      const TsElemOps *ops = tsi_map_vops(m);
      if (__builtin_expect(ops == tsi_unknown_ops, 1)) {
        function_property_dup_fast(val, ops);
        return val;
      }
    }
  }
  e->epoch = 0;
  return fn_prop_get_slow(root, root_props, name, 1, epoch);
}

void *ts_function_property_get(void *value, TsString *name, int64_t argc) {
  (void)argc;
  if (__builtin_expect(!value || value == tsi_null, 0)) {
    ts_require_property_receiver(value);
  }
  TsClosureRef *root = (TsClosureRef *)value;
  if (__builtin_expect(root->identity != NULL, 0)) root = (TsClosureRef *)root->identity;
  ObjectProperties *root_props = root->properties;
  if (__builtin_expect(root_props != NULL && name != NULL
                       && !__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED), 1)) {
    const uint64_t epoch = __atomic_load_n(&tsi_dyn_fn_prop_epoch, __ATOMIC_RELAXED);
    FnPropIcEntry *e = NULL;
    for (int i = 0; i < TS_FN_PROP_IC_SIZE; i++) {
      FnPropIcEntry *cand = &root_props->ic[i];
      if (cand->key == name && cand->epoch == epoch) {
        e = cand;
        break;
      }
    }
    if (__builtin_expect(e != NULL, 1)) {
      const int64_t slot = e->slot;
      if (__builtin_expect(slot == -1 || slot == -3, 1)) {
        void *property = e->target;
        const TsElemOps *ops = e->ops;
        if (ops && ops->dup) function_property_dup_fast(property, ops);
        return property;
      }
      if (__builtin_expect(slot >= 0, 1)) {
        return fn_prop_ic_map_get(root, root_props, e, name, epoch);
      }
      if (slot == -4 || slot == -7) return NULL;
      if (slot == -2) return fn_prop_call_get(root, e->get, e->target, name, NULL);
    }
    if (__builtin_expect(root_props->leaf_epoch == epoch && root_props->leaf_get != NULL, 0)) {
      return fn_prop_call_get(root, root_props->leaf_get, root_props->leaf_target, name, NULL);
    }
    return fn_prop_get_slow(root, root_props, name, 1, epoch);
  }
  return fn_prop_get_slow(root, root_props, name,
                          !__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED), 0);
}

int32_t ts_function_property_query(void *value, TsString *name);
TsString *ts_fn_name(void *f);
double ts_fn_length(void *f);

// A function's properties under the names a layout declares, each read as
// `f.k` reads it: `name` and `length` out of the table the program writes for
// its functions, as `function_meta` reads them, and the rest by name, into the record of cells a read of an `unknown` into that
// layout takes; a name the function has nothing under is left out. Only the
// layout's names are read, so a getter runs where the program's read would
// have run it and nowhere else. `names` is the table `ts_json_name_index`
// reads: each name's length in two bytes of seven bits, then the name.
TsMap *ts_function_props_record(void *value, TsString *names) {
  TsMap *out = ts_map_new(1, NULL, tsi_unknown_ops);
  const unsigned char *at = (const unsigned char *)ts_str_flatten(names);
  const unsigned char *stop = at + names->len;
  while (at < stop) {
    int64_t n = (int64_t)at[0] << 7 | at[1];
    char *b = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
    memcpy(b, at + 2, (size_t)n);
    b[n] = 0;
    TsString *name = tsi_str_alloc(b, n);
    if (n == 4 && memcmp(b, "name", 4) == 0) {
      TsString *text = ts_fn_name(value);
      ts_map_set_str(out, name, (uint64_t)(uintptr_t)tsi_unknown(text, TSI_UNK_STR));
      ts_str_drop(text);
    } else if (n == 6 && memcmp(b, "length", 6) == 0) {
      void *boxed = tsi_num_put(ts_fn_length(value), tsi_unknown_tag[TSI_UNK_NUM]);
      ts_map_set_str(out, name, (uint64_t)(uintptr_t)boxed);
      tsi_unknown_ops->drop(boxed);
    } else if (ts_function_property_query(value, name) == 1) {
      void *cell = ts_function_property_get(value, name, 1);
      ts_map_set_str(out, name, (uint64_t)(uintptr_t)cell);
      if (cell && tsi_unknown_ops->drop) tsi_unknown_ops->drop(cell);
    }
    ts_str_drop(name);
    at += 2 + n;
  }
  return out;
}

int32_t ts_function_property_has(void *value, TsString *name) {
  TsClosureRef *closure = function_property_receiver(value);
  if (is_builtin_fn_prop(closure, name)) return 1;
  ObjectProperties *props = closure->properties;
  if (props && props->static_has && props->static_has(closure, name) != 0) return 1;
  if (!props || !props->own_non_empty) return 0;
  const int single_thread = !__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED);
  uint64_t epoch = 0;
  if (__builtin_expect(single_thread, 1)) {
    epoch = __atomic_load_n(&tsi_dyn_fn_prop_epoch, __ATOMIC_RELAXED);
    const int hit = fn_prop_ic_find(props, name, epoch);
    if (hit >= 0) {
      const int64_t slot = props->ic[hit].slot;
      return (slot == -1 || slot == -5) ? 1 : 0;
    }
  }
  if (!props->own) return 0;
  uint64_t *slot = ts_map_slot_str(props->own, name);
  if (slot) {
    if (single_thread) {
      void *property;
      memcpy(&property, slot, sizeof(property));
      fn_prop_ic_store(props, name, property, tsi_map_vops(props->own), NULL, NULL, -1, epoch);
    }
    return 1;
  }
  return 0;
}

__attribute__((noinline, cold)) static int32_t fn_prop_query_slow(
    TsClosureRef *root, ObjectProperties *root_props, TsString *name,
    int single_thread, uint64_t epoch) {
  TsClosureRef *closure = root;
  for (;;) {
    if (is_builtin_fn_prop(closure, name)) return 1;
    ObjectProperties *props = closure->properties;
    if (props != NULL) {
      if (props->static_has != NULL && props->static_has(closure, name) != 0) {
        if (single_thread && root_props) {
          fn_prop_ic_store(root_props, name, NULL, NULL, NULL, NULL,
                           closure == root ? -5 : -6, epoch);
        }
        return 1;
      }
      if (props->own_non_empty && props->own) {
        uint64_t *slot = ts_map_slot_str(props->own, name);
        if (slot) {
          if (single_thread && root_props) {
            void *property;
            memcpy(&property, slot, sizeof(property));
            fn_prop_ic_store(root_props, name, property, tsi_map_vops(props->own), NULL, NULL,
                             closure == root ? -1 : -3, epoch);
          }
          return 1;
        }
      }
    }
    if (!props || !props->prototype_set) {
      if (single_thread && root_props) {
        fn_prop_ic_store(root_props, name, NULL, NULL, NULL, NULL, -7, epoch);
      }
      return -1;
    }
    if (props->get == ts_function_property_get) {
      closure = props->value;
      continue;
    }
    const int32_t found = (props->has && props->has(props->value, name, 1) != 0) ? 1 : 0;
    if (single_thread && root_props
        && !__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED)) {
      const uint64_t cur_epoch = __atomic_load_n(&tsi_dyn_fn_prop_epoch, __ATOMIC_RELAXED);
      if (cur_epoch == epoch) {
        if (props->get == ts_map_property_get && props->value != NULL) {
          TsMap *leaf = (TsMap *)props->value;
          if (found && ts_map_slot_str(leaf, name) != NULL) {
            tsi_map_mark_proto_cached(leaf);
            fn_prop_ic_store(root_props, name, NULL, NULL, NULL, NULL, -6, epoch);
          } else if (props->get != NULL) {
            fn_prop_ic_store(root_props, name, props->value, NULL, props->get, props->has, -2, epoch);
          }
        } else if (plain_seal_for_fn_proto(props->value, props->ops)) {
          fn_prop_ic_store(root_props, name, NULL, NULL, NULL, NULL, found ? -6 : -4, epoch);
        } else if (props->get != NULL) {
          fn_prop_ic_store(root_props, name, props->value, NULL, props->get, props->has, -2, epoch);
        }
      }
    }
    return found;
  }
}

int32_t ts_function_property_query(void *value, TsString *name) {
  TsClosureRef *root = function_property_receiver(value);
  ObjectProperties *root_props = root->properties;
  if (__builtin_expect(root_props == NULL || name == NULL, 0)) {
    return (name != NULL && is_builtin_fn_prop(root, name)) ? 1 : -1;
  }
  const int single_thread = !__atomic_load_n(&tsi_threads_started, __ATOMIC_RELAXED);
  if (__builtin_expect(single_thread, 1)) {
    const uint64_t epoch = __atomic_load_n(&tsi_dyn_fn_prop_epoch, __ATOMIC_RELAXED);
    const FnPropIcEntry *e = NULL;
    for (int i = 0; i < TS_FN_PROP_IC_SIZE; i++) {
      const FnPropIcEntry *cand = &root_props->ic[i];
      if (cand->key == name && cand->epoch == epoch) {
        e = cand;
        break;
      }
    }
    if (__builtin_expect(e == NULL, 0)) {
      const int hit = fn_prop_ic_find_eq(root_props, name, epoch);
      if (hit >= 0) e = &root_props->ic[hit];
    }
    if (__builtin_expect(e != NULL, 1)) {
      const int64_t slot = e->slot;
      if (__builtin_expect(slot == -1 || slot == -3 || slot == -5 || slot == -6, 1)) return 1;
      if (slot == -4) return is_builtin_fn_prop(root, name) ? 1 : 0;
      if (slot == -7) return is_builtin_fn_prop(root, name) ? 1 : -1;
      if (slot == -2) {
        if (is_builtin_fn_prop(root, name)) return 1;
        return (e->has && e->has(e->target, name, 1) != 0) ? 1 : 0;
      }
      if (slot >= 0 && e->ops != NULL) {
        TsMap *m = (TsMap *)e->target;
        if (slot < tsi_map_slots(m)) {
          double kn;
          void *ks = NULL;
          void *val = NULL;
          if (tsi_map_entry(m, slot, &kn, &ks, &val)
              && (ks == (void *)name || (ks != NULL && ts_str_eq((TsString *)ks, name)))) {
            return 1;
          }
        }
      }
    }
    if (__builtin_expect(!root_props->own_non_empty && root_props->static_has == NULL
                         && root_props->leaf_epoch == epoch && root_props->leaf_get != NULL
                         && !is_builtin_fn_prop(root, name), 0)) {
      return (root_props->leaf_has && root_props->leaf_has(root_props->leaf_target, name, 1) != 0)
                 ? 1
                 : 0;
    }
    return fn_prop_query_slow(root, root_props, name, 1, epoch);
  }
  return fn_prop_query_slow(root, root_props, name, 0, 0);
}

int32_t ts_fn_has_properties(void *value) {
  TsClosureRef *closure = function_property_receiver(value);
  return closure && closure->properties != NULL ? 1 : 0;
}

void *ts_class_find_home(void *value, void *entry) {
  if (!value || value == tsi_null) return value;
  TsClosureRef *c = ts_closure_identity(value);
  while (c != NULL) {
    if (c->code == entry) return c;
    ObjectProperties *props = c->properties;
    if (props != NULL && props->get == ts_function_property_get && props->value != NULL) {
      c = ts_closure_identity(props->value);
      continue;
    }
    break;
  }
  return ts_closure_identity(value);
}

void ts_function_set_statics(void *value, TsStaticPropGet get, TsStaticPropHas has) {
  TsClosureRef *closure = function_property_receiver(value);
  function_property_map(closure, tsi_unknown_ops);
  ObjectProperties *props = closure->properties;
  props->static_get = get;
  props->static_has = has;
  fn_proto_bump_epoch();
}

void ts_function_property_set_prototype(void *value, void *parent,
                                       const TsElemOps *ops, TsPropertyGet get,
                                       TsPropertyHas has) {
  TsClosureRef *closure = function_property_receiver(value);
  if (get == ts_function_property_get) {
    parent = ts_closure_identity(parent);
    TsClosureRef *current = parent;
    while (current) {
      if (current == closure) tsi_throw_named("TypeError", "cyclic prototype value");
      ObjectProperties *prototype = current->properties;
      current = prototype && prototype->get == ts_function_property_get ? prototype->value : NULL;
    }
  }
  closure_note_mutated(closure, parent, ops);
  function_property_map(closure, tsi_unknown_ops);
  if (parent && ops && ops->dup) ops->dup(parent);
  ObjectProperties *prototype = closure->properties;
  if (prototype->ops && prototype->ops->drop) prototype->ops->drop(prototype->value);
  prototype->value = parent;
  prototype->ops = ops;
  prototype->get = get;
  prototype->has = has;
  prototype->prototype_set = 1;
  fn_proto_bump_epoch();
}

// `Object.keys(null)`, which is node's `TypeError` in node's words. It answers
// a pointer so the call sits where the list of names would have.
__attribute__((cold)) void *ts_keys_of_nothing(void) {
  tsi_throw_named("TypeError", "Cannot convert undefined or null to object");
}

// Canonical persistent prototype singletons for `Object.prototype` and builtin
// / class prototypes. Each is a persistent (`TS_RC_PERSISTENT`) `TsMap` tagged
// under `TSI_UNK_REC` so `dup`/`drop` are no-ops (safe under `--rc-check`),
// `typeof` is `"object"`, `===` is pointer identity, and `Object.getPrototypeOf`
// walks cleanly: instance -> builtin/class proto -> Object.prototype -> null.
enum {
  TSI_PROTO_GENERIC = 0,
  TSI_PROTO_ARRAY = 1,
  TSI_PROTO_STRING = 2,
  TSI_PROTO_NUMBER = 3,
  TSI_PROTO_BOOLEAN = 4,
  TSI_PROTO_FUNCTION = 5,
  TSI_PROTO_DATE = 6,
  TSI_PROTO_REGEXP = 7,
  TSI_PROTO_MAP = 8,
  TSI_PROTO_SET = 9,
  TSI_PROTO_ERROR = 10,
  TSI_PROTO_SYMBOL = 11,
  TSI_PROTO_BIGINT = 12,
  TSI_PROTO_TYPED_ARRAY = 13,
  TSI_PROTO_PROMISE = 14,
  TSI_PROTO__N = 16
};

typedef struct ProtoSentinelTable {
  TsMap *object_proto;
  TsMap *builtins[TSI_PROTO__N];
  TsMap **classes;
  int64_t classes_cap;
} ProtoSentinelTable;

TSI_PER_THREAD(ProtoSentinelTable, proto_sentinels, {0});

static TsMap *make_proto_sentinel(void) {
  TsMap *m = ts_map_new(1, &ts_elem_str, tsi_unknown_ops);
  tsi_map_persist(m);
  return m;
}

static TsMap *object_proto_raw(void) {
  ProtoSentinelTable *t = TSI_HERE(proto_sentinels);
  if (!t->object_proto) t->object_proto = make_proto_sentinel();
  return t->object_proto;
}

void *ts_object_prototype(void);
void *ts_object_prototype(void) {
  return tsi_unknown(object_proto_raw(), TSI_UNK_REC);
}

void *ts_builtin_prototype(int64_t kind);
void *ts_builtin_prototype(int64_t kind) {
  ProtoSentinelTable *t = TSI_HERE(proto_sentinels);
  if (kind < 0) kind = TSI_PROTO_GENERIC;
  if (kind < TSI_PROTO__N) {
    if (!t->builtins[kind]) t->builtins[kind] = make_proto_sentinel();
    return tsi_unknown(t->builtins[kind], TSI_UNK_REC);
  }
  int64_t idx = kind - TSI_PROTO__N;
  if (idx >= t->classes_cap) {
    int64_t cap = t->classes_cap ? t->classes_cap * 2 : 16;
    while (cap <= idx) cap *= 2;
    TsMap **grown = calloc((size_t)cap, sizeof(TsMap *));
    if (!grown) trap("out of memory allocating prototype table");
    if (t->classes) {
      memcpy(grown, t->classes, (size_t)t->classes_cap * sizeof(TsMap *));
      free(t->classes);
    }
    t->classes = grown;
    t->classes_cap = cap;
  }
  if (!t->classes[idx]) t->classes[idx] = make_proto_sentinel();
  return tsi_unknown(t->classes[idx], TSI_UNK_REC);
}

static int is_builtin_proto_map(const ProtoSentinelTable *t, const void *bare) {
  for (int i = 0; i < TSI_PROTO__N; i++) {
    if (t->builtins[i] == bare) return 1;
  }
  for (int64_t i = 0; i < t->classes_cap; i++) {
    if (t->classes[i] == bare) return 1;
  }
  return 0;
}

void *ts_proto_of_unknown(void *u);
void *ts_proto_of_unknown(void *u) {
  if (!u) tsi_throw_named("TypeError", "Cannot convert undefined or null to object");
  const int slot = tsi_unknown_slot[(uintptr_t)u & 7];
  if (slot == TSI_UNK_NULL)
    tsi_throw_named("TypeError", "Cannot convert undefined or null to object");
  void *bare = (void *)((uintptr_t)u & ~(uintptr_t)7);
  switch (slot) {
    case TSI_UNK_REC: {
      ProtoSentinelTable *t = TSI_HERE(proto_sentinels);
      if (t->object_proto && bare == t->object_proto)
        return tsi_unknown(tsi_null, TSI_UNK_NULL);
      if (is_builtin_proto_map(t, bare))
        return ts_object_prototype();
      void *custom = ts_map_get_proto((TsMap *)bare);
      if (custom) return custom;
      if (ts_map_is_null_proto((const TsMap *)bare))
        return tsi_unknown(tsi_null, TSI_UNK_NULL);
      return ts_object_prototype();
    }
    case TSI_UNK_ARR: return ts_builtin_prototype(TSI_PROTO_ARRAY);
    case TSI_UNK_STR: return ts_builtin_prototype(TSI_PROTO_STRING);
    case TSI_UNK_NUM: return ts_builtin_prototype(TSI_PROTO_NUMBER);
    case TSI_UNK_BOOL: return ts_builtin_prototype(TSI_PROTO_BOOLEAN);
    case TSI_UNK_DESC: return ts_builtin_prototype(TSI_PROTO_GENERIC);
    default: return ts_object_prototype();
  }
}

void ts_check_initialized(void *value, TsString *message) {
  if (__builtin_expect(!value, 0)) tsi_throw_named("ReferenceError", tsi_cstr(message));
}

// What an assertion that turned out to be false does.
//
// `x!` says a value is there and nothing here can prove it, so the assertion
// is where it is looked at. node reaches the same point and throws a
// `TypeError` off the read that follows; what this replaces answered `0` for a
// length, or walked the null pointer and died in the runtime with nothing to
// say.
//
// It answers nothing and takes nothing, so the value stays in the hands that
// held it: a helper that took the pointer and gave it back would be a
// reference the caller then released twice.
__attribute__((cold)) [[noreturn]] void ts_null_assert(int32_t is_null);
__attribute__((cold)) [[noreturn]] void ts_null_assert(int32_t is_null) {
  tsi_throw_named("TypeError", is_null ? "Cannot read properties of null" : "Cannot read properties of undefined");
}

// A read through `!`, `x!.p` or `x![k]`, where `x` is not there: node's
// `TypeError` is the read's, naming the property it was after. The text is
// built in a buffer the thread keeps, since a key has no length limit and
// nothing after the throw could free one made here.
enum { NULL_READ, NULL_WRITE, NULL_IN };

__attribute__((cold)) [[noreturn]] static void null_access(int32_t is_null, TsString *key, int access) {
  static _Thread_local char *text = NULL;
  static _Thread_local size_t room = 0;
  const char *name = tsi_cstr(key);
  const size_t need = strlen(name) + 64;
  if (need > room) {
    char *grown = realloc(text, need);
    if (!grown) ts_null_assert(is_null);
    text = grown;
    room = need;
  }
  const char *absent = is_null ? "null" : "undefined";
  if (access == NULL_IN) snprintf(text, room, "Cannot use 'in' operator to search for '%s' in %s", name, absent);
  else
    snprintf(text, room, access == NULL_WRITE ? "Cannot set properties of %s (setting '%s')" : "Cannot read properties of %s (reading '%s')",
             absent, name);
  tsi_throw_named("TypeError", text);
}

__attribute__((cold)) [[noreturn]] void ts_null_read(int32_t is_null, TsString *key);
__attribute__((cold)) [[noreturn]] void ts_null_read(int32_t is_null, TsString *key) { null_access(is_null, key, NULL_READ); }

// A write through a receiver that is not there, which a method called with
// none makes: node's `TypeError` names the property it was setting.
__attribute__((cold)) [[noreturn]] void ts_null_write(int32_t is_null, TsString *key);
__attribute__((cold)) [[noreturn]] void ts_null_write(int32_t is_null, TsString *key) { null_access(is_null, key, NULL_WRITE); }

// `key in this` in the same method, which node refuses by its own name.
__attribute__((cold)) [[noreturn]] void ts_null_in(int32_t is_null, TsString *key);
__attribute__((cold)) [[noreturn]] void ts_null_in(int32_t is_null, TsString *key) { null_access(is_null, key, NULL_IN); }

// A write to a property that has a getter and no setter, which a module's
// strict mode makes a `TypeError` naming the property.
__attribute__((cold)) [[noreturn]] void ts_getter_only(TsString *key);
__attribute__((cold)) [[noreturn]] void ts_getter_only(TsString *key) {
  static _Thread_local char text[256];
  snprintf(text, sizeof text, "Cannot set property %s of #<Object> which has only a getter", tsi_cstr(key));
  tsi_throw_named("TypeError", text);
}

// A property read off a value `tsc` types `any`, `JSON.parse(text).name`: a
// record answers its entry and an array or a string its `length`, and any
// other value `undefined`, as node reads a property a value lacks. `null` and
// `undefined` throw the read's `TypeError`. The value is borrowed and what
// comes back is a reference of the caller's own.
void *ts_unknown_member(void *value, TsString *key);
void *ts_unknown_member(void *value, TsString *key) {
  const int slot = value ? tsi_unknown_slot[(uintptr_t)value & 7] : TSI_UNK_NULL;
  if (!value || slot == TSI_UNK_NULL) null_access(value != NULL, key, 0);
  void *bare = (void *)((uintptr_t)value & ~(uintptr_t)7);
  const int length = strcmp(tsi_cstr(key), "length") == 0;
  switch (slot) {
    case TSI_UNK_REC:
      return ts_map_property_get(bare, key, 1);
    case TSI_UNK_ARR:
      return length ? tsi_unknown_num((double)((TsArray *)bare)->len) : NULL;
    case TSI_UNK_STR:
      return length ? tsi_unknown_num((double)((TsString *)bare)->u16len) : NULL;
    default:
      return NULL;
  }
}

// A call through a function the program said is there, `f!()` or
// `(o.f as F)()`, which is not: node throws off the call rather than off a
// read, naming the callee.
__attribute__((cold)) [[noreturn]] void ts_not_a_function(TsString *message);
__attribute__((cold)) [[noreturn]] void ts_not_a_function(TsString *message) { tsi_throw_named("TypeError", tsi_cstr(message)); }

// A `TypeError` in node's words, where the compiler decided which one at the
// operation: `+` mixing a `bigint` with another type, or converting a symbol.
__attribute__((cold)) [[noreturn]] void ts_type_error(TsString *message);
__attribute__((cold)) [[noreturn]] void ts_type_error(TsString *message) { tsi_throw_named("TypeError", tsi_cstr(message)); }
__attribute__((cold)) [[noreturn]] void ts_range_error(TsString *message);
__attribute__((cold)) [[noreturn]] void ts_range_error(TsString *message) { tsi_throw_named("RangeError", tsi_cstr(message)); }

TS_ELEM_OPS(ts_elem_region, void, ts_region_dup, ts_region_free);

extern const TsElemOps ts_elem_symbol;
int32_t ts_dict_has_sym(TsMap *m, void *sym);

int32_t ts_is_js_object(void *v) {
  if (!v || v == tsi_null || !tsi_unknown_ready()) return 0;
#if TSI_NUM_INLINE
  if ((uintptr_t)v & TSI_NUM_MARK) return 0;
#endif
  const int slot = tsi_unknown_slot[(uintptr_t)v & 7];
  switch (slot) {
    case TSI_UNK_REC:
    case TSI_UNK_ARR:
      return 1;
    case TSI_UNK_DESC: {
      void *bare = (void *)((uintptr_t)v & ~(uintptr_t)7);
      int64_t id = -1;
      void *held = NULL;
      tsi_desc_unpack(bare, &id, &held);
      if (!held) return 0;
      if (id == tsi_bigint_desc) return 0;
      const TsElemOps *ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      if (ops == &ts_elem_bigint || ops == &ts_elem_symbol) return 0;
      return 1;
    }
    default:
      return 0;
  }
}

static _Thread_local void *tsi_method_id = NULL;
static _Thread_local void *tsi_method_this = NULL;

void ts_method_this_set(void *callee, void *recv) {
  if (recv && tsi_unknown_ops && tsi_unknown_ops->dup) tsi_unknown_ops->dup(recv);
  void *old = tsi_method_this;
  tsi_method_id = callee ? ts_closure_identity(callee) : NULL;
  tsi_method_this = recv;
  if (old && tsi_unknown_ops && tsi_unknown_ops->drop) tsi_unknown_ops->drop(old);
}

void *ts_method_this_take(void *callee) {
  void *id = callee ? ts_closure_identity(callee) : NULL;
  if (id != NULL && tsi_method_id == id) {
    void *v = tsi_method_this;
    tsi_method_id = NULL;
    tsi_method_this = NULL;
    return v;
  }
  return NULL;
}

void tsi_method_this_clear(void) {
  void *old = tsi_method_this;
  tsi_method_id = NULL;
  tsi_method_this = NULL;
  if (old && tsi_unknown_ops && tsi_unknown_ops->drop) tsi_unknown_ops->drop(old);
}

void ts_method_this_clear(void) {
  tsi_method_this_clear();
}

static int32_t dict_has_iterator(TsMap *m) {
  if (!m) return 0;
  if (ts_dict_has_sym(m, ts_symbol_well_known(3))) return 1;
  TsString k_iter = {
    .rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = 10,
    .data = "@@iterator", .u16len = 10, .hash = 0
  };
  if (ts_map_slot_str(m, &k_iter) != NULL) return 1;
  TsString k_sym = {
    .rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = 21,
    .data = "@@sym:Symbol.iterator", .u16len = 21, .hash = 0
  };
  if (ts_map_slot_str(m, &k_sym) != NULL) return 1;
  if (tsi_map_proto_has_sym(m, ts_symbol_well_known(3))) return 1;
  if (ts_map_proto_has(m, &k_iter) == 1) return 1;
  return ts_map_proto_has(m, &k_sym) == 1;
}

int32_t ts_val_has_iterator(void *v);

static int32_t ops_val_has_iterator(const TsElemOps *ops, void *held) {
  if (!ops || !held) return 0;
  if (ops == &ts_elem_map || ops == &ts_elem_array || ops == &ts_elem_iter || ops == &ts_elem_str)
    return 1;
  if (ops->dup && ops->dup == ts_elem_array.dup) return 1;
  if (ops == &ts_elem_rec) return dict_has_iterator((TsMap *)held);
  if (ops == &ts_elem_closure) {
    TsString k_iter = {
      .rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = 10,
      .data = "@@iterator", .u16len = 10, .hash = 0
    };
    if (ts_function_property_has(held, &k_iter)) return 1;
    TsString k_sym = {
      .rc = TS_RC_PERSISTENT, .kind = TS_STR_FLAT, .len = 21,
      .data = "@@sym:Symbol.iterator", .u16len = 21, .hash = 0
    };
    return ts_function_property_has(held, &k_sym);
  }
  if (ops == &ts_elem_iface) {
    if (held == tsi_null) return 0;
    const uint32_t kind = (uint32_t)ts_header(held)->kind;
    const uint32_t tag = kind & TS_KIND_MASK;
    if (tag == TS_OBJ_PLAIN) {
      if (plain_is_closure(kind)) return ops_val_has_iterator(&ts_elem_closure, held);
      return 0;
    }
    if (tag == TS_OBJ_DESC) {
      int64_t id = -1;
      void *inner = NULL;
      tsi_desc_unpack(held, &id, &inner);
      if (!inner) return 0;
      const TsElemOps *inner_ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      return ops_val_has_iterator(inner_ops, inner);
    }
    if (tag != TS_OBJ_IFACE) return 0;
    TsIface *w = (TsIface *)held;
    const TsElemOps *inner_ops = (const TsElemOps *)w->vt[0];
    return ops_val_has_iterator(inner_ops, w->data);
  }
  if (ops == &ts_elem_box || ops == &ts_elem_f64 || ops == &ts_elem_int || ops == &ts_elem_bool ||
      ops == &ts_elem_opt_num || ops == &ts_elem_nothing || ops == &ts_elem_region ||
      ops == &ts_elem_bigint)
    return 0;
  if (ops->any == TSI_ANY_UNKNOWN) return ts_val_has_iterator(held);
  if (ops->dup && (ops->child == TS_CHILD_HEAD || (ops->child == TS_CHILD_NONE && ops->any == TSI_ANY_NONE))) {
    const int32_t k = ((const TsCounted *)held)->kind;
    if (k == TS_OBJ_ITER || k == TS_OBJ_GEN || k == TS_OBJ_HEADERS ||
        k == TS_OBJ_PARAMS || k == TS_OBJ_FORMDATA ||
        (k & TS_KIND_MASK) == TS_OBJ_MAP || (k & TS_KIND_MASK) == TS_OBJ_ARRAY)
      return 1;
  }
  return 0;
}

int32_t ts_val_has_iterator(void *v) {
  if (!v || !tsi_unknown_ready()) return 0;
#if TSI_NUM_INLINE
  if ((uintptr_t)v & TSI_NUM_MARK) return 0;
#endif
  const int slot = tsi_unknown_slot[(uintptr_t)v & 7];
  void *bare = (void *)((uintptr_t)v & ~(uintptr_t)7);
  switch (slot) {
    case TSI_UNK_STR:
    case TSI_UNK_ARR:
      return 1;
    case TSI_UNK_REC:
      return dict_has_iterator((TsMap *)bare);
    case TSI_UNK_DESC: {
      int64_t id = -1;
      void *held = NULL;
      tsi_desc_unpack(bare, &id, &held);
      if (!held) return 0;
      const TsElemOps *ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      return ops_val_has_iterator(ops, held);
    }
    default:
      return 0;
  }
}

// Unwrap a witness `p` (or a tagged `unknown` carrying one) across nested
// `TsIface` and `vt.*.unknown` layers:
//   returns 1 and stores `*out` if the underlying value is `TS_OBJ_PLAIN`
//   returns 2 and stores `*out` if the underlying value is a `TsMap` (Record)
//   returns 0 otherwise.
int32_t ts_iface_unwrap(void *p, void **out) {
  *out = NULL;
  for (int depth = 0; depth < 16 && p && p != tsi_null; depth++) {
    if (((uintptr_t)p & 7u) != 0) {
      if (!tsi_unknown_ready()) return 0;
#if TSI_NUM_INLINE
      if ((uintptr_t)p & TSI_NUM_MARK) return 0;
#endif
      const int slot = tsi_unknown_slot[(uintptr_t)p & 7];
      void *bare = (void *)((uintptr_t)p & ~(uintptr_t)7);
      if (!bare) return 0;
      if (slot == TSI_UNK_REC) {
        *out = bare;
        return 2;
      }
      if (slot == TSI_UNK_DESC) {
        TsHeader *h = ts_header(bare);
        if ((h->kind & TS_KIND_MASK) == TS_OBJ_PLAIN) {
          *out = bare;
          return 1;
        }
        int64_t id = 0;
        void *held = NULL;
        tsi_desc_unpack(bare, &id, &held);
        if (!held || held == tsi_null) return 0;
        const TsElemOps *iops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
        if (iops == &ts_elem_iface) {
          p = held;
          continue;
        }
        if (iops && (iops == &ts_elem_rec || iops->dup == ts_elem_rec.dup)) {
          *out = held;
          return 2;
        }
        if (iops && iops->dup == ts_obj_dup && (ts_header(held)->kind & TS_KIND_MASK) == TS_OBJ_PLAIN) {
          *out = held;
          return 1;
        }
      }
      return 0;
    }
    const TsHeader *h = ts_header(p);
    const uint32_t tag = (uint32_t)h->kind & TS_KIND_MASK;
    if (tag == TS_OBJ_PLAIN) {
      *out = p;
      return 1;
    }
    if (tag == TS_OBJ_DESC) {
      return tsi_iface_desc_unwrap(p, out);
    }
    if (tag != TS_OBJ_IFACE) return 0;
    TsIface *w = (TsIface *)p;
    const TsElemOps *ops = (const TsElemOps *)w->vt[0];
    if (!ops || !w->data || w->data == tsi_null) return 0;
    if (ops == &ts_elem_iface) {
      p = w->data;
      continue;
    }
    if (ops == &ts_elem_rec || ops->dup == ts_elem_rec.dup) {
      *out = w->data;
      return 2;
    }
    if (ops->dup == ts_obj_dup) {
      if ((ts_header(w->data)->kind & TS_KIND_MASK) == TS_OBJ_PLAIN) {
        *out = w->data;
        return 1;
      }
      return 0;
    }
    if (ops->any == TSI_ANY_UNKNOWN && tsi_unknown_ready()) {
      p = w->data;
      continue;
    }
    return 0;
  }
  return 0;
}

void *ts_proxy_new(void *target, void *get_trap, void *has_trap, void *set_trap);
void *ts_proxy_new(void *target, void *get_trap, void *has_trap, void *set_trap) {
  (void)get_trap;
  (void)has_trap;
  (void)set_trap;
  if (target && tsi_unknown_ops && tsi_unknown_ops->dup) tsi_unknown_ops->dup(target);
  return target;
}

typedef struct ErrorPropEntry {
  void *err;
  TsMap *props;
} ErrorPropEntry;

static pthread_mutex_t error_props_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_once_t error_props_once = PTHREAD_ONCE_INIT;
static ErrorPropEntry *error_props_entries = NULL;
static size_t error_props_len = 0;
static size_t error_props_cap = 0;

static void error_props_finish(void) {
  for (;;) {
    pthread_mutex_lock(&error_props_lock);
    if (error_props_len == 0) {
      free(error_props_entries);
      error_props_entries = NULL;
      error_props_cap = 0;
      pthread_mutex_unlock(&error_props_lock);
      return;
    }
    TsMap *m = error_props_entries[--error_props_len].props;
    __atomic_fetch_sub(&error_props_active, 1, __ATOMIC_RELAXED);
    pthread_mutex_unlock(&error_props_lock);
    ts_map_drop(m);
  }
}

static void error_props_register_finish(void) {
  atexit(error_props_finish);
}

static void error_props_forget(void *err) {
  TsMap *m = NULL;
  pthread_mutex_lock(&error_props_lock);
  for (size_t i = 0; i < error_props_len; i++) {
    if (error_props_entries[i].err == err) {
      m = error_props_entries[i].props;
      error_props_entries[i] = error_props_entries[--error_props_len];
      __atomic_fetch_sub(&error_props_active, 1, __ATOMIC_RELAXED);
      break;
    }
  }
  pthread_mutex_unlock(&error_props_lock);
  if (m) ts_map_drop(m);
}

void ts_error_set_prop(void *err, TsString *key, void *val);
void ts_error_set_prop(void *err, TsString *key, void *val) {
  if (!err || err == tsi_null || !key || !tsi_unknown_ready()) return;
  pthread_once(&error_props_once, error_props_register_finish);
  pthread_mutex_lock(&error_props_lock);
  TsMap *m = NULL;
  for (size_t i = 0; i < error_props_len; i++) {
    if (error_props_entries[i].err == err) {
      m = error_props_entries[i].props;
      break;
    }
  }
  if (!m) {
    if (error_props_len == error_props_cap) {
      size_t cap = error_props_cap ? error_props_cap * 2 : 16;
      ErrorPropEntry *grown = realloc(error_props_entries, cap * sizeof *grown);
      if (!grown) {
        pthread_mutex_unlock(&error_props_lock);
        trap("out of memory storing error property");
      }
      error_props_entries = grown;
      error_props_cap = cap;
    }
    m = ts_map_new(1, &ts_elem_str, tsi_unknown_ops);
    error_props_entries[error_props_len++] = (ErrorPropEntry){err, m};
    __atomic_fetch_add(&error_props_active, 1, __ATOMIC_RELAXED);
  }
  ts_map_dup(m);
  pthread_mutex_unlock(&error_props_lock);
  ts_map_set_value(m, 0, key, (uint64_t)(uintptr_t)val);
  ts_map_drop(m);
}

void *ts_error_get_prop(void *err, TsString *key);
void *ts_error_get_prop(void *err, TsString *key) {
  if (!err || err == tsi_null || !key || !tsi_unknown_ready()) return NULL;
  if (__atomic_load_n(&error_props_active, __ATOMIC_RELAXED) == 0) return NULL;
  pthread_mutex_lock(&error_props_lock);
  TsMap *m = NULL;
  for (size_t i = 0; i < error_props_len; i++) {
    if (error_props_entries[i].err == err) {
      m = error_props_entries[i].props;
      break;
    }
  }
  void *val = NULL;
  if (m) {
    uint64_t *slot = ts_map_slot_str(m, key);
    if (slot) {
      val = tsi_word_ptr(*slot);
      if (val && tsi_unknown_ops && tsi_unknown_ops->dup) tsi_unknown_ops->dup(val);
    }
  }
  pthread_mutex_unlock(&error_props_lock);
  return val;
}
