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
// **Nearly nothing is a candidate.** `crates/tsllvm/src/cycle.rs` works out which layouts can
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
// asks `tsi_traceable` rather than assuming either answer. What is still out
// of reach is a captured variable something assigns to: that is a cell, an
// allocation of its own with no layout number, exactly as a map's contents
// are.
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

struct Collector {
  // The candidate roots, and how many may gather before a collection runs.
  //
  // Growable rather than fixed, because a program that makes many cycles at
  // once should collect once rather than many times, and because a root
  // dropped for lack of room is a leak.
  TsCounted **roots;
  size_t roots_len, roots_cap;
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

  int finish_registered;
};

static _Thread_local struct Collector cc = {.roots_limit = 8192};


static inline int is_old(const TsCounted *h) {
  return ((uint32_t)h->kind & TS_OLD) != 0;
}

static inline uint32_t colour_of(const TsCounted *h) {
  return (uint32_t)h->kind & TS_COLOUR_MASK;
}

static inline void set_colour(TsCounted *h, uint32_t c) {
  h->kind = (int32_t)(((uint32_t)h->kind & ~TS_COLOUR_MASK) | c);
}

static inline int buffered(const TsCounted *h) {
  return ((uint32_t)h->kind & TS_BUFFERED) != 0;
}

static inline void set_buffered(TsCounted *h, int on) {
  h->kind = (int32_t)(on ? ((uint32_t)h->kind | TS_BUFFERED)
                         : ((uint32_t)h->kind & ~TS_BUFFERED));
}

// The entry for a value the compiler laid out, or null.
static const TsTraceEntry *entry_of(const TsCounted *h) {
  if (((uint32_t)h->kind & TS_TRACED) == 0) return NULL;
  int32_t id = TS_KIND_TAG(h->kind);
  if (id < 0 || id >= tsi_trace_count) return NULL;
  const TsTraceEntry *e = &tsi_trace_table[id];
  return e->trace ? e : NULL;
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
// at the top. An array carries no layout number, its traversal being the same
// whatever its elements are; what says its elements are references the walk can
// follow is the element operations, which is the same thing its release reads.
static int traceable(const TsCounted *h) {
  if (!h) return 0;
  if (is_array(h)) {
    const TsArray *a = as_array(h);
    // A published array is immortal and walked by nobody; a layout and a
    // table say the same by losing `TS_TRACED` when they are published.
    return a->eops && a->eops->child != TS_CHILD_NONE && !a->owner
           && ((uint32_t)h->kind & TS_ARRAY_PUBLISHED) == 0;
  }
  if (is_value_wrapper(h)) {
    const TsElemOps *ops = wrapped_ops(h);
    return ops && ops->child != TS_CHILD_NONE;
  }
  if (is_target(h)) return 1;
  if (is_map(h)) return ((uint32_t)h->kind & TS_TRACED) != 0;
  return entry_of(h) != NULL;
}

int32_t tsi_traceable(TsCounted *h) { return traceable(h); }

// Whether the collection running now walked into a value, which is what a
// doomed value's release asks of each child: one it walked into gave up the
// reference the trial decrement took, and one it did not is still owed it.
// A traceable value outside the walk is an old one during a young collection.
static inline int followed(const TsCounted *h) {
  // The header bit before the thread-local: most children are not old, and
  // on Darwin every read of a thread-local is a call.
  return traceable(h) && !(is_old(h) && cc.young);
}

int32_t tsi_followed(TsCounted *h) { return h && followed(h); }

// Only a value the collector offered itself should ever be a root, which is
// what says the layout analysis and the emitted release agree.
#ifdef TS_RC_CHECK
static void check_traceable(const TsCounted *h) {
  if (!traceable(h)) {
    fprintf(stderr,
            "tsllvm: an untraceable value was buffered: kind=%08x rc=%d\n",
            (unsigned)h->kind, h->rc);
    abort();
  }
}
#else
static inline void check_traceable(const TsCounted *h) { (void)h; }
#endif

// Hands every child of a value to `visit`, traceable or not.
//
// The filter is the visitor's, in one place, because the emitted traversal
// knows a field's type and not what the value in it turned out to be: a class
// the escape analysis put in a frame has a zeroed header and no layout number,
// and it arrives here through a field of exactly the type that does.
static void children(TsCounted *h, TsVisit visit) {
  if (is_value_wrapper(h)) {
    const TsElemOps *ops = wrapped_ops(h);
    TsCounted *c = ops ? tsi_child_of(wrapped_value(h), ops->child) : NULL;
    if (c) visit(c);
    return;
  }
  if (is_array(h)) {
    TsArray *a = as_array(h);
    for (int64_t i = 0; i < a->len; i++) {
      TsCounted *c =
          tsi_child_of(ts_load_ptr(a->data + i * a->elem_size), a->eops->child);
      if (c) visit(c);
    }
    return;
  }
  if (is_map(h)) {
    tsi_map_trace((TsMap *)h, visit);
    return;
  }
  if (is_target(h)) {
    tsi_target_trace(h, visit);
    return;
  }
  const TsTraceEntry *e = entry_of(h);
  if (e) e->trace(h, visit);
}

// ------------------------------------------------------------ the buffer

static void roots_push(TsCounted *h) {
  if (cc.roots_len == cc.roots_cap) {
    size_t want = cc.roots_cap ? cc.roots_cap * 2 : 1024;
    TsCounted **grown = realloc(cc.roots, want * sizeof *grown);
    // No room for one more root is a cycle that stays. It is not a reason to
    // stop the program.
    if (!grown) return;
    cc.roots = grown;
    cc.roots_cap = want;
  }
  cc.roots[cc.roots_len++] = h;
}

// A release that did not reach zero, on a value whose layout can reach itself.
// This is the whole of what the hot path pays, and only the layouts
// `crates/tsllvm/src/cycle.rs` named ever reach it.
// Registered the first time anything is buffered rather than at start-up, so a
// program with no cyclic layout has no handler at all. It runs before the leak
// checker's, `atexit` being last in first out and this one registered from
// inside `main`.
static pthread_once_t finish_once = PTHREAD_ONCE_INIT;

static void register_finish(void) { atexit(tsi_cycle_finish); }

void tsi_cycle_candidate(TsCounted *h) {
  if (cc.collecting == 1 || !h || h->rc <= 0 || buffered(h)) return;
  check_traceable(h);
  if (!cc.finish_registered) {
    cc.finish_registered = 1;
    pthread_once(&finish_once, register_finish);
  }
  set_colour(h, TS_PURPLE);
  set_buffered(h, 1);
  roots_push(h);
  if (cc.roots_len >= cc.roots_limit) tsi_collect_cycles();
}

// The block of a value whose children have already been released.
static void free_block(TsCounted *h) {
  if (is_array(h)) {
    tsi_array_free_blocks(as_array(h));
    return;
  }
  if (is_value_wrapper(h)) {
    // A described box is an id and the value, sixteen bytes on every
    // target; a witness is two pointers, which is what the emitter
    // allocated it as and is not sixteen where a pointer is four.
    int64_t size = (h->kind & TS_KIND_MASK) == TS_OBJ_IFACE ? (int64_t)sizeof(TsIface) : 16;
    ts_free((char *)h + TS_HDR, size);
    return;
  }
  if (is_map(h)) {
    tsi_map_free_blocks((TsMap *)h);
    return;
  }
  const TsTraceEntry *e = entry_of(h);
  if (e) ts_free((char *)h + TS_HDR, e->size);
}

// A release that reached zero, on a value the collector may be holding.
//
// Bacon and Rajan's rule, and the one `--rc-check` found missing: a value
// waiting in the buffer is not freed by its own release. The buffer still
// names it, and the pass that reads it next would be reading a block that had
// gone back to the allocator and been handed out again. Its children are
// released either way; only the block waits.
void tsi_cycle_free(TsCounted *h) {
  set_colour(h, TS_BLACK);
  if (buffered(h)) return;
  free_block(h);
}

// ------------------------------------------------------- the four passes

static void mark_gray(TsCounted *h) {
  if (colour_of(h) == TS_GRAY) return;
  set_colour(h, TS_GRAY);
  cc.traced++;
  children(h, tsi_mark_gray_child);
}

void tsi_mark_gray_child(TsCounted *c) {
  if (!followed(c)) return;
  c->rc--;
  mark_gray(c);
}

static void scan_black(TsCounted *h);

void tsi_scan_black_child(TsCounted *c) {
  if (!followed(c)) return;
  c->rc++;
  if (colour_of(c) != TS_BLACK) scan_black(c);
}

static void scan_black(TsCounted *h) {
  set_colour(h, TS_BLACK);
  // Alive at a full collection, and so old: young collections stop here
  // until the next full one. Only a full collection promotes, because it is
  // the one whose walk does not ask the bit: a value made old halfway through
  // a young walk would have its count left trial-decremented by the step that
  // came back to restore it.
  if (!cc.young) h->kind = (int32_t)((uint32_t)h->kind | TS_OLD);
  children(h, tsi_scan_black_child);
}

static void scan(TsCounted *h) {
  if (colour_of(h) != TS_GRAY) return;
  if (h->rc > 0) {
    scan_black(h);
    return;
  }
  set_colour(h, TS_WHITE);
  children(h, tsi_scan_child);
}

void tsi_scan_child(TsCounted *c) {
  if (followed(c)) scan(c);
}

static void doom(TsCounted *h) {
  if (cc.doomed_len == cc.doomed_cap) {
    size_t want = cc.doomed_cap ? cc.doomed_cap * 2 : 256;
    TsCounted **grown = realloc(cc.doomed, want * sizeof *grown);
    if (!grown) return;
    cc.doomed = grown;
    cc.doomed_cap = want;
  }
  cc.doomed[cc.doomed_len++] = h;
}

static void collect_white(TsCounted *h) {
  if (colour_of(h) != TS_WHITE || buffered(h)) return;
  set_colour(h, TS_BLACK);
  doom(h);
  children(h, tsi_collect_child);
}

void tsi_collect_child(TsCounted *c) {
  if (followed(c)) collect_white(c);
}

// What a white value still holds, let go of.
//
// Its traced children are not released: the trial decrement already took the
// reference it held to each of them, and they are on the same list. Everything
// else is released here, which is what stops a cycle of objects holding
// strings from taking the strings with it.
static void release_white(TsCounted *h) {
  if (is_value_wrapper(h)) {
    const TsElemOps *ops = wrapped_ops(h);
    if (ops && ops->drop) {
      void *v = wrapped_value(h);
      TsCounted *c = tsi_child_of(v, ops->child);
      if (!c || !followed(c)) ops->drop(v);
    }
    return;
  }
  if (is_array(h)) {
    TsArray *a = as_array(h);
    for (int64_t i = 0; i < a->len; i++) {
      void *e = ts_load_ptr(a->data + i * a->elem_size);
      TsCounted *c = tsi_child_of(e, a->eops->child);
      // Exactly the elements the walk did not follow, which are exactly the
      // ones whose count it never took.
      if (!c || !followed(c)) a->eops->drop(e);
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
  if (is_array(h)) {
    tsi_array_free_blocks(as_array(h));
    return;
  }
  if (is_target(h)) {
    tsi_target_free(h);
    return;
  }
  free_block(h);
}

static void collect(int full) {
  if (cc.collecting || cc.roots_len == 0) return;
  cc.collecting = 1;
  cc.traced = 0;
  full = full || cc.full_due || cc.young_walked * 4 > cc.old_population;
  cc.young = !full;

  // Mark. A root that reached zero on its way here was freed by its own
  // release and is only still in the buffer because it was purple when it went
  // in; the colour is what tells one from the other. An old root waits for a
  // full collection, still buffered, at the front of the list.
  size_t kept = 0, old_kept = 0;
  if (cc.young && cc.old_roots_cap < cc.roots_len) {
    TsCounted **grown = realloc(cc.old_roots, cc.roots_len * sizeof *grown);
    if (grown) {
      cc.old_roots = grown;
      cc.old_roots_cap = cc.roots_len;
    } else {
      cc.young = 0;
    }
  }
  for (size_t i = 0; i < cc.roots_len; i++) {
    TsCounted *h = cc.roots[i];
    // Buffered and then handed to every thread: `publish` makes a value
    // persistent and white whatever it was, and a count below zero is one
    // threads share. Either is read by other threads from then on, so this one
    // lets go of it without writing a bit of its header; the buffered flag it
    // keeps is never asked again, a shared value being nobody's candidate.
    if (h->rc < 0 || (h->rc == TS_RC_PERSISTENT && colour_of(h) == TS_WHITE)) continue;
    if (colour_of(h) == TS_PURPLE && h->rc > 0) {
      if (cc.young && is_old(h)) {
        cc.old_roots[old_kept++] = h;
        continue;
      }
      mark_gray(h);
      cc.roots[kept++] = h;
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
  cc.roots_len = kept;

  for (size_t i = 0; i < cc.roots_len; i++) scan(cc.roots[i]);

  // Collect. The buffered flag comes off first, because `collect_white`
  // refuses a buffered value: one still in the list is a root of this pass and
  // its own turn has not come.
  for (size_t i = 0; i < cc.roots_len; i++) set_buffered(cc.roots[i], 0);
  cc.doomed_len = 0;
  for (size_t i = 0; i < cc.roots_len; i++) collect_white(cc.roots[i]);
  // The old ones go back, still purple and buffered. The buffer held them
  // before, so it has the room.
  if (old_kept) memcpy(cc.roots, cc.old_roots, old_kept * sizeof *cc.roots);
  cc.roots_len = old_kept;
  const size_t found = cc.doomed_len;
  // Everything the walk turned gray ends black or doomed, so what it found
  // alive is the difference and the blackening pays for no count of its own.
  const size_t blackened = cc.traced - found;
  cc.collecting = 2;
  for (size_t i = 0; i < cc.doomed_len; i++) release_white(cc.doomed[i]);
  for (size_t i = 0; i < cc.doomed_len; i++) free_white(cc.doomed[i]);
  cc.doomed_len = 0;

  // A walk that found almost nothing waits much longer for the next: a
  // program keeping what it builds, a checker's types and symbols, walked
  // them every few thousand releases to free none of them. One that found a
  // good share waits only the four times its walk. "Almost nothing" is under
  // a sixteenth: tsc-ts's checkers free about one value in fifty of what
  // they walk, and at one in sixty-four as the line the collector was 5% of
  // the run and walked the same live types three times a thread.
  const size_t factor = found * 16 < cc.traced ? 16 : 4;
  cc.roots_limit = cc.traced * factor > roots_floor ? cc.traced * factor : roots_floor;
  cc.roots_limit += old_kept;
  cc.full_due = old_kept * 2 > cc.roots_limit;
  if (full) {
    cc.old_population = blackened;
    cc.young_walked = 0;
  } else {
    cc.young_walked += blackened;
  }
  cc.young = 0;
  cc.collecting = 0;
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
  collect(1);
#endif
  free(cc.roots);
  cc.roots = NULL;
  cc.roots_len = cc.roots_cap = 0;
  free(cc.doomed);
  cc.doomed = NULL;
  cc.doomed_len = cc.doomed_cap = 0;
  free(cc.old_roots);
  cc.old_roots = NULL;
  cc.old_roots_cap = 0;
}
