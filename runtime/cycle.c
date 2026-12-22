// Collecting the one thing counting cannot: a group of objects that keep each
// other alive and nothing else can reach.
//
// The algorithm is Bacon and Rajan's synchronous cycle collection, which asks
// the question counting already almost answers. A release that reaches zero
// frees; a release that does not reach zero is the only way a cycle can become
// garbage, so those objects go in a buffer. When enough have gathered, each is
// trial-decremented through its children: an object whose count reaches zero
// under that is reachable only from inside the group, and a group where every
// count reached zero is garbage however many references its members hold.
//
// Three things keep it cheap here, and all three come from the compiler knowing
// the whole program.
//
// **Nearly nothing is a candidate.** `crates/ferrits/src/cycle.rs` works out which layouts can
// reach themselves at all. A `Particle { x: number; y: number }` cannot, so its
// release is exactly what it was and it never comes here. Of the two hundred
// and twenty-one programs in `examples/` and `benchmarks/`, four have a layout
// that can.
//
// **The traversal is emitted, not discovered.** Each layout the walk can reach
// carries a number in its `kind` word, and the compiler writes a `trace` for it
// beside the `drop` it already writes. There is no header to grow: the number
// goes in bits the word already had spare.
//
// A cycle running through a promise is still not collected. The
// reference such a value holds is never trial-decremented, so everything
// behind it looks externally referenced and survives, which is the direction a
// conservative collector has to err in.
//
// A closure *is* walked through, and it is the one value here whose traversal
// the compiler does not write: its five words are the runtime's layout, so
// `ts.trace.Closure` reads the environment out of `%TsClosure` by name. A
// closure the runtime built rather than the compiler carries no layout number
// and is not followed, which is why the release of a slot of function type
// asks `tsi_traceable` rather than assuming either answer. A captured
// variable something assigns to is a cell, and a cell whose contents can reach
// a cycle carries a layout number of its own, so the walk goes through it.
//
// **The invariant the whole file rests on: a traceable value is never
// persistent.** It cannot be tested for, because the trial decrement takes a
// garbage object's count to zero and zero is what persistent means. So it is
// arranged instead. A value the compiler laid out carries `TS_TRACED` only when
// `ts_alloc` made it, and an array is only walkable when its elements are
// traced, which the persistent arrays the runtime keeps are not.
// `--rc-check` asserts it rather than trusting it.

#include "rt.h"

#include <pthread.h>

#include "collections.h"
#include "event.h"
#include "stream.h"
#include "stream_wrap.h"

// One entry per layout the walk can reach, written by the emitter.
//
// A program with no cyclic layout links `fallback.c`'s empty one instead.
extern const TsTraceEntry tsi_trace_table[];
extern const int32_t tsi_trace_count;

// Everything the collector keeps, one per thread. One structure rather than a
// thread-local apiece, because on Darwin every thread-local is reached through
// a call into `_tlv_get_addr`, once per variable: a candidate's buffering read
// five of them and paid five calls, where one structure is one call a function.
static const size_t roots_floor = 8192;
static const size_t roots_idle_max = 65536;

struct Collector {
  // The candidate roots, and how many may gather before a collection runs.
  //
  // Growable rather than fixed, because a program that makes many cycles at
  // once should collect once rather than many times, and because a root
  // dropped for lack of room is a leak.
  TsCounted **roots;
  size_t roots_head, roots_len, roots_cap;
  // Buffered roots whose own release already reached zero (`TS_BLACK && rc == 0`)
  // and missed `TS_RECLAIM_WINDOW`; compacted once enough accumulate so RSS
  // stays flat without running a full cycle walk.
  size_t dead_roots;
  //
  // The limit grows with the graph a collection had to walk. A root's trial
  // decrement reaches everything behind it, and behind one node of a syntax
  // tree with parent links is the whole tree: at a fixed 8,192 roots a program
  // holding a two-million-node tree walked it once per 8,192 releases, which
  // was a seventh of checking `lib.dom.d.ts`. Waiting for as many roots as the
  // last walk visited makes the walking linear in the releases that paid for
  // it, the way CPython's generation thresholds and every tracing collector's
  // heap growth factor do. Four times rather than once: a program building a
  // tree it keeps to the end walks it a quarter as often, and the garbage a
  // cycle holds waits at most four times as long.
  size_t roots_limit;
  size_t idle_floor;
  size_t traced;
  // Set while a collection is running: one while it walks, when a release from
  // inside it buffers nothing, and two while the doomed let go of what they
  // hold, when one that does not reach zero is buffered like any other. A
  // young collection's doomed values release the old ones they point at, and
  // an old value whose count went down is exactly what may have become a dead
  // cycle.
  int collecting;

  // Generations, CPython's answer to a trial decrement that walks everything
  // behind a root. A value a full collection found alive is marked `TS_OLD`,
  // and a young collection treats an old value as referenced from outside: it
  // neither walks into one nor takes its count, which can only keep garbage
  // longer, never free something alive. A checker's types, symbols and links
  // were walked again by every collection to free none of them; now they are
  // walked when what the young collections walked again reaches a quarter of
  // what the last full one found alive, which is the shape of CPython's rule
  // for its oldest generation.
  int young;
  size_t old_population;
  // What the young collections since the last full one walked again. Once
  // that is a quarter of what the full one found alive, another full one costs
  // less than the walking it saves, and it makes those survivors old.
  size_t young_walked;
  // The old roots a young collection leaves buffered for a full one.
  TsCounted **old_roots;
  size_t old_roots_cap;
  // Old roots a young collection left in the buffer, so the next one is full
  // when they would otherwise fill it and every release would start a walk
  // that cannot take them.
  int full_due;

  // The white values, gathered rather than freed as they are found.
  //
  // Freeing during the walk would read the colour of a block that had already
  // gone back: two paths into one value is ordinary, and the second reads what
  // the first freed. Gathering costs one pointer a value and leaves the walk
  // reading only live memory.
  TsCounted **doomed;
  size_t doomed_len, doomed_cap;

  // The walk's work list, kept from one collection to the next so that once
  // it has grown to the graph's width a collection allocates nothing for it.
  TsTrace walk;
  // The members of every group the marking walk could not doom on its own,
  // still gray, for the survivors' walk to sort out.
  TsTrace open;

  int finish_registered;
};

TSI_PER_THREAD(struct Collector, cc_of, {.roots_limit = 8192, .idle_floor = 8192});
#define cc (*TSI_HERE(cc_of))


static inline int is_old(const TsCounted *h) {
  return ((uint32_t)h->kind & TS_OLD) != 0;
}

static inline uint32_t colour_of(const TsCounted *h) {
  return (uint32_t)h->kind & TS_COLOUR_MASK;
}

static inline void set_colour(TsCounted *h, uint32_t c) {
  h->kind = (int32_t)(((uint32_t)h->kind & ~TS_COLOUR_MASK) | c);
}

static inline void set_buffered(TsCounted *h, int on) {
  h->kind = (int32_t)(on ? ((uint32_t)h->kind | TS_BUFFERED)
                         : ((uint32_t)h->kind & ~TS_BUFFERED));
}

// The entry for a value the compiler laid out, or null.
static const TsTraceEntry *entry_of(const TsCounted *h) {
  if (((uint32_t)h->kind & TS_TRACED) == 0) return NULL;
  if (((uint32_t)h->kind & TS_KIND_MASK) != TS_OBJ_PLAIN) return NULL;
  int32_t id = TS_KIND_TAG(h->kind);
  if (id < 0 || id >= tsi_trace_count) return NULL;
  const TsTraceEntry *e = &tsi_trace_table[id];
  return e->trace ? e : NULL;
}

// The entry of a layout the compiler numbered, asked first wherever the
// collector dispatches on what a value is, because that is what most of them
// are. Maps, arrays, and witnesses carry `TS_TRACED` as well and are not layouts.
static inline const TsTraceEntry *layout_of(const TsCounted *h) {
  const uint32_t kind = (uint32_t)h->kind;
  if (!(kind & TS_TRACED)) return NULL;
  const uint32_t k = kind & TS_KIND_MASK;
  if (k != TS_OBJ_PLAIN) return NULL;
  const int32_t id = TS_KIND_TAG(kind);
  return id < tsi_trace_count ? &tsi_trace_table[id] : NULL;
}

static inline int is_array(const TsCounted *h) {
  return (h->kind & TS_KIND_MASK) == TS_OBJ_ARRAY;
}

static inline int is_map(const TsCounted *h) {
  return (h->kind & TS_KIND_MASK) == TS_OBJ_MAP;
}

// The second value the runtime lays out that the walk goes through, and the
// reason for it: an `EventTarget`'s registrations hold closures, and a
// listener that captured the target it was registered on is the cycle every
// emitter makes. The four builtin emitters answer that cycle by releasing
// their lists when the socket closes; the standard gives an `EventTarget` no
// such moment, so this is the answer for one.
static inline int is_target(const TsCounted *h) {
  return (h->kind & TS_KIND_MASK) == TS_OBJ_TARGET;
}

// A web stream over a source or a sink the program wrote, which holds that
// object's functions. They capture the controller, which is the stream, so
// `start(c) { controller = c }` is a cycle; the standard lets go of them once
// the stream ends, and one dropped before it ends is this file's to find.
//
// node's stream handle is the same shape: a socket holds its handle and the
// handle holds the socket's `onread`, which captures the socket.
static inline int is_web_stream(const TsCounted *h) {
  int kind = h->kind & TS_KIND_MASK;
  return kind == TS_OBJ_STREAM || kind == TS_OBJ_WRITABLE || (TS_HAS_SOCKETS && kind == TS_OBJ_STREAM_WRAP);
}

// An array, as its count. The two share their first two fields by
// construction, which is what the alignment warning cannot see.
static inline TsArray *as_array(const TsCounted *h) {
  return (TsArray *)__builtin_assume_aligned((void *)(uintptr_t)h, alignof(TsArray));
}

// Described boxes and structural witnesses each own one value. Both use
// the receiver's existing element operations for traversal and release.
extern const TsElemOps *const tsi_desc_ops[];
extern const int32_t tsi_desc_count;

static int is_value_wrapper(const TsCounted *h) {
  int kind = h->kind & TS_KIND_MASK;
  return kind == TS_OBJ_DESC || kind == TS_OBJ_IFACE;
}

static const TsElemOps *wrapped_ops(const TsCounted *h) {
  if ((h->kind & TS_KIND_MASK) == TS_OBJ_IFACE) {
    const TsIface *w = (const TsIface *)(const void *)((const char *)h + TS_HDR);
    return w->vt[0];
  }
  int64_t id;
  memcpy(&id, (const char *)h + TS_HDR, sizeof id);
  return id >= 0 && id < tsi_desc_count ? tsi_desc_ops[id] : NULL;
}

static void *wrapped_value(const TsCounted *h) {
  int offset = (h->kind & TS_KIND_MASK) == TS_OBJ_IFACE ? 0 : 8;
  return ts_load_ptr((const char *)h + TS_HDR + offset);
}

// Whether the walk can follow this value.
//
// Structural, and deliberately says nothing about the count: see the invariant
// at the top. `TS_TRACED` answers for a layout the compiler numbered and for a
// map of traced values, which are most of what a walk meets, so the answer is
// one bit before anything is looked up. An array carries no layout number, its
// traversal being the same whatever its elements are; what says its elements
// are references the walk can follow is the element operations, which is the
// same thing its release reads.
__attribute__((noinline)) static int traceable_by_kind(const TsCounted *h) {
  switch (h->kind & TS_KIND_MASK) {
  case TS_OBJ_ARRAY: {
    const TsArray *a = as_array(h);
    if ((uint32_t)h->kind & TS_ARRAY_VIEW) return 1;
    // A published array is immortal and walked by nobody; a layout and a
    // table say the same by losing `TS_TRACED` when they are published.
    return a->eops && a->eops->child != TS_CHILD_NONE && !a->owner
           && ((uint32_t)h->kind & TS_ARRAY_PUBLISHED) == 0;
  }
  case TS_OBJ_DESC: {
    const int32_t rc = tsi_rc_read(&h->rc);
    if (rc < 0 || (rc == TS_RC_PERSISTENT && colour_of(h) == TS_BLACK)) return 0;
    const TsElemOps *ops = wrapped_ops(h);
    return ops && ops->child != TS_CHILD_NONE;
  }
  case TS_OBJ_TARGET: return 1;
  case TS_OBJ_STREAM: return tsi_stream_traced(h);
  case TS_OBJ_WRITABLE: return tsi_writable_traced(h);
#if TS_HAS_SOCKETS
  case TS_OBJ_STREAM_WRAP: return tsi_stream_wrap_traced(h);
#endif
  default: return 0;
  }
}

static inline int traceable(const TsCounted *h) {
  if (!h) return 0;
  if ((uint32_t)h->kind & TS_TRACED) return 1;
  return traceable_by_kind(h);
}

int32_t tsi_traceable(TsCounted *h) { return traceable(h); }

// An empty non-view array has out-degree zero in the cycle graph at collection
// time, so it cannot lie on a cycle. Its owner's `release_white` sees it is not
// doomed (`TS_BLACK != TS_GRAY`) and drops it normally via `ts_array_drop`.
static inline int is_empty_plain_array(const TsCounted *h, uint32_t kind) {
  return (kind & TS_KIND_MASK) == TS_OBJ_ARRAY
         && (kind & TS_ARRAY_VIEW) == 0
         && as_array(h)->len == 0;
}

// Whether the collection running now walks into a value. A traceable value
// outside the walk is an old one during a young collection, or an empty array.
static inline int followed(const struct Collector *k, const TsCounted *h) {
  if (!h) return 0;
  const uint32_t kind = (uint32_t)h->kind;
  if (k->young && (kind & TS_OLD)) return 0;
  if (is_empty_plain_array(h, kind)) return 0;
  if (kind & TS_TRACED) return 1;
  return traceable_by_kind(h);
}

// Whether a child is itself on the doomed list, which is what a doomed value's
// release asks of each one: a doomed child gave up the reference the trial
// decrement took, and every other child is still owed it, `restore_edges`
// having given back the count the walk took from a live one. Doomed is gray,
// a colour no value keeps once the scan is over and only a value the walk
// followed ever has, so the colour is the whole answer. Asking whether the
// value is traceable as well would be asking a question whose answer the
// sweep changes: a stream's release lets go of its callbacks, and from then on
// it reads as one the walk never follows, so a doomed stream released before
// a value holding it would be released twice.
static inline int doomed(const TsCounted *h) {
  return h && colour_of(h) == TS_GRAY;
}

int32_t tsi_doomed(TsCounted *h) { return doomed(h); }

// Only a value the collector offered itself should ever be a root, which is
// what says the layout analysis and the emitted release agree.
#ifdef TS_RC_CHECK
static void check_traceable(const TsCounted *h) {
  if (!traceable(h)) {
    fprintf(stderr,
            "ferrits: an untraceable value was buffered: kind=%08x rc=%d\n",
            (unsigned)h->kind, h->rc);
    abort();
  }
}
#else
static inline void check_traceable(const TsCounted *h) { (void)h; }
#endif

// Adds every child of a value to the list, traceable or not.
//
// The filter is the pass's, applied as each child comes off the list, because
// the emitted traversal knows a field's type and not what the value in it
// turned out to be: a class the escape analysis put in a frame has a zeroed
// header and no layout number, and it arrives here through a field of exactly
// the type that does.
static inline void trace_entry(const TsTraceEntry *e, TsCounted *h, TsTrace *t) {
  if (e->trace) {
    e->trace(h, t);
    return;
  }
  const char *obj = (const char *)h + TS_HDR;
  const TsTraceField *f = e->fields;
  for (uint32_t i = 0, n = e->field_count; i < n; i++) {
    void *v = ts_load_ptr(obj + f[i].offset);
    if (v) tsi_trace_push(t, tsi_child_of(v, (int32_t)f[i].child));
  }
}

__attribute__((noinline, cold)) static void children_slow(TsCounted *h, TsTrace *t) {
  switch (h->kind & TS_KIND_MASK) {
  case TS_OBJ_DESC:
  case TS_OBJ_IFACE: {
    const TsElemOps *ops = wrapped_ops(h);
    if (ops) tsi_trace_push(t, tsi_child_of(wrapped_value(h), ops->child));
    return;
  }
  case TS_OBJ_ARRAY: {
    TsArray *a = as_array(h);
    if ((uint32_t)a->kind & TS_ARRAY_VIEW) {
      TsArrayView *v = (TsArrayView *)(void *)a;
      if (v->backing) tsi_trace_push(t, (TsCounted *)v->backing);
      return;
    }
    const char *at = a->data;
    const int64_t w = a->elem_size;
    const int32_t child = a->eops->child;
    for (int64_t i = 0, n = a->len; i < n; i++, at += w)
      tsi_trace_push(t, tsi_child_of(ts_load_ptr(at), child));
    return;
  }
  case TS_OBJ_MAP: tsi_map_trace((TsMap *)h, t); return;
  case TS_OBJ_TARGET: tsi_target_trace(h, t); return;
  case TS_OBJ_STREAM: tsi_stream_trace(h, t); return;
  case TS_OBJ_WRITABLE: tsi_writable_trace(h, t); return;
#if TS_HAS_SOCKETS
  case TS_OBJ_STREAM_WRAP: tsi_stream_wrap_trace(h, t); return;
#endif
  default: {
    const TsTraceEntry *e = entry_of(h);
    if (e) trace_entry(e, h, t);
  }
  }
}

static void children(TsCounted *h, TsTrace *t) {
  const TsTraceEntry *layout = layout_of(h);
  if (layout) {
    trace_entry(layout, h, t);
    return;
  }
  if (is_array(h) && !((uint32_t)h->kind & TS_ARRAY_VIEW)) {
    TsArray *a = as_array(h);
    const int64_t n = a->len;
    const int32_t child = a->eops->child;
    if (child == TS_CHILD_OBJECT && a->elem_size == TS_PTR) {
      const char *at = a->data;
      for (int64_t i = 0; i < n; i++, at += TS_PTR) {
        void *v = ts_load_ptr(at);
        if (v) tsi_trace_push(t, (TsCounted *)__builtin_assume_aligned((char *)v - TS_HDR, TS_HDR));
      }
      return;
    }
    if (child == TS_CHILD_HEAD && a->elem_size == TS_PTR) {
      const char *at = a->data;
      for (int64_t i = 0; i < n; i++, at += TS_PTR) {
        TsCounted *v = (TsCounted *)ts_load_ptr(at);
        if (v) tsi_trace_push(t, v);
      }
      return;
    }
  }
  children_slow(h, t);
}

// The slow half of a push, out of line so the half every traversal inlines is
// a compare and a store. A list that cannot grow stops the program: a child
// left off it in the restoring pass is a count left trial-decremented, which
// frees a value that is still held.
__attribute__((noinline, cold)) static void trace_grow(TsTrace *t) {
  size_t want = t->cap ? t->cap * 2 : 1024;
  TsCounted **grown = realloc(t->data, want * sizeof *grown);
  if (!grown) {
    fputs("ferrits: out of memory\n", stderr);
    abort();
  }
  t->data = grown;
  t->cap = want;
}

void tsi_trace_push(TsTrace *t, TsCounted *c) {
  if (!c) return;
  if (t->len == t->cap) trace_grow(t);
  t->data[t->len++] = c;
}

static inline TsCounted *trace_pop(TsTrace *t) { return t->data[--t->len]; }

// ------------------------------------------------------------ the buffer

__attribute__((noinline, cold)) static int roots_grow(struct Collector *k) {
  if (k->roots_head > 0) {
    size_t kept = 0;
    TsCounted **const roots = k->roots;
    for (size_t i = k->roots_head, n = k->roots_len; i < n; i++) {
      if (roots[i]) roots[kept++] = roots[i];
    }
    k->roots_head = 0;
    k->roots_len = kept;
    if (kept * 4 < k->roots_cap * 3) return 1;
  }
  size_t want = k->roots_cap ? k->roots_cap * 2 : 1024;
  TsCounted **grown = realloc(k->roots, want * sizeof *grown);
  // No room for one more root is a cycle that stays. It is not a reason to
  // stop the program.
  if (!grown) return k->roots_len < k->roots_cap;
  k->roots = grown;
  k->roots_cap = want;
  return 1;
}

static inline void roots_push(struct Collector *k, TsCounted *h) {
  if (__builtin_expect(k->roots_len == k->roots_cap, 0)) {
    if (!roots_grow(k)) return;
  }
  k->roots[k->roots_len++] = h;
}

__attribute__((noinline, cold)) static void sweep_dead_roots(struct Collector *k);

__attribute__((noinline, cold)) static void cycle_check_limit(struct Collector *k) {
  if ((k->dead_roots > 0 || k->roots_head > 0) && !k->collecting) sweep_dead_roots(k);
  if (k->roots_len - k->roots_head >= k->roots_limit) tsi_collect_cycles();
}

// A release that did not reach zero, on a value whose layout can reach itself.
// This is the whole of what the hot path pays, and only the layouts
// `crates/ferrits/src/cycle.rs` named ever reach it.
// Registered the first time anything is buffered rather than at start-up, so a
// program with no cyclic layout has no handler at all. It runs before the leak
// checker's, `atexit` being last in first out and this one registered from
// inside `main`.
static pthread_once_t finish_once = PTHREAD_ONCE_INIT;

static void register_finish(void) { atexit(tsi_cycle_finish); }

// The collector is found once per call: each `cc` is a load of whether
// threads have started, and the compiler may not fold atomic loads together.
__attribute__((noinline)) void tsi_cycle_candidate(TsCounted *h) {
  // Most releases of a value that may be in a cycle are of one already
  // buffered, a listener or a stream's callback handed round once per
  // chunk, and that answer is in the header: asked before the collector,
  // which on Darwin is a call to reach.
  if (!h || tsi_rc_read(&h->rc) <= 0) return;
  const uint32_t kind = (uint32_t)h->kind;
  if (kind & TS_BUFFERED) return;
  struct Collector *const k = &cc;
  if (__builtin_expect(k->collecting == 1, 0)) return;
  check_traceable(h);
  if (__builtin_expect(!k->finish_registered, 0)) {
    k->finish_registered = 1;
    pthread_once(&finish_once, register_finish);
  }
  h->kind = (int32_t)(kind | TS_PURPLE | TS_BUFFERED);
  roots_push(k, h);
  tsi_stat_cycle(TS_CYS_BUFFERED, 1);
  if (__builtin_expect(k->roots_len - k->roots_head >= k->roots_limit, 0)) {
    cycle_check_limit(k);
  }
}

// The block of a value whose children have already been released, using the
// caller's already-loaded `kind` word to avoid a store-to-load reload right
// after clearing `TS_BUFFERED`.
static inline void free_block_kind(TsCounted *h, uint32_t kind) {
  const uint32_t tag = kind & TS_KIND_MASK;
  if (tag == TS_OBJ_IFACE) {
    ts_free((char *)h + TS_HDR, (int64_t)sizeof(TsIface));
    return;
  }
  if (tag == TS_OBJ_DESC) {
    ts_free((char *)h + TS_HDR, 16);
    return;
  }
  if ((kind & (TS_TRACED | TS_KIND_MASK)) == (TS_TRACED | TS_OBJ_PLAIN)) {
    const int32_t id = TS_KIND_TAG(kind);
    if (id >= 0 && id < tsi_trace_count) {
      ts_free((char *)h + TS_HDR, tsi_trace_table[id].size);
      return;
    }
  }
  if (tag == TS_OBJ_ARRAY) {
    tsi_array_free_blocks(as_array(h));
    return;
  }
  if (tag == TS_OBJ_MAP) {
    tsi_map_free_blocks((TsMap *)h);
    return;
  }
  const TsTraceEntry *e = entry_of(h);
  if (e) ts_free((char *)h + TS_HDR, e->size);
}

static void free_block(TsCounted *h) {
  free_block_kind(h, (uint32_t)h->kind);
}

// A release that reached zero, on a value the collector may be holding.
//
// Bacon and Rajan's rule, and the one `--rc-check` found missing: a value
// waiting in the buffer is not freed by its own release. The buffer still
// names it, and the pass that reads it next would be reading a block that had
// gone back to the allocator and been handed out again. Its children are
// released either way; only the block waits.
//
// Most of those were put there a moment ago, though: a server's request
// buffers its context and its closures as references to them come and go, and
// lets go of all of them as it ends. One found among the last few entries
// comes back out and its block is freed now, rather than waiting for a
// collection that had nothing to do but free a request's worth of them.
#define TS_RECLAIM_WINDOW 32
#define TS_FIFO_WINDOW 8
// Compact buffered roots whose own release already reached zero without
// running a cycle walk.
__attribute__((noinline, cold)) static void sweep_dead_roots(struct Collector *k) {
  size_t kept = 0;
  const size_t n = k->roots_len;
  TsCounted **const roots = k->roots;
  for (size_t i = k->roots_head; i < n; i++) {
    if (i + 8 < n && roots[i + 8]) __builtin_prefetch(roots[i + 8], 1, 3);
    TsCounted *h = roots[i];
    if (!h) continue;
    const uint32_t kind = (uint32_t)h->kind;
    if ((kind & TS_COLOUR_MASK) == TS_BLACK && h->rc == 0) {
      const uint32_t cleared = kind & ~TS_BUFFERED;
      h->kind = (int32_t)cleared;
      free_block_kind(h, cleared);
    } else {
      roots[kept++] = h;
    }
  }
  k->roots_head = 0;
  k->roots_len = kept;
  k->dead_roots = 0;
}

static inline void reclaim_root_at(struct Collector *k, TsCounted *h, size_t idx, uint32_t kind) {
  TsCounted **const roots = k->roots;
  size_t len = k->roots_len;
  const size_t head = k->roots_head;
  TsCounted *tail = roots[--len];
  if (idx < len) {
    roots[idx] = tail;
  }
  while (len > head && roots[len - 1] == NULL) len--;
  if (len == head) {
    k->roots_head = 0;
    k->roots_len = 0;
  } else {
    k->roots_len = len;
  }
  const uint32_t cleared = kind & ~TS_BUFFERED;
  h->kind = (int32_t)cleared;
  free_block_kind(h, cleared);
}

// Reached only for a block the collector is holding, which a drop tests for
// in line first, so it stays out of the drop's own code.
void tsi_cycle_free(TsCounted *h) {
  const uint32_t kind = ((uint32_t)h->kind & ~TS_COLOUR_MASK) | TS_BLACK;
  if (__builtin_expect((kind & TS_BUFFERED) == 0, 0)) {
    h->kind = (int32_t)kind;
    free_block_kind(h, kind);
    return;
  }
  struct Collector *const k = &cc;
  if (__builtin_expect(k->collecting != 0, 0)) {
    h->kind = (int32_t)kind;
    return;
  }
  TsCounted **const roots = k->roots;
  const size_t n = k->roots_len;
  size_t head = k->roots_head;
  // 0. Instant LIFO-top fast path: most buffered temporaries die immediately.
  if (__builtin_expect(n > head && roots[n - 1] == h, 1)) {
    size_t len = n - 1;
    if (len == head) {
      k->roots_head = 0;
      k->roots_len = 0;
    } else {
      k->roots_len = len;
    }
    const uint32_t cleared = kind & ~TS_BUFFERED;
    h->kind = (int32_t)cleared;
    free_block_kind(h, cleared);
    return;
  }
  // 1. LIFO tail window: last TS_RECLAIM_WINDOW entries down to roots_head.
  const size_t low = n - head > TS_RECLAIM_WINDOW ? n - TS_RECLAIM_WINDOW : head;
  for (size_t i = n; i-- > low;) {
    if (roots[i] == h) {
      reclaim_root_at(k, h, i, kind);
      return;
    }
  }
  // 2. FIFO head window: advance past leading NULLs, then scan up to TS_FIFO_WINDOW.
  while (head < n && roots[head] == NULL) head++;
  if (head == n) {
    k->roots_head = 0;
    k->roots_len = 0;
  } else {
    k->roots_head = head;
    if (head < low) {
      const size_t hi = low - head > TS_FIFO_WINDOW ? head + TS_FIFO_WINDOW : low;
      for (size_t j = head; j < hi; j++) {
        if (roots[j] == h) {
          roots[j] = NULL;
          while (head < n && roots[head] == NULL) head++;
          if (head == n) {
            k->roots_head = 0;
            k->roots_len = 0;
          } else {
            k->roots_head = head;
          }
          const uint32_t cleared = kind & ~TS_BUFFERED;
          h->kind = (int32_t)cleared;
          free_block_kind(h, cleared);
          return;
        }
      }
    }
  }
  h->kind = (int32_t)kind;
  k->dead_roots++;
  const size_t active = k->roots_len - k->roots_head;
  if (__builtin_expect((active <= 2048 && k->dead_roots >= 128 && k->dead_roots * 2 >= active)
                       || (k->dead_roots >= 1024 && k->dead_roots * 2 >= active), 0)) {
    sweep_dead_roots(k);
  }
}

// ------------------------------------------------------- the four passes
//
// Each is Bacon and Rajan's recursion run off the work list instead, the way
// Nim's ORC and PHP's collector run theirs: a value's children go on the list
// and the pass takes them off one at a time. The order a value's children are
// visited in changes and nothing depends on it, each pass asking only which
// values it reaches.

__attribute__((noinline, cold)) static void doom_grow(struct Collector *k) {
  size_t want = k->doomed_cap ? k->doomed_cap * 2 : 256;
  TsCounted **grown = realloc(k->doomed, want * sizeof *grown);
  if (!grown) {
    fputs("ferrits: out of memory\n", stderr);
    abort();
  }
  k->doomed = grown;
  k->doomed_cap = want;
}

static inline void doom(struct Collector *k, TsCounted *h) {
  if (__builtin_expect(k->doomed_len == k->doomed_cap, 0)) doom_grow(k);
  k->doomed[k->doomed_len++] = h;
}

// For `mark_gray_fast` (`k->open.len == 0`): every `TS_GRAY` node from earlier
// roots in this collection belongs to an already-closed garbage group
// (`live == 0`), so no node outside it can hold an edge to it. Any `TS_GRAY`
// child seen here is therefore internal to the current group, letting us colour
// directly to `TS_GRAY` with zero `TS_WHITE -> TS_GRAY` second pass.

__attribute__((noinline, cold)) static void move_doomed_to_open(struct Collector *k, size_t first) {
  const size_t end = k->doomed_len;
  const size_t cnt = end - first;
  TsTrace *open = &k->open;
  if (__builtin_expect(open->len + cnt > open->cap, 0)) {
    size_t want = open->cap ? open->cap * 2 : 1024;
    while (want < open->len + cnt) want *= 2;
    TsCounted **grown = realloc(open->data, want * sizeof *grown);
    if (!grown) {
      fputs("ferrits: out of memory\n", stderr);
      abort();
    }
    open->data = grown;
    open->cap = want;
  }
  memcpy(open->data + open->len, k->doomed + first, cnt * sizeof *k->doomed);
  open->len += cnt;
  k->doomed_len = first;
}

static int mark_gray_fast(struct Collector *k, TsCounted *root) {
  if (colour_of(root) == TS_GRAY) return 0;
  const size_t first = k->doomed_len;
  const uint32_t old_mask = k->young ? TS_OLD : 0u;
  set_colour(root, TS_GRAY);
  doom(k, root);
  TsCounted **doomed_arr = k->doomed;
  size_t dlen = k->doomed_len;
  size_t dcap = k->doomed_cap;
  size_t live = 1;
#define MARK_FAST_DOOM(node) do { \
    if (__builtin_expect(dlen == dcap, 0)) { \
      k->doomed_len = dlen; \
      doom_grow(k); \
      doomed_arr = k->doomed; \
      dcap = k->doomed_cap; \
    } \
    doomed_arr[dlen++] = (node); \
  } while (0)
#define MARK_FAST_VISIT_OBJ(c_) do { \
    TsCounted *const c = (c_); \
    const uint32_t ck = (uint32_t)c->kind; \
    if (__builtin_expect((ck & TS_TRACED) == 0, 0)) { \
      if (!traceable_by_kind(c)) break; \
    } \
    if (__builtin_expect((ck & old_mask) != 0, 0)) break; \
    const int32_t rc = --c->rc; \
    if ((ck & TS_COLOUR_MASK) == TS_GRAY) { \
      live -= (size_t)(rc == 0); \
      break; \
    } \
    c->kind = (int32_t)((ck & ~TS_COLOUR_MASK) | TS_GRAY); \
    MARK_FAST_DOOM(c); \
    live += (size_t)(rc != 0); \
  } while (0)
#define MARK_FAST_VISIT_ANY(c_) do { \
    TsCounted *const c = (c_); \
    if (!c) break; \
    const uint32_t ck = (uint32_t)c->kind; \
    if (__builtin_expect((ck & TS_TRACED) != 0, 1)) { \
      if (is_empty_plain_array(c, ck)) break; \
    } else { \
      if (is_empty_plain_array(c, ck) || !traceable_by_kind(c)) break; \
    } \
    if (__builtin_expect((ck & old_mask) != 0, 0)) break; \
    const int32_t rc = --c->rc; \
    if ((ck & TS_COLOUR_MASK) == TS_GRAY) { \
      live -= (size_t)(rc == 0); \
      break; \
    } \
    c->kind = (int32_t)((ck & ~TS_COLOUR_MASK) | TS_GRAY); \
    MARK_FAST_DOOM(c); \
    live += (size_t)(rc != 0); \
  } while (0)
  for (size_t qi = first; qi < dlen; qi++) {
    TsCounted *cur = doomed_arr[qi];
    const uint32_t kind = (uint32_t)cur->kind;
    const uint32_t tag = kind & TS_KIND_MASK;
    if (tag == TS_OBJ_PLAIN && (kind & TS_TRACED)) {
      const int32_t id = TS_KIND_TAG(kind);
      if (__builtin_expect(id < tsi_trace_count, 1)) {
        const TsTraceEntry *e = &tsi_trace_table[id];
        if (__builtin_expect(e->trace == NULL, 1)) {
          const char *obj = (const char *)cur + TS_HDR;
          const TsTraceField *f = e->fields;
          for (uint32_t i = 0, n = e->field_count; i < n; i++) {
            void *v = ts_load_ptr(obj + f[i].offset);
            if (!v) continue;
            const int32_t fc = (int32_t)f[i].child;
            if (fc == TS_CHILD_OBJECT) {
              TsCounted *ch = (TsCounted *)__builtin_assume_aligned((char *)v - TS_HDR, TS_HDR);
              MARK_FAST_VISIT_OBJ(ch);
            } else if (fc == TS_CHILD_HEAD) {
              MARK_FAST_VISIT_ANY((TsCounted *)v);
            } else {
              MARK_FAST_VISIT_ANY(tsi_child_of(v, fc));
            }
          }
          continue;
        }
      }
    } else if (tag == TS_OBJ_ARRAY && !(kind & TS_ARRAY_VIEW)) {
      TsArray *a = as_array(cur);
      const int64_t n = a->len;
      const int32_t child = a->eops->child;
      if (__builtin_expect(child == TS_CHILD_OBJECT && a->elem_size == TS_PTR, 1)) {
        const char *at = a->data;
        for (int64_t i = 0; i < n; i++, at += TS_PTR) {
          void *v = ts_load_ptr(at);
          if (v) {
            TsCounted *ch = (TsCounted *)__builtin_assume_aligned((char *)v - TS_HDR, TS_HDR);
            MARK_FAST_VISIT_OBJ(ch);
          }
        }
        continue;
      }
      if (child == TS_CHILD_HEAD && a->elem_size == TS_PTR) {
        const char *at = a->data;
        for (int64_t i = 0; i < n; i++, at += TS_PTR) {
          TsCounted *ch = (TsCounted *)ts_load_ptr(at);
          if (ch) MARK_FAST_VISIT_ANY(ch);
        }
        continue;
      }
    }
    TsTrace *t = &k->walk;
    t->len = 0;
    children_slow(cur, t);
    for (size_t j = 0; j < t->len; j++) {
      MARK_FAST_VISIT_ANY(t->data[j]);
    }
    t->len = 0;
  }
#undef MARK_FAST_VISIT_ANY
#undef MARK_FAST_VISIT_OBJ
#undef MARK_FAST_DOOM
  k->doomed_len = dlen;
  k->traced += dlen - first;
  if (__builtin_expect(live == 0, 1)) return 1;
  move_doomed_to_open(k, first);
  return 0;
}

// General `mark_gray` used once `k->open.len > 0` in the current collection.
__attribute__((noinline)) static int mark_gray_open(struct Collector *k, TsCounted *root) {
  if (colour_of(root) == TS_GRAY) return 0;
  const size_t first = k->doomed_len;
  const uint32_t old_mask = k->young ? TS_OLD : 0u;
  set_colour(root, TS_WHITE);
  doom(k, root);
  TsCounted **doomed_arr = k->doomed;
  size_t dlen = k->doomed_len;
  size_t dcap = k->doomed_cap;
  size_t live = 1;
  int closed = 1;
#define MARK_OPEN_DOOM(node) do { \
    if (__builtin_expect(dlen == dcap, 0)) { \
      k->doomed_len = dlen; \
      doom_grow(k); \
      doomed_arr = k->doomed; \
      dcap = k->doomed_cap; \
    } \
    doomed_arr[dlen++] = (node); \
  } while (0)
#define MARK_OPEN_VISIT_OBJ(c_) do { \
    TsCounted *const c = (c_); \
    const uint32_t ck = (uint32_t)c->kind; \
    if (__builtin_expect((ck & TS_TRACED) == 0, 0)) { \
      if (!traceable_by_kind(c)) break; \
    } \
    if (__builtin_expect((ck & old_mask) != 0, 0)) break; \
    const int32_t rc = --c->rc; \
    const uint32_t col = ck & TS_COLOUR_MASK; \
    if (col == TS_WHITE) { \
      live -= (size_t)(rc == 0); \
      break; \
    } \
    if (__builtin_expect(col == TS_GRAY, 0)) { \
      closed = 0; \
      break; \
    } \
    c->kind = (int32_t)((ck & ~TS_COLOUR_MASK) | TS_WHITE); \
    MARK_OPEN_DOOM(c); \
    live += (size_t)(rc != 0); \
  } while (0)
#define MARK_OPEN_VISIT_ANY(c_) do { \
    TsCounted *const c = (c_); \
    if (!c) break; \
    const uint32_t ck = (uint32_t)c->kind; \
    if (__builtin_expect((ck & TS_TRACED) != 0, 1)) { \
      if (is_empty_plain_array(c, ck)) break; \
    } else { \
      if (is_empty_plain_array(c, ck) || !traceable_by_kind(c)) break; \
    } \
    if (__builtin_expect((ck & old_mask) != 0, 0)) break; \
    const int32_t rc = --c->rc; \
    const uint32_t col = ck & TS_COLOUR_MASK; \
    if (col == TS_WHITE) { \
      live -= (size_t)(rc == 0); \
      break; \
    } \
    if (__builtin_expect(col == TS_GRAY, 0)) { \
      closed = 0; \
      break; \
    } \
    c->kind = (int32_t)((ck & ~TS_COLOUR_MASK) | TS_WHITE); \
    MARK_OPEN_DOOM(c); \
    live += (size_t)(rc != 0); \
  } while (0)
  for (size_t qi = first; qi < dlen; qi++) {
    TsCounted *cur = doomed_arr[qi];
    const uint32_t kind = (uint32_t)cur->kind;
    const uint32_t tag = kind & TS_KIND_MASK;
    if (tag == TS_OBJ_PLAIN && (kind & TS_TRACED)) {
      const int32_t id = TS_KIND_TAG(kind);
      if (__builtin_expect(id < tsi_trace_count, 1)) {
        const TsTraceEntry *e = &tsi_trace_table[id];
        if (__builtin_expect(e->trace == NULL, 1)) {
          const char *obj = (const char *)cur + TS_HDR;
          const TsTraceField *f = e->fields;
          for (uint32_t i = 0, n = e->field_count; i < n; i++) {
            void *v = ts_load_ptr(obj + f[i].offset);
            if (!v) continue;
            const int32_t fc = (int32_t)f[i].child;
            if (fc == TS_CHILD_OBJECT) {
              TsCounted *ch = (TsCounted *)__builtin_assume_aligned((char *)v - TS_HDR, TS_HDR);
              MARK_OPEN_VISIT_OBJ(ch);
            } else if (fc == TS_CHILD_HEAD) {
              MARK_OPEN_VISIT_ANY((TsCounted *)v);
            } else {
              MARK_OPEN_VISIT_ANY(tsi_child_of(v, fc));
            }
          }
          continue;
        }
      }
    } else if (tag == TS_OBJ_ARRAY && !(kind & TS_ARRAY_VIEW)) {
      TsArray *a = as_array(cur);
      const int64_t n = a->len;
      const int32_t child = a->eops->child;
      if (__builtin_expect(child == TS_CHILD_OBJECT && a->elem_size == TS_PTR, 1)) {
        const char *at = a->data;
        for (int64_t i = 0; i < n; i++, at += TS_PTR) {
          void *v = ts_load_ptr(at);
          if (v) {
            TsCounted *ch = (TsCounted *)__builtin_assume_aligned((char *)v - TS_HDR, TS_HDR);
            MARK_OPEN_VISIT_OBJ(ch);
          }
        }
        continue;
      }
      if (child == TS_CHILD_HEAD && a->elem_size == TS_PTR) {
        const char *at = a->data;
        for (int64_t i = 0; i < n; i++, at += TS_PTR) {
          TsCounted *ch = (TsCounted *)ts_load_ptr(at);
          if (ch) MARK_OPEN_VISIT_ANY(ch);
        }
        continue;
      }
    }
    TsTrace *t = &k->walk;
    t->len = 0;
    children_slow(cur, t);
    for (size_t j = 0; j < t->len; j++) {
      MARK_OPEN_VISIT_ANY(t->data[j]);
    }
    t->len = 0;
  }
#undef MARK_OPEN_VISIT_ANY
#undef MARK_OPEN_VISIT_OBJ
#undef MARK_OPEN_DOOM
  k->doomed_len = dlen;
  k->traced += dlen - first;
  for (size_t i = first; i < dlen; i++) set_colour(doomed_arr[i], TS_GRAY);
  if (__builtin_expect(closed && live == 0, 1)) return 1;
  move_doomed_to_open(k, first);
  return 0;
}

static inline int mark_gray(struct Collector *k, TsCounted *root) {
  if (__builtin_expect(k->open.len == 0, 1)) return mark_gray_fast(k, root);
  return mark_gray_open(k, root);
}

static inline void blacken(const struct Collector *k, TsCounted *h) {
  set_colour(h, TS_BLACK);
  // Alive at a full collection, and so old: young collections stop here
  // until the next full one. Only a full collection promotes, because it is
  // the one whose walk does not ask the bit: a value made old halfway through
  // a young walk would have its count left trial-decremented by the step that
  // came back to restore it.
  if (!k->young) h->kind = (int32_t)((uint32_t)h->kind | TS_OLD);
}

// Everything reachable from a value still referenced from outside the walk,
// given back the count the trial decrement took. It shares the work list, so
// it takes off only what it put on.
static void scan_black(struct Collector *k, TsCounted *root) {
  TsTrace *t = &k->walk;
  const size_t base = t->len;
  blacken(k, root);
  children(root, t);
  while (t->len > base) {
    TsCounted *c = trace_pop(t);
    if (!followed(k, c)) continue;
    c->rc++;
    if (colour_of(c) == TS_BLACK) continue;
    blacken(k, c);
    children(c, t);
  }
}

// The counts a doomed value's trial decrement took from the survivors it
// points at, given back.
static void restore_edges(struct Collector *k, TsCounted *h) {
  TsTrace *t = &k->walk;
  children(h, t);
  while (t->len) {
    TsCounted *c = trace_pop(t);
    if (followed(k, c) && colour_of(c) != TS_GRAY) c->rc++;
  }
}

// What a white value still holds, let go of.
//
// Its doomed children are not released: the trial decrement already took the
// reference it held to each of them, and they are on the same list. Everything
// else is released here, which is what stops a cycle of objects holding
// strings from taking the strings with it.
static void release_white(TsCounted *h) {
  const TsTraceEntry *layout = layout_of(h);
  if (layout) {
    layout->release(h);
    return;
  }
  if (is_value_wrapper(h)) {
    const TsElemOps *ops = wrapped_ops(h);
    if (ops && ops->drop) {
      void *v = wrapped_value(h);
      TsCounted *c = tsi_child_of(v, ops->child);
      if (!doomed(c)) ops->drop(v);
    }
    return;
  }
  if (is_array(h)) {
    TsArray *a = as_array(h);
    if (__builtin_expect((uint32_t)a->kind & TS_ARRAY_VIEW, 0)) {
      TsArrayView *v = (TsArrayView *)(void *)a;
      TsArray *backing = v->backing;
      v->backing = NULL;
      if (backing && !doomed((TsCounted *)backing)) ts_array_drop(backing);
      return;
    }
    const int64_t n = a->len;
    const char *at = a->data;
    const int64_t w = a->elem_size;
    const TsElemOps *ops = a->eops;
    const int32_t child = ops->child;
    void (*const drop)(void *) = ops->drop;
    if (__builtin_expect(child == TS_CHILD_OBJECT && w == TS_PTR, 1)) {
      for (int64_t i = 0; i < n; i++, at += TS_PTR) {
        void *e = ts_load_ptr(at);
        if (!e) continue;
        const TsCounted *c = (const TsCounted *)__builtin_assume_aligned((const char *)e - TS_HDR, TS_HDR);
        if (colour_of(c) != TS_GRAY) drop(e);
      }
      return;
    }
    if (child == TS_CHILD_HEAD && w == TS_PTR) {
      for (int64_t i = 0; i < n; i++, at += TS_PTR) {
        void *e = ts_load_ptr(at);
        if (!e) continue;
        if (colour_of((const TsCounted *)e) != TS_GRAY) drop(e);
      }
      return;
    }
    for (int64_t i = 0; i < n; i++, at += w) {
      void *e = ts_load_ptr(at);
      TsCounted *c = tsi_child_of(e, child);
      // Exactly the elements not doomed, which are exactly the ones whose
      // count is still this array's.
      if (!doomed(c)) drop(e);
    }
    return;
  }
  if (is_map(h)) {
    tsi_map_release((TsMap *)h);
    return;
  }
  if (is_target(h)) {
    tsi_target_release(h);
    return;
  }
  if (is_web_stream(h)) {
    switch (h->kind & TS_KIND_MASK) {
    case TS_OBJ_STREAM: tsi_stream_release(h); break;
    case TS_OBJ_WRITABLE: tsi_writable_release(h); break;
#if TS_HAS_SOCKETS
    default: tsi_stream_wrap_release(h); break;
#endif
    }
    return;
  }
  const TsTraceEntry *e = entry_of(h);
  if (e && e->release) e->release(h);
}

// The blocks, once every doomed value has let go.
//
// Separate from the pass above for one reason: deciding what an array still
// holds means reading its elements and asking each what it is, and a value
// freed earlier in the same sweep is exactly one of the things it would be
// asking. Two passes cost one more walk of a list that is already in hand.
static void free_white(TsCounted *h) {
  const TsTraceEntry *layout = layout_of(h);
  if (layout) {
    ts_free((char *)h + TS_HDR, layout->size);
    return;
  }
  if (is_array(h)) {
    tsi_array_free_blocks(as_array(h));
    return;
  }
  if (is_target(h)) {
    tsi_target_free(h);
    return;
  }
  if (is_web_stream(h)) {
    switch (h->kind & TS_KIND_MASK) {
    case TS_OBJ_STREAM: tsi_stream_free(h); break;
    case TS_OBJ_WRITABLE: tsi_writable_free(h); break;
#if TS_HAS_SOCKETS
    default: tsi_stream_wrap_free(h); break;
#endif
    }
    return;
  }
  free_block(h);
}

static void collect(int full) {
  struct Collector *const k = &cc;
  if (k->collecting || k->roots_len == k->roots_head) return;
  const size_t active_roots = k->roots_len - k->roots_head;
  const size_t roots_before = active_roots;
  k->collecting = 1;
  k->traced = 0;
  k->doomed_len = 0;
  full = full || k->full_due || k->young_walked * 4 > k->old_population;
  k->young = !full;

  // Mark. A root that reached zero on its way here was freed by its own
  // release and is only still in the buffer because it was purple when it went
  // in; the colour is what tells one from the other. An old root waits for a
  // full collection, still buffered, at the front of the list.
  size_t kept = 0, old_kept = 0;
  if (k->young && k->old_roots_cap < active_roots) {
    TsCounted **grown = realloc(k->old_roots, active_roots * sizeof *grown);
    if (grown) {
      k->old_roots = grown;
      k->old_roots_cap = active_roots;
    } else {
      k->young = 0;
    }
  }
  for (size_t i = k->roots_head; i < k->roots_len; i++) {
    TsCounted *h = k->roots[i];
    if (!h) continue;
    // Buffered and then handed to every thread: `publish` makes a value
    // persistent and white whatever it was, and a count below zero is one
    // threads share. Either is read by other threads from then on, so this one
    // lets go of it without writing a bit of its header; the buffered flag it
    // keeps is never asked again, a shared value being nobody's candidate.
    if (h->rc < 0 || (h->rc == TS_RC_PERSISTENT && colour_of(h) == TS_WHITE)) continue;
    if (colour_of(h) == TS_PURPLE && h->rc > 0) {
      if (__builtin_expect(is_empty_plain_array(h, (uint32_t)h->kind), 0)) {
        set_colour(h, TS_BLACK);
        set_buffered(h, 0);
        continue;
      }
      if (k->young && is_old(h)) {
        k->old_roots[old_kept++] = h;
        continue;
      }
      if (mark_gray(k, h)) set_buffered(h, 0);
      else k->roots[kept++] = h;
    } else {
      // Black and at zero is a value whose own release reached zero while it
      // waited here: its children are already released and the block is what
      // is left of it. Gray is something else entirely, a root another root's
      // walk has already reached and trial-decremented, and freeing one of
      // those takes a value out from under the walk still holding it.
      set_buffered(h, 0);
      if (colour_of(h) == TS_BLACK && h->rc == 0) free_block(h);
    }
  }
  k->roots_head = 0;
  k->roots_len = kept;
  k->dead_roots = 0;

  // What the open groups hold that is alive is everything a member still
  // referenced from outside reaches: the trial decrement took every edge
  // among the walked values, so a count above zero now is a reference from
  // outside them. Blackening from those restores exactly the survivors, in
  // whatever order the groups were met, and what stays gray is garbage.
  for (size_t i = 0; i < k->open.len; i++) {
    TsCounted *h = k->open.data[i];
    if (colour_of(h) == TS_GRAY && h->rc > 0) scan_black(k, h);
  }
  for (size_t i = 0; i < k->roots_len; i++) set_buffered(k->roots[i], 0);
  const size_t open_from = k->doomed_len;
  for (size_t i = 0; i < k->open.len; i++) {
    TsCounted *h = k->open.data[i];
    if (colour_of(h) == TS_GRAY) doom(k, h);
  }
  k->open.len = 0;
  // A doomed value's edge to a survivor was trial-decremented and is owed
  // back before anything is released, so the survivor's count is its own
  // again when the doomed value lets go of it.
  for (size_t i = open_from; i < k->doomed_len; i++) restore_edges(k, k->doomed[i]);
  // The old ones go back, still purple and buffered. The buffer held them
  // before, so it has the room.
  if (old_kept) {
    memcpy(k->roots, k->old_roots, old_kept * sizeof *k->roots);
  }
  k->roots_head = 0;
  k->roots_len = old_kept;
  const size_t found = k->doomed_len;
  tsi_stat_cycle(TS_CYS_COLLECTIONS, 1);
  tsi_stat_cycle(TS_CYS_TRACED, k->traced);
  tsi_stat_cycle(TS_CYS_FOUND, found);
  // Everything the walk turned gray ends black or doomed, so what it found
  // alive is the difference and the blackening pays for no count of its own.
  const size_t blackened = k->traced - found;
  k->collecting = 2;
  TsCounted **const doomed_arr = k->doomed;
  const size_t doomed_n = k->doomed_len;
  for (size_t i = 0; i < doomed_n; i++) release_white(doomed_arr[i]);
  for (size_t i = 0; i < doomed_n; i++) free_white(doomed_arr[i]);
  k->doomed_len = 0;

  // A walk that found almost nothing waits much longer for the next: a
  // program keeping what it builds, a checker's types and symbols, walked
  // them every few thousand releases to free none of them. One that found a
  // good share waits only the four times its walk. "Almost nothing" is under
  // a sixteenth: tsc-ts's checkers free about one value in fifty of what
  // they walk, and at one in sixty-four as the line the collector was 5% of
  // the run and walked the same live types three times a thread.
  //
  // What is waited for is the walk of what survived, not the walk as a
  // whole. A value found dead is walked once and freed, which its own
  // allocation paid for; only a live value walked again is wasted work. A
  // server's requests are cycles that are all garbage by the time they are
  // buffered, and pacing on the whole walk made each wait four times the
  // last: 8,192 roots, then 30,000, then 120,000, and peak memory that grew
  // with the number of requests served.
  // When almost none of the buffered candidates were cycles, back off the
  // minimum trigger threshold up to `roots_idle_max` so workloads with
  // short-lived non-cyclic candidates do not repeatedly flush small buffers;
  // reset as soon as real cycles appear.
  if (found * 64 < roots_before) {
    size_t next_floor = k->idle_floor ? k->idle_floor * 2 : roots_floor * 2;
    k->idle_floor = next_floor < roots_idle_max ? next_floor : roots_idle_max;
  } else if (found * 16 >= roots_before) {
    k->idle_floor = roots_floor;
  }
  const size_t floor = k->idle_floor > roots_floor ? k->idle_floor : roots_floor;
  const size_t factor = found * 16 < k->traced ? 16 : 4;
  k->roots_limit = blackened * factor > floor ? blackened * factor : floor;
  k->roots_limit += old_kept;
  k->full_due = old_kept * 2 > k->roots_limit;
  if (full) {
    k->old_population = blackened;
    k->young_walked = 0;
  } else {
    k->young_walked += blackened;
  }
  k->young = 0;
  k->collecting = 0;
}

void tsi_collect_cycles(void) { collect(0); }

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define CYCLE_UNDER_ASAN 1
#endif
#endif
#ifndef CYCLE_UNDER_ASAN
#define CYCLE_UNDER_ASAN 0
#endif

// Everything still buffered, at the end of the program.
//
// Nothing observable depends on it: a cycle freed here has no finaliser to run
// and the process is about to hand its pages back. What it is for is the leak
// checker, which cannot tell a cycle the collector would have taken from one it
// never could, and would report both.
void tsi_cycle_finish(void) {
  // The last collection walks everything a candidate reaches, which for a
  // program exiting with its whole tree alive is the whole heap, and nothing
  // but a count of live blocks reads what it frees. So it runs where one is
  // being kept: `--stats`, `--rc-check` and the leak sanitiser.
#if defined(TS_STATS) || defined(TS_RC_CHECK) || CYCLE_UNDER_ASAN
  // A release in one collection's sweep may buffer a value again, and one
  // that then reaches zero waits there for the next collection to free it.
  // At the end of the program that is this one, for as long as each finds
  // something.
  do collect(1);
  while (cc.roots_len > cc.roots_head);
#endif
  free(cc.roots);
  cc.roots = NULL;
  cc.roots_head = cc.roots_len = cc.roots_cap = 0;
  cc.dead_roots = 0;
  free(cc.doomed);
  cc.doomed = NULL;
  cc.doomed_len = cc.doomed_cap = 0;
  free(cc.old_roots);
  cc.old_roots = NULL;
  cc.old_roots_cap = 0;
  free(cc.walk.data);
  cc.walk.data = NULL;
  cc.walk.len = cc.walk.cap = 0;
  free(cc.open.data);
  cc.open.data = NULL;
  cc.open.len = cc.open.cap = 0;
}
