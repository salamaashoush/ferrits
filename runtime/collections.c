// Arrays, Map, Set and the iterators the three of them hand back.
#include "except.h"
#include "rt.h"

#include <unistd.h>
#include "arraybuffer.h"
#include "bigint.h"
#include "collections.h"
#include "symbol.h"
#include "text.h"

extern const TsElemOps ts_elem_symbol;

// ----------------------------------------------------------------- arrays

// Fast refcount guards for strings and container elements. Under `--stats` and
// `--rc-check`, every dup/drop still goes through the full helper so inert
// counts and poison checks remain exact.
static inline void map_str_dup_fast(TsString *s) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  ts_str_dup(s);
#else
  if (!s) return;
  int32_t rc = tsi_rc_read(&s->rc);
  if (rc == TS_RC_PERSISTENT) return;
  if (__builtin_expect(rc > 0, 1)) {
    s->rc = rc + 1;
    return;
  }
  ts_str_dup(s);
#endif
}

static inline void map_str_drop_fast(TsString *s) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  ts_str_drop(s);
#else
  if (!s) return;
  int32_t rc = tsi_rc_read(&s->rc);
  if (rc == TS_RC_PERSISTENT) return;
  if (__builtin_expect(rc > 1, 1)) {
    s->rc = rc - 1;
    return;
  }
  ts_str_drop(s);
#endif
}

static inline int elem_needs_rc_any(int32_t any, void *v) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  (void)any;
  (void)v;
  return 1;
#else
#if TSI_NUM_INLINE
  // Single signed branch skips both `undefined` (0) and inline numbers (bit 63
  // set, `< 0`) before touching `tsi_null` or any tag/RC memory.
  if ((intptr_t)v <= 0 || v == tsi_null) return 0;
#else
  if (!v || v == tsi_null) return 0;
#endif
  if (any == TSI_ANY_UNKNOWN) {
    const uintptr_t w = (uintptr_t)v;
    const uint32_t tag = (uint32_t)(w & 7u);
    if (tag) {
      if (tag == tsi_unknown_tag[TSI_UNK_BOOL]) return 0;
      if (tag == tsi_unknown_tag[TSI_UNK_STR]) {
        const TsString *s = (const TsString *)(w & ~(uintptr_t)7u);
        if (!s || tsi_rc_read(&s->rc) == TS_RC_PERSISTENT) return 0;
      }
    }
  }
  return 1;
#endif
}

static inline int elem_needs_rc(const TsElemOps *ops, void *v) {
  return elem_needs_rc_any(ops->any, v);
}

#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
// Fast unknown retain offset table indexed by `TSI_UNK_*` slot:
// `-TS_HDR` where the object header precedes the pointer (`TSI_UNK_NUM`,
// `TSI_UNK_DESC`), `0` where `rc` lives at offset 0 (`TSI_UNK_STR`,
// `TSI_UNK_ARR`, `TSI_UNK_REC`), and `+1` for uncounted primitives.
static const int8_t unk_slot_rc_off[8] = {
  [TSI_UNK_STR] = 0,
  [TSI_UNK_NUM] = -(int8_t)TS_HDR,
  [TSI_UNK_BOOL] = 1,
  [TSI_UNK_NULL] = 1,
  [TSI_UNK_ARR] = 0,
  [TSI_UNK_REC] = 0,
  [TSI_UNK_DESC] = -(int8_t)TS_HDR,
  [TSI_UNK__N] = 1,
};
#endif

static __attribute__((noinline, cold)) void *map_dup_unknown_slow(void *v) {
  if (tsi_unknown_ops && tsi_unknown_ops->dup) tsi_unknown_ops->dup(v);
  return v;
}

static inline __attribute__((always_inline)) void *map_retain_unknown_fast(void *v) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  return map_dup_unknown_slow(v);
#else
#if TSI_NUM_INLINE
  if ((intptr_t)v <= 0) return v;
#else
  if (!v) return v;
#endif
  const uintptr_t w = (uintptr_t)v;
  const uint32_t tag = (uint32_t)(w & 7u);
  if (__builtin_expect(tag != 0, 1)) {
    const int8_t off = unk_slot_rc_off[tsi_unknown_slot[tag]];
    if (off > 0) return v;
    char *bare = (char *)(w & ~(uintptr_t)7u);
    if (__builtin_expect(bare != NULL, 1)) {
      int32_t *rcp = (int32_t *)(void *)(bare + off);
      int32_t rc = tsi_rc_read(rcp);
      if (rc == TS_RC_PERSISTENT) return v;
      if (__builtin_expect(rc > 0, 1)) {
        *rcp = rc + 1;
        return v;
      }
    }
  } else if (v == tsi_null) {
    return v;
  }
  return map_dup_unknown_slow(v);
#endif
}

// Inline fast-path dup/drop for `TSI_ANY_UNKNOWN` container elements: skips
// indirect calls to `ts.dup.Unknown` / `ts.drop.Unknown` for primitives,
// persistent strings, and non-last plain descriptor objects (`TS_OBJ_PLAIN`).
static inline __attribute__((always_inline)) void elem_dup_unknown_fast(void *v, void (*vdup)(void *)) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  vdup(v);
#else
#if TSI_NUM_INLINE
  if ((intptr_t)v <= 0) return;
#else
  if (!v) return;
#endif
  const uintptr_t w = (uintptr_t)v;
  const uint32_t tag = (uint32_t)(w & 7u);
  if (__builtin_expect(tag != 0, 1)) {
    const int8_t off = unk_slot_rc_off[tsi_unknown_slot[tag]];
    if (off > 0) return;
    char *bare = (char *)(w & ~(uintptr_t)7u);
    if (__builtin_expect(bare != NULL, 1)) {
      int32_t *rcp = (int32_t *)(void *)(bare + off);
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
  vdup(v);
#endif
}

static inline __attribute__((always_inline)) void elem_drop_unknown_fast(void *v, void (*vdrop)(void *)) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  vdrop(v);
#else
#if TSI_NUM_INLINE
  if ((intptr_t)v <= 0 || v == tsi_null) return;
#else
  if (!v || v == tsi_null) return;
#endif
  const uintptr_t w = (uintptr_t)v;
  const uint32_t tag = (uint32_t)(w & 7u);
  if (tag) {
    if (tag == tsi_unknown_tag[TSI_UNK_BOOL]) return;
    void *bare = (void *)(w & ~(uintptr_t)7u);
    if (tag == tsi_unknown_tag[TSI_UNK_STR]) {
      TsString *s = (TsString *)bare;
      int32_t rc = tsi_rc_read(&s->rc);
      if (rc == TS_RC_PERSISTENT) return;
      if (__builtin_expect(rc > 1, 1)) {
        s->rc = rc - 1;
        return;
      }
      ts_str_drop(s);
      return;
    }
    if (tag == tsi_unknown_tag[TSI_UNK_DESC]) {
      TsHeader *h = ts_header(bare);
      int32_t rc = tsi_rc_read(&h->rc);
      if (rc == TS_RC_PERSISTENT) return;
      if (__builtin_expect(rc > 1 && (h->kind & TS_KIND_MASK) == TS_OBJ_PLAIN
                           && ((uint32_t)h->kind & (TS_TRACED | TS_BUFFERED)) != TS_TRACED, 1)) {
        h->rc = rc - 1;
        return;
      }
    } else if (tag == tsi_unknown_tag[TSI_UNK_NUM]) {
      TsHeader *h = ts_header(bare);
      int32_t rc = tsi_rc_read(&h->rc);
      if (rc == TS_RC_PERSISTENT) return;
      if (__builtin_expect(rc > 1, 1)) {
        h->rc = rc - 1;
        return;
      }
      if (__builtin_expect(rc == 1 && h->kind == TS_OBJ_PLAIN, 1)) {
        ts_free(bare, 8);
        return;
      }
    } else if (tag == tsi_unknown_tag[TSI_UNK_REC]) {
      TsCounted *c = (TsCounted *)bare;
      int32_t rc = c->rc;
      if (rc == TS_RC_PERSISTENT) return;
      if (__builtin_expect(rc > 1 && ((uint32_t)c->kind & (TS_TRACED | TS_BUFFERED)) != TS_TRACED, 1)) {
        c->rc = rc - 1;
        return;
      }
      ts_map_drop((TsMap *)bare);
      return;
    } else if (tag == tsi_unknown_tag[TSI_UNK_ARR]) {
      TsArray *a = (TsArray *)bare;
      int32_t rc = tsi_rc_read(&a->rc);
      if (rc == TS_RC_PERSISTENT) return;
      if (__builtin_expect(rc > 1
                           && (((uint32_t)a->kind & TS_BUFFERED) || a->owner
                               || (!((uint32_t)a->kind & TS_ARRAY_VIEW)
                                   && (a->len == 0 || !a->eops || !a->eops->child))), 1)) {
        a->rc = rc - 1;
        return;
      }
      ts_array_drop(a);
      return;
    }
  }
  vdrop(v);
#endif
}

static inline void elem_dup_fast(const TsElemOps *ops, void *v) {
  if (!ops || !ops->dup) return;
  if (ops->any == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(v, ops->dup);
  else if (ops->any == TSI_ANY_STR) map_str_dup_fast((TsString *)v);
  else if (elem_needs_rc_any(ops->any, v)) ops->dup(v);
}

static inline void elem_drop_fast(const TsElemOps *ops, void *v) {
  if (!ops || !ops->drop) return;
  if (ops->any == TSI_ANY_UNKNOWN) elem_drop_unknown_fast(v, ops->drop);
  else if (ops->any == TSI_ANY_STR) map_str_drop_fast((TsString *)v);
  else if (elem_needs_rc_any(ops->any, v)) ops->drop(v);
}

static inline void array_dup_range(const TsElemOps *ops, const char *at, int64_t w, int64_t n) {
  if (!ops || !ops->dup || n <= 0) return;
  if (ops->any == TSI_ANY_STR) {
    for (int64_t i = 0; i < n; i++, at += w) map_str_dup_fast((TsString *)ts_load_ptr(at));
  } else if (ops->any == TSI_ANY_UNKNOWN) {
    void (*dup)(void *) = ops->dup;
    for (int64_t i = 0; i < n; i++, at += w) elem_dup_unknown_fast(ts_load_ptr(at), dup);
  } else {
    void (*dup)(void *) = ops->dup;
    for (int64_t i = 0; i < n; i++, at += w) {
      void *v = ts_load_ptr(at);
      if (elem_needs_rc_any(TSI_ANY_NONE, v)) dup(v);
    }
  }
}

static inline void array_drop_range(const TsElemOps *ops, const char *at, int64_t w, int64_t n) {
  if (!ops || !ops->drop || n <= 0) return;
  if (ops->any == TSI_ANY_STR) {
    for (int64_t i = 0; i < n; i++, at += w) map_str_drop_fast((TsString *)ts_load_ptr(at));
  } else if (ops->any == TSI_ANY_UNKNOWN) {
    void (*drop)(void *) = ops->drop;
    for (int64_t i = 0; i < n; i++, at += w) elem_drop_unknown_fast(ts_load_ptr(at), drop);
  } else {
    void (*drop)(void *) = ops->drop;
    for (int64_t i = 0; i < n; i++, at += w) {
      void *v = ts_load_ptr(at);
      if (elem_needs_rc_any(TSI_ANY_NONE, v)) drop(v);
    }
  }
}

// Heap-allocated small arrays carry a 48-byte (6-word) inline buffer directly
// behind the 56-byte `TsArray` header (104 bytes total, fitting a single bump
// size class). `struct TsArray` itself stays 56 bytes for embedded/stack uses.
#define TS_ARRAY_INLINE_BYTES 48

typedef struct {
  TsArray a;
  uint64_t inline_data[TS_ARRAY_INLINE_BYTES / sizeof(uint64_t)];
} TsHeapArray;

static inline int array_uses_inline(const TsArray *a) {
  return ((uint32_t)a->kind & TS_ARRAY_INLINE) != 0
         && a->data == (const char *)((const TsHeapArray *)(const void *)a)->inline_data;
}

// What an array with no room points at: an address no write ever reaches,
// since a store into an array of capacity zero grows it first, and one that is
// never handed to `free` or `realloc`.
char tsi_no_payload[8];

// A payload of up to `TS_PAYLOAD_SMALL` bytes comes from the size classes and
// a bigger one from the C library, which of the two being a function of the
// capacity and the element size, so nothing has to remember it. Most arrays
// a request makes hold a few elements, a record's keys for a `for...in` or a
// match's groups, and the C library's allocation and release of those were a
// fifteenth of a Hono request. Past eight words the reason under
// `ts_array_new` takes over: `realloc` grows a block in place.
char *tsi_payload_alloc(size_t n, int zeroed) {
  if (n <= TS_PAYLOAD_SMALL) {
    char *d = tsi_bump_k(n, TS_K_ARRAY_DATA);
    if (zeroed) memset(d, 0, n);
    return d;
  }
  return zeroed ? tsi_xalloc_k(n, TS_K_ARRAY_DATA) : tsi_xalloc_uninit_k(n, TS_K_ARRAY_DATA);
}

void tsi_array_payload_free(TsArray *a) {
  if (array_uses_inline(a)) {
    a->data = NULL;
    return;
  }
  if (a->data && a->data != tsi_no_payload) {
    const size_t n = (size_t)(a->cap * a->elem_size);
    if (n <= TS_PAYLOAD_SMALL) {
      tsi_bump_free(a->data, n);
    } else {
      tsi_stat_release(n);
#ifdef TS_RC_CHECK
      memset(a->data, TS_POISON, n);
#endif
      free(a->data);
    }
  }
  a->data = NULL;
}

// An array's element operations, and with them the header bit that tells the
// cycle collector it may walk the array: elements the walk can follow, a
// payload of its own and not published. The collector reads the bit before
// anything else, so it has to change wherever the operations do.
static inline void array_set_eops(TsArray *a, const TsElemOps *eops) {
  a->eops = eops;
  const int walked = eops && eops->child != TS_CHILD_NONE && !a->owner
                     && ((uint32_t)a->kind & TS_ARRAY_PUBLISHED) == 0;
  a->kind = (int32_t)(walked ? (uint32_t)a->kind | TS_TRACED : (uint32_t)a->kind & ~TS_TRACED);
}

TsArray *ts_array_new(int64_t elem_size, int64_t len, const TsElemOps *eops) {
  // Small arrays up to 48 bytes of payload live in a single `TsHeapArray`
  // block (104 bytes) with zero separate payload allocation or free.
  // Only the live prefix `[0, len)` needs zeroing (zero bytes for `[]`); slots
  // past `len` are written before `len` advances or explicitly zeroed by
  // `ts_array_ensure`.
  if (elem_size > 0 && elem_size <= TS_ARRAY_INLINE_BYTES && len >= 0
      && (size_t)len <= (size_t)(TS_ARRAY_INLINE_BYTES / (size_t)elem_size)) {
    TsHeapArray *ha = tsi_bump_k(sizeof(TsHeapArray), TS_K_ARRAY_HDR);
    TsArray *a = &ha->a;
    a->rc = 1;
    a->kind = (int32_t)(TS_OBJ_ARRAY | TS_ARRAY_INLINE);
    a->len = len;
    a->cap = (int64_t)(TS_ARRAY_INLINE_BYTES / (size_t)elem_size);
    a->elem_size = elem_size;
    a->data = (char *)ha->inline_data;
    a->owner = NULL;
    if (eops == &ts_elem_nothing) memset(ha->inline_data, 0, sizeof ha->inline_data);
    else if (len > 0) memset(ha->inline_data, 0, (size_t)(len * elem_size));
    array_set_eops(a, eops);
    return a;
  }
  // The header comes from the bump chunks, recycled through its size class.
  // It once measured slower there, `03_array_write` at twice the time and a
  // compiled type checker at 193 ms against 142, and both were the chunks'
  // faults stalling on huge-page compaction (`bump_chunk`). Without the stall,
  // `03_array_write` is 107.5 million cycles against 108.4 with the header on
  // `malloc`, a churn of three-element arrays is 259 million against 384, and
  // tsc-ts allocates its arrays at the pace of everything else.
  // Every field of the header is assigned below, so the block does not have to
  // arrive zeroed. Only the payload does, a slot past `len` being read as a
  // hole and a counted one released.
  TsArray *a = tsi_bump_k(sizeof(TsArray), TS_K_ARRAY_HDR);
  a->rc = 1;
  a->kind = TS_OBJ_ARRAY;
  a->len = len;
  // Exactly what it holds, as `Vec::with_capacity` and Swift's literal
  // initialiser reserve: `[]` asks for no payload slots at all, and the first
  // push grows it. Eight slots for every array was a third of a compiled
  // checker's array memory spent on lists that never reached one.
  a->cap = len;
  a->elem_size = elem_size;
  // The payload has to arrive zeroed: a slot past `len` is read as a hole and
  // a counted one is released, and neither survives reading uninitialised
  // memory. It comes from the C library, whose `realloc` grows a block in
  // place when the memory after it is free: an array pushed to sixty-four
  // elements from the size classes was a copy at every doubling, and a quarter
  // of the cycles of a churn of them. An empty one is `tsi_no_payload` and
  // asks for nothing.
  a->data = len ? tsi_payload_alloc((size_t)(len * elem_size), 1) : tsi_no_payload;
  // Owns its payload, which every array made here does. A view is made by
  // `ts_buffer_view` instead and is the only thing that sets this.
  a->owner = NULL;
  array_set_eops(a, eops);
  return a;
}

// The same array with its payload left as it lies, for a caller that is about
// to write every slot of it.
//
// `ts_clone_plain` is that caller: it `memcpy`s the source over the whole
// length, so the zeroing `ts_array_new` does is a second write of the same
// bytes. A thousand numbers copied that way is 8 KB written twice, which is 71
// nanoseconds against 40. Only the slots past `len` are zeroed here, which is
// the invariant that mattered: a slot past the end is read as a hole and a
// counted one is released.
TsArray *tsi_array_uninit(int64_t elem_size, int64_t len, const TsElemOps *eops) {
  if (elem_size > 0 && elem_size <= TS_ARRAY_INLINE_BYTES && len >= 0
      && (size_t)len <= (size_t)(TS_ARRAY_INLINE_BYTES / (size_t)elem_size)) {
    TsHeapArray *ha = tsi_bump_k(sizeof(TsHeapArray), TS_K_ARRAY_HDR);
    TsArray *a = &ha->a;
    a->rc = 1;
    a->kind = (int32_t)(TS_OBJ_ARRAY | TS_ARRAY_INLINE);
    a->len = len;
    a->cap = (int64_t)(TS_ARRAY_INLINE_BYTES / (size_t)elem_size);
    a->elem_size = elem_size;
    a->data = (char *)ha->inline_data;
    a->owner = NULL;
    array_set_eops(a, eops);
    if (a->cap > len) memset(a->data + len * elem_size, 0, (size_t)((a->cap - len) * elem_size));
    return a;
  }
  TsArray *a = tsi_bump_k(sizeof(TsArray), TS_K_ARRAY_HDR);
  a->rc = 1;
  a->kind = TS_OBJ_ARRAY;
  a->len = len;
  a->cap = len;
  a->elem_size = elem_size;
  a->data = len ? tsi_payload_alloc((size_t)(len * elem_size), 0) : tsi_no_payload;
  a->owner = NULL;
  array_set_eops(a, eops);
  if (a->cap > len) memset(a->data + len * elem_size, 0, (size_t)((a->cap - len) * elem_size));
  return a;
}

void ts_array_dup(TsArray *a) {
  tsi_stat_rc(TS_RCS_ARR, TS_RCS_DUP);
  if (!a) {
    tsi_stat_rc(TS_RCS_ARR, TS_RCS_INERT);
    return;
  }
  int32_t n = tsi_rc_read(&a->rc);
  if (n == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_ARR, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if ((a->kind & TS_KIND_MASK) != TS_OBJ_ARRAY)
    rc_fail("dup of an array with a corrupt kind, probably already freed", a);
#endif
  tsi_rc_dup_read(&a->rc, n);
}

// Whether a resolved cycle child can actually lie on a collectable cycle:
// persistent (`rc == 0`) or shared (`rc < 0`) objects are never collected here,
// and plain objects without `TS_TRACED` have out-degree zero in the cycle graph.
static inline int child_is_live_traced(TsCounted *c) {
  if (!c || tsi_rc_read(&c->rc) <= 0) return 0;
  const uint32_t kind = (uint32_t)c->kind;
  if (kind & TS_TRACED) return 1;
  return (kind & TS_KIND_MASK) != TS_OBJ_PLAIN && tsi_traceable(c);
}

// Fast inline cycle-child check for an `unknown`-tagged value, avoiding
// out-of-line `tsi_child_of` / `tsi_traceable` calls for primitives, strings,
// boxed numbers, records, arrays, and plain compiler-laid-out objects.
static inline int unknown_is_live_traced(void *v, int32_t child) {
  if (!v || v == tsi_null || !tsi_num_is_cell(v)) return 0;
  const uintptr_t w = (uintptr_t)v;
  const uint32_t tag = (uint32_t)(w & 7u);
  if (!tag) return 0;
  if (tag == tsi_unknown_tag[TSI_UNK_BOOL]
      || tag == tsi_unknown_tag[TSI_UNK_STR]
      || tag == tsi_unknown_tag[TSI_UNK_NUM]) {
    return 0;
  }
  void *bare = (void *)(w & ~(uintptr_t)7u);
  if (!bare) return 0;
  if (tag == tsi_unknown_tag[TSI_UNK_DESC]) {
    TsHeader *h = ts_header(bare);
    if (tsi_rc_read(&h->rc) <= 0) return 0;
    const uint32_t kind = (uint32_t)h->kind;
    if ((kind & TS_KIND_MASK) == TS_OBJ_PLAIN) return (kind & TS_TRACED) != 0;
    return child_is_live_traced(tsi_child_of(v, child));
  }
  if (tag == tsi_unknown_tag[TSI_UNK_REC]) {
    TsCounted *c = (TsCounted *)bare;
    return c->rc > 0 && ((uint32_t)c->kind & TS_TRACED) != 0;
  }
  if (tag == tsi_unknown_tag[TSI_UNK_ARR]) {
    TsArray *a = (TsArray *)bare;
    return tsi_rc_read(&a->rc) > 0 && !a->owner && a->eops && a->eops->child
           && (a->len != 0 || ((uint32_t)a->kind & TS_ARRAY_VIEW) != 0);
  }
  return child_is_live_traced(tsi_child_of(v, child));
}

// Whether a small traced array currently holds any child the cycle collector
// would follow. An array with none has out-degree zero in the cycle graph and
// cannot lie on a cycle.
static inline int array_has_traced_child(const TsArray *a) {
  if ((uint32_t)a->kind & TS_ARRAY_VIEW) {
    const TsArrayView *v = (const TsArrayView *)(const void *)a;
    return v->backing && child_is_live_traced((TsCounted *)v->backing);
  }
  if (a->len == 0) return 0;
  if (a->len > 16) return 1;
  const char *at = a->data;
  const int64_t w = a->elem_size;
  const int32_t child = a->eops->child;
  if (a->eops->any == TSI_ANY_UNKNOWN) {
    for (int64_t i = 0, n = a->len; i < n; i++, at += w) {
      if (unknown_is_live_traced(ts_load_ptr(at), child)) return 1;
    }
    return 0;
  }
  if (child == TS_CHILD_OBJECT && w == TS_PTR) {
    for (int64_t i = 0, n = a->len; i < n; i++, at += TS_PTR) {
      void *v = ts_load_ptr(at);
      if (v && child_is_live_traced((TsCounted *)__builtin_assume_aligned((char *)v - TS_HDR, TS_HDR)))
        return 1;
    }
    return 0;
  }
  if (child == TS_CHILD_HEAD && w == TS_PTR) {
    for (int64_t i = 0, n = a->len; i < n; i++, at += TS_PTR) {
      TsCounted *v = (TsCounted *)ts_load_ptr(at);
      if (v && child_is_live_traced(v)) return 1;
    }
    return 0;
  }
  for (int64_t i = 0, n = a->len; i < n; i++, at += w) {
    if (child_is_live_traced(tsi_child_of(ts_load_ptr(at), child))) return 1;
  }
  return 0;
}

__attribute__((noinline)) static void array_maybe_buffer(TsArray *a) {
  if (a->len == 0 && !((uint32_t)a->kind & TS_ARRAY_VIEW)) return;
  if (array_has_traced_child(a)) tsi_cycle_candidate((TsCounted *)a);
}

// Split so the count that does not reach zero can be inlined into the caller,
// which is the whole of most releases: the walk over the elements and the two
// ways of giving the block back are what make this too big to inline whole.
__attribute__((noinline)) static void array_free(TsArray *a);

void ts_array_drop(TsArray *a) {
  tsi_stat_rc(TS_RCS_ARR, TS_RCS_DROP);
  if (!a) {
    tsi_stat_rc(TS_RCS_ARR, TS_RCS_INERT);
    return;
  }
  int32_t n = tsi_rc_read(&a->rc);
  if (n == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_ARR, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if ((a->kind & TS_KIND_MASK) != TS_OBJ_ARRAY)
    rc_fail("drop of an array with a corrupt kind, probably already freed", a);
#endif
  if (n > 1) {
    a->rc = n - 1;
    // Offered once until a collection takes it: the bit is the test the
    // collector would make first, made here so that an array already waiting
    // costs no call. A compiled checker's arrays of types were released
    // millions of times between collections, each a call that returned.
    if (!((uint32_t)a->kind & TS_BUFFERED) && !a->owner
        && (((uint32_t)a->kind & TS_ARRAY_VIEW) || (a->len != 0 && a->eops && a->eops->child)))
      array_maybe_buffer(a);
    return;
  }
  if (__builtin_expect(n < 0, 0)) {
    if (__atomic_fetch_add(&a->rc, 1, __ATOMIC_ACQ_REL) != -1) return;
  }
  // At one, because `array_free` and everything under it read the count the
  // way a thread-local value carries it. A shared array reaches its last
  // reference from below, which leaves a zero that means persistent.
  tsi_stat_rc(TS_RCS_ARR, TS_RCS_FREED);
  if (__builtin_expect((a->len == 0 || !a->eops || !a->eops->drop) && !a->owner
                       && ((uint32_t)a->kind
                           & (TS_BUFFERED | TS_ARRAY_MATCH | TS_ARRAY_TEMPLATE | TS_ARRAY_VIEW))
                              == 0, 1)) {
    if (__builtin_expect(array_uses_inline(a), 1)) {
#ifdef TS_RC_CHECK
      memset(a, TS_POISON, sizeof(TsHeapArray));
#endif
      tsi_bump_free(a, sizeof(TsHeapArray));
      return;
    }
    if (a->data == tsi_no_payload) {
      const size_t hdr_size = ((uint32_t)a->kind & TS_ARRAY_INLINE) ? sizeof(TsHeapArray) : sizeof(TsArray);
#ifdef TS_RC_CHECK
      memset(a, TS_POISON, hdr_size);
#endif
      tsi_bump_free(a, hdr_size);
      return;
    }
  }
  a->rc = 1;
  array_free(a);
}

// Hand a value and everything it reaches to the threads.
//
// One way only, and once done it stays done: a value several threads have held
// cannot be proved back into one thread's hands, and the alternative to that
// proof is a wrong answer. So what it costs is that the thread that shared it
// pays an atomic on every later count of it too, which is the price of the
// value being readable from a parallel body at all.
//
// The walk is shallow by design and deep enough for what may cross. A string
// has nothing under it. An array's elements are reached through the same
// `eops->child` the cycle collector's traversal uses, so an array of strings
// shares its strings and an array of numbers has nothing to share. A value
// this cannot walk is refused where the program wrote it, in
// `lower::parallel`, rather than half-shared here.
// `void *` rather than the type each shares, and that is not cosmetic: both
// are called through the one function pointer an emitted walk hands to
// `ts_share_value` and to `ts_share_elems`, and calling a function through a
// pointer of a different type is undefined behaviour whatever the ABI does.
// `--sanitize` is what said so.
void ts_share_str(void *p) {
  TsString *s = p;
  if (s) tsi_rc_share(&s->rc);
}

void ts_share_array(void *p) {
  TsArray *a = p;
  if (!a) return;
  tsi_rc_share(&a->rc);
  if (!a->eops || !a->eops->drop) return;
  for (int64_t i = 0; i < a->len; i++) {
    void *e = ts_load_ptr(a->data + i * a->elem_size);
    if (!e) continue;
    // A string's count is its first field and `child` says nothing about it:
    // the collector never follows one, a string having no way to reach
    // itself, so `ts_elem_str` is `TS_CHILD_NONE` and the walk that reads it
    // skipped every element. `--tsan` is what said so, on a `parFor` reading
    // an array of strings none of which had been handed over.
    if (a->eops->any == TSI_ANY_STR) {
      tsi_rc_share(&((TsString *)e)->rc);
      continue;
    }
    TsCounted *c = tsi_child_of(e, a->eops->child);
    if (c) tsi_rc_share(&c->rc);
  }
}

// An array whose elements are counted and reach further than one level.
//
// `ts_share_array` above walks its elements through `eops`, which is exact for
// a string and blind past it: an array of records has to share what each
// record holds, and only the emitter knows what that is. So the element's own
// walk comes in as a function and this is the loop around it.
void ts_share_elems(void *p, void (*f)(void *)) {
  TsArray *a = p;
  if (!a || ts_share_head(a)) return;
  if (!f) return;
  for (int64_t i = 0; i < a->len; i++) {
    void *e = ts_load_ptr(a->data + i * a->elem_size);
    if (e) f(e);
  }
}

typedef struct {
  TsArray a;
  TsArray *raw;
} TsTemplateStrings;

// Construct a `TemplateStringsArray` carrying both the cooked strings and the
// `.raw` array, word-compatible with `TsArray` (`string[]`) everywhere.
TsArray *ts_template_strings_new(TsArray *cooked, TsArray *raw) {
  TsTemplateStrings *t = tsi_bump_k(sizeof(TsTemplateStrings), TS_K_ARRAY_HDR);
  t->a.rc = 1;
  t->a.kind = (int32_t)(TS_OBJ_ARRAY | TS_ARRAY_TEMPLATE);
  t->a.len = cooked ? cooked->len : 0;
  t->a.cap = t->a.len;
  t->a.elem_size = TS_PTR;
  t->a.eops = &ts_elem_str;
  t->a.owner = NULL;
  t->a.data = t->a.cap ? tsi_payload_alloc((size_t)(t->a.cap * TS_PTR), 0) : NULL;
  for (int64_t i = 0; i < t->a.len; i++) {
    TsString *s = (TsString *)ts_load_ptr(cooked->data + i * TS_PTR);
    if (s) ts_str_dup(s);
    ts_store_ptr(t->a.data + i * TS_PTR, s);
  }
  if (raw) ts_array_dup(raw);
  t->raw = raw;
  return &t->a;
}

TsArray *ts_template_strings_raw(TsArray *a) {
  if (!a) return ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (((uint32_t)a->kind & TS_ARRAY_TEMPLATE) != 0) {
    TsArray *raw = ((TsTemplateStrings *)(void *)a)->raw;
    if (raw) {
      ts_array_dup(raw);
      return raw;
    }
  }
  ts_array_dup(a);
  return a;
}

__attribute__((noinline, cold)) static void array_free_blocks_special(TsArray *a) {
  const uint32_t kind = (uint32_t)a->kind;
  if (kind & TS_ARRAY_VIEW) {
    TsArrayView *v = (TsArrayView *)(void *)a;
#ifdef TS_RC_CHECK
    memset(v, TS_POISON, sizeof(TsArrayView));
#endif
    tsi_bump_free(v, sizeof(TsArrayView));
    return;
  }
  if (kind & TS_ARRAY_MATCH) {
    tsi_match_free_blocks(a);
    return;
  }
  if (kind & TS_ARRAY_TEMPLATE) {
    TsTemplateStrings *t = (TsTemplateStrings *)(void *)a;
    if (t->raw) ts_array_drop(t->raw);
    tsi_array_payload_free(a);
#ifdef TS_RC_CHECK
    memset(t, TS_POISON, sizeof(TsTemplateStrings));
#endif
    tsi_bump_free(t, sizeof(TsTemplateStrings));
    return;
  }
  const size_t hdr_size = (kind & TS_ARRAY_INLINE) ? sizeof(TsHeapArray) : sizeof(TsArray);
  // A view frees nothing of the payload: the bytes belong to the buffer and to
  // every other view of it, and what it gives back is the reference it holds.
  tsi_view_release(a->owner, a);
  a->owner = NULL;
  a->data = NULL;
#ifdef TS_RC_CHECK
  memset(a, TS_POISON, hdr_size);
#endif
  tsi_bump_free(a, hdr_size);
}

// The blocks an array is made of, without touching the elements.
//
// Normal release and cycle collection both arrive after releasing elements.
// Keeping block cleanup here also preserves buffered roots until collection.
void tsi_array_free_blocks(TsArray *a) {
  const uint32_t kind = (uint32_t)a->kind;
  if (__builtin_expect((kind & (TS_ARRAY_VIEW | TS_ARRAY_MATCH | TS_ARRAY_TEMPLATE)) != 0
                       || a->owner != NULL, 0)) {
    array_free_blocks_special(a);
    return;
  }
  const size_t hdr_size = (kind & TS_ARRAY_INLINE) ? sizeof(TsHeapArray) : sizeof(TsArray);
  tsi_array_payload_free(a);
#ifdef TS_RC_CHECK
  memset(a, TS_POISON, hdr_size);
#endif
  tsi_bump_free(a, hdr_size);
}

__attribute__((noinline)) static void array_free(TsArray *a) {
  if ((uint32_t)a->kind & TS_ARRAY_VIEW) {
    a->rc = 0;
    TsArrayView *v = (TsArrayView *)(void *)a;
    TsArray *backing = v->backing;
    v->backing = NULL;
    if (backing) ts_array_drop(backing);
    if ((uint32_t)a->kind & TS_BUFFERED) {
      tsi_cycle_free((TsCounted *)a);
    } else {
      tsi_array_free_blocks(a);
    }
    return;
  }
  // Whether the collector may be holding it: traced now, or buffered while
  // its operations traced, which a table handed over since (`ts_array_holds`)
  // need not still say. One in the buffer is the collector's to give back.
  const int collected = (!a->owner && a->eops && a->eops->child) || ((uint32_t)a->kind & TS_BUFFERED);
  // A buffered root whose last reference is gone must not be mistaken for
  // an externally held value if a child release triggers collection.
  if (collected) a->rc = 0;
  const TsElemOps *ops = a->eops;
  if (ops && ops->drop) {
    // The stride, the payload and the release are held rather than read per
    // element. The call in the loop can write anything as far as the compiler
    // knows, so it reloaded all four of them each time round and put an `imul`
    // on the critical path; releasing a thousand strings was 20 instructions
    // an element where the work is four. Nothing under here can move this
    // array: its last external reference is being released, so an element
    // that reaches back would be a cycle, which is the
    // collector's and not this loop's.
    array_drop_range(ops, a->data, a->elem_size, a->len);
  }
  if ((uint32_t)a->kind & TS_BUFFERED) {
    tsi_cycle_free((TsCounted *)a);
  } else if (__builtin_expect(!a->owner
                              && ((uint32_t)a->kind
                                  & (TS_ARRAY_MATCH | TS_ARRAY_TEMPLATE | TS_ARRAY_INLINE))
                                     == TS_ARRAY_INLINE
                              && array_uses_inline(a), 1)) {
#ifdef TS_RC_CHECK
    memset(a, TS_POISON, sizeof(TsHeapArray));
#endif
    tsi_bump_free(a, sizeof(TsHeapArray));
  } else {
    tsi_array_free_blocks(a);
  }
}

// What a frame array holds, let go where the frame's local dies. The array
// itself is the frame's, a count of zero, and nothing frees it; what it was
// packed with are references of their own, which `array_free` would have
// released had the array been on the heap.
// An array a region holds: its header and its payload are the region's and go
// with it, so what is let go here is only what it holds.
static void array_region_release(void *p) {
  TsArray *a = p;
  array_drop_range(a->eops, a->data, a->elem_size, a->len);
  if (a->owner) {
    tsi_view_release(a->owner, a);
    a->owner = NULL;
    a->data = NULL;
  }
}

// Its payload is the region's, so an array whose elements are the region's
// own members leaves nothing for the region's free to do.
TsArray *ts_array_new_in(void *region, int64_t elem_size, int64_t len, const TsElemOps *eops, int32_t closed) {
  // Room for the first pushes from the start, in the header's own block.
  // Only the live prefix `[0, len)` needs zeroing; slots past `len` are
  // written before `len` advances or explicitly zeroed by `ts_array_ensure`.
  const int64_t cap = len > 8 ? len : 8;
  const int64_t payload = (int64_t)TS_ROUND((size_t)(cap * elem_size));
  TsArray *a = (TsArray *)tsi_region_raw(region, TS_ROUND(sizeof(TsArray)) + (size_t)payload);
  a->rc = TS_RC_PERSISTENT;
  a->kind = (int32_t)(TS_OBJ_ARRAY | TS_IN_REGION);
  a->len = len;
  a->cap = cap;
  a->elem_size = elem_size;
  a->data = (char *)a + TS_ROUND(sizeof(TsArray));
  a->eops = eops;
  a->owner = NULL;
  if (len > 0) memset(a->data, 0, (size_t)(len * elem_size));
  if (!closed && eops && eops->drop) ts_region_adopt(region, a, array_region_release);
  return a;
}

void ts_array_frame_release(TsArray *a) {
  if (!a) return;
  array_drop_range(a->eops, a->data, a->elem_size, a->len);
}

static void array_retain_all(TsArray *r);

// A rest array a body keeps or writes, taken over as its own. One the caller
// holds alone on the heap is what a call packing a fresh array hands over, and
// is kept as it is. Anything else is copied: an array in the caller's frame,
// which ends with the call, and one the caller reads again, which is what an
// `apply` handing its list to each listener in turn passes, and which a
// listener writing to its own `args` must not change for the next one.
TsArray *ts_array_own_rest(TsArray *a) {
  if (a->owner == NULL && tsi_rc_read(&a->rc) == 1) {
    ts_array_dup(a);
    return a;
  }
  TsArray *r = ts_array_new(a->elem_size, a->len, a->eops);
  memcpy(r->data, a->data, (size_t)(a->len * a->elem_size));
  array_retain_all(r);
  return r;
}

// The same array under a second reference, which a list handed to a call it
// will be read after holds across that call.
TsArray *ts_array_lend(TsArray *a) {
  ts_array_dup(a);
  return a;
}

// Fast-path narrowing `Array<unknown>` -> `Array<number>`: validates that every
// element carries `TSI_UNK_NUM` before allocating, then unboxes all doubles
// into a fresh `TsArray` with zero `dup` / `drop` calls. Returns NULL if any
// element is not a number (or `src` is not a plain `unknown[]`) so the caller
// falls back to its error-reporting loop.
TsArray *ts_array_unbox_f64(TsArray *src, const TsElemOps *num_ops) {
  if (__builtin_expect(!src || src->elem_size != TS_PTR
                       || ((uint32_t)src->kind & TS_ARRAY_VIEW) != 0
                       || src->eops != tsi_unknown_ops
                       || !tsi_unknown_ready(), 0)) {
    return NULL;
  }
  const int64_t len = src->len;
  if (len == 0) return ts_array_new(8, 0, num_ops);
  const uintptr_t num_tag = tsi_unknown_tag[TSI_UNK_NUM];
  if (__builtin_expect(num_tag == 0, 0)) return NULL;
  const char *const sdata = src->data;
  for (int64_t i = 0; i < len; i++) {
    const uintptr_t w = (uintptr_t)ts_load_ptr(sdata + i * TS_PTR);
    if (__builtin_expect((w & 7u) != num_tag || w == num_tag, 0)) return NULL;
  }
  TsArray *dst = tsi_array_uninit(8, len, num_ops);
  char *const ddata = dst->data;
  for (int64_t i = 0; i < len; i++) {
    const double d = tsi_num_get(ts_load_ptr(sdata + i * TS_PTR));
    memcpy(ddata + i * 8, &d, sizeof d);
  }
  return dst;
}

/// Every element a new array copied out of an existing one is a second
/// reference to the same value, so it needs a count of its own. The
/// destination's own `eops` decides, not the source's: an array that will not
/// release its payload must not retain it either, and one that will must,
/// whichever array the bytes were copied from.
static void array_retain_all(TsArray *r) {
  array_dup_range(r->eops, r->data, r->elem_size, r->len);
}

// The element operations for the types the runtime itself builds arrays of.
// The compiler names these directly; a class gets one emitted alongside its
// release function.
TS_ELEM_OPS_ANY(ts_elem_str, TsString, ts_str_dup, ts_str_drop, TSI_ANY_STR);

// Whether a string array holds this string. `includes` on an array is emitted
// as a loop, because the comparison depends on the element type; this is the
// one element type a caller in C has, and `module.isBuiltin` is what asks.
int32_t ts_str_array_has(TsArray *a, TsString *s) {
  if (!a || !s) return 0;
  for (int64_t i = 0; i < a->len; i++) {
    TsString *e = ts_load_ptr(a->data + i * TS_PTR);
    if (e && ts_str_eq(e, s)) return 1;
  }
  return 0;
}
// An array of arrays is one the collector can walk: the element is a value the
// runtime laid out, so its count is the first field rather than the eight
// bytes in front of it.
TS_ELEM_OPS_CHILD(ts_elem_array, TsArray, ts_array_dup, ts_array_drop, TSI_ANY_ARR,
                  TS_CHILD_HEAD);
void ts_iter_dup(TsIter *it);
void ts_iter_drop(TsIter *it);
TS_ELEM_OPS(ts_elem_iter, TsIter, ts_iter_dup, ts_iter_drop);

// Takes a private copy of every page in a block the allocator carried over.
//
// Growing a large allocation does not copy it: the old pages are remapped into
// the new block and the copy is deferred to the first write to each one. A
// fill loop only ever writes the region that was just added, so the carried
// prefix stays shared, and it is whatever reads or writes the array *next*
// that pays, one fault per page, in the middle of a loop that should have been
// bandwidth-bound.
//
// Touching a byte per page settles the whole prefix in one sweep instead.
// Measured on two arrays of twenty million elements, `b[i] = a[i] * 2` over
// them: 39 ms without this and 17 with, against 6 ms spent here. The same loop
// over arrays that were allocated at their final size, and so never carried
// anything, is 18 ms, which is what says this is the difference rather than
// something else.
//
// Only large blocks: a small one is copied inside the allocator's own heap and
// has no pages of its own to take.
#define TS_CLAIM_MIN ((size_t)1 << 20)

static void claim_pages(char *p, size_t n) {
  if (n < TS_CLAIM_MIN) return;
  // `getpagesize` left POSIX in 2008 and libc hides it under the feature
  // macros this is built with, exactly as `usleep` was hidden from the probe.
  static size_t page;
  if (!page) page = (size_t)sysconf(_SC_PAGESIZE);
  for (size_t o = 0; o < n; o += page) {
    // Read and write back the same byte, which is the least that takes the
    // page. `volatile` is what stops it being optimised away as a no-op.
    volatile char *slot = (volatile char *)p + o;
    *slot = *slot;
  }
}

// The memset looks like waste for a push, which overwrites its slot straight
// away, but taking it out measured slower: it faults the new pages in one
// sequential sweep instead of one at a time under the fill loop.
// `noinline` and `cold` for the reason `bump_chunk` is: `ts_array_push_slot`
// is a compare and a bump, and it is inlined into every push by the link-time
// pass only while it stays that size. With this body in line it was a call per
// element, and building an array of five million objects paid one.
__attribute__((noinline, cold)) static void grow_to(TsArray *a, int64_t cap) {
  // Doubling from four, `Vec`'s minimum for a small element: an array that
  // was made empty and takes one push costs four slots rather than eight.
  int64_t n = a->cap ? a->cap * 2 : 4;
  while (n < cap) n *= 2;
  size_t carried = (size_t)(a->cap * a->elem_size);
  const size_t want = (size_t)(n * a->elem_size);
  char *d;
  if ((uint32_t)a->kind & TS_IN_REGION) {
    // Region slabs are already faulted and bumped in O(1), so grow small
    // arrays by 4x to halve copy chains, extend in place when at the bump
    // tip, and skip tail zeroing (callers write or explicitly zero gaps).
    int64_t rn = a->cap ? (a->cap < 32 ? a->cap * 4 : a->cap * 2) : 8;
    while (rn < cap) rn *= 2;
    const size_t rwant = (size_t)(rn * a->elem_size);
    const size_t used = (size_t)(a->len * a->elem_size);
    a->data = tsi_region_realloc_raw(tsi_region_of(a), a->data, carried, used, rwant);
    a->cap = rn;
    return;
  }
  if (array_uses_inline(a)) {
    // Growing out of the inline buffer: keep `TS_ARRAY_INLINE` set on `a->kind`
    // because the header block size is still `sizeof(TsHeapArray)`.
    d = tsi_payload_alloc(want, 0);
    const size_t used = (size_t)(a->len * a->elem_size);
    if (used) memcpy(d, a->data, used);
    memset(d + used, 0, want - used);
    a->data = d;
    a->cap = n;
    return;
  }
  if (want <= TS_PAYLOAD_SMALL) {
    d = carried ? tsi_bump_grow(a->data, carried, want, TS_K_ARRAY_DATA) : tsi_bump_k(want, TS_K_ARRAY_DATA);
  } else if (carried && carried <= TS_PAYLOAD_SMALL) {
    d = tsi_xalloc_uninit_k(want, TS_K_ARRAY_DATA);
    memcpy(d, a->data, carried);
    tsi_bump_free(a->data, carried);
  } else {
    d = realloc(a->data == tsi_no_payload ? NULL : a->data, want);
    if (!d) trap("out of memory");
    tsi_stat_req_k((size_t)((n - a->cap) * a->elem_size), TS_K_ARRAY_DATA);
    tsi_stat_reserve((size_t)((n - a->cap) * a->elem_size));
    // Only a payload this big carries pages worth claiming.
    claim_pages(d, carried);
  }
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
    char *tail = a->data + a->len * a->elem_size;
    const size_t zero_bytes = (size_t)((index + 1 - a->len) * a->elem_size);
    if (__builtin_expect(zero_bytes == 8, 1)) {
      uint64_t z = 0;
      memcpy(tail, &z, 8);
    } else if (zero_bytes <= 64) {
      uint64_t z = 0;
      if (zero_bytes >= 8) {
        char *p = tail;
        char *end = tail + zero_bytes - 8;
        if (zero_bytes >= 40) {
          memcpy(p, &z, 8);
          memcpy(p + 8, &z, 8);
          memcpy(p + 16, &z, 8);
          memcpy(p + 24, &z, 8);
          p += 32;
        }
        if (p + 16 <= end) {
          memcpy(p, &z, 8);
          memcpy(p + 8, &z, 8);
          p += 16;
        }
        if (p + 8 <= end) {
          memcpy(p, &z, 8);
          p += 8;
        }
        memcpy(p, &z, 8);
        memcpy(end, &z, 8);
      } else if (zero_bytes >= 4) {
        uint32_t z4 = 0;
        memcpy(tail, &z4, 4);
        memcpy(tail + zero_bytes - 4, &z4, 4);
      } else if (zero_bytes >= 1) {
        tail[0] = 0;
        tail[zero_bytes >> 1] = 0;
        tail[zero_bytes - 1] = 0;
      }
    } else {
      memset(tail, 0, zero_bytes);
    }
    a->len = index + 1;
  }
  return a->data;
}

// `a.length = n`. Growing is what a store past the end does, padding and
// all; shrinking releases what each cut-off slot held, as popping it would.
// The length is set first, so a release that reaches back into this array
// finds it already short. Anything but a whole number below 2^32 is the
// `RangeError` node throws.
void ts_array_set_length(TsArray *a, double n) {
  if (!(n >= 0 && n <= 4294967295.0 && n == (double)(int64_t)n))
    tsi_throw_named("RangeError", "Invalid array length");
  int64_t want = (int64_t)n, had = a->len;
  if (want > had) {
    ts_array_ensure(a, want - 1);
    return;
  }
  a->len = want;
  if (!a->eops || !a->eops->drop) return;
  const TsElemOps *ops = a->eops;
  void (*drop)(void *) = ops->drop;
  if (ops->any == TSI_ANY_UNKNOWN) {
    for (int64_t i = want; i < had; i++) {
      char *at = a->data + i * a->elem_size;
      void *e = ts_load_ptr(at);
      memset(at, 0, (size_t)a->elem_size);
      elem_drop_unknown_fast(e, drop);
    }
  } else if (ops->any == TSI_ANY_STR) {
    for (int64_t i = want; i < had; i++) {
      char *at = a->data + i * a->elem_size;
      void *e = ts_load_ptr(at);
      memset(at, 0, (size_t)a->elem_size);
      map_str_drop_fast((TsString *)e);
    }
  } else {
    for (int64_t i = want; i < had; i++) {
      char *at = a->data + i * a->elem_size;
      void *e = ts_load_ptr(at);
      memset(at, 0, (size_t)a->elem_size);
      if (elem_needs_rc_any(TSI_ANY_NONE, e)) drop(e);
    }
  }
}

void tsi_array_reserve(TsArray *a, int64_t want) {
  if (want > a->cap) grow_to(a, want);
}

void *ts_array_push_slot(TsArray *a) {
  if (a->len == a->cap) grow_to(a, a->cap + 1);
  return a->data + a->len++ * a->elem_size;
}

// -------------------------------------------------------- array methods
//
// `kind` describes the element so one C implementation can serve every
// element type: 0 = double, 1 = string, 2 = pointer, 3 = bool, 4 = i64.
enum { K_F64 = 0, K_STR = 1, K_PTR = 2, K_BOOL = 3, K_I64 = 4 };

// One allocation for the whole result.
//
// This was two concatenations an element, so joining twenty thousand words
// built forty thousand rope nodes and threw away an intermediate string per
// element before flattening the lot. None of that is needed: for strings the
// length is a sum of what is already there, and for everything else each
// element's spelling is ASCII and fits `TS_NUM_BUF`, so the bound is
// arithmetic and the buffer keeps whatever it does not use.
TsString *ts_array_join(TsArray *a, TsString *sep, int32_t kind) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    int64_t len = ts_array_view_len(a);
    if (len == 0) return ts_str_new_lit("");
    TsArray *tmp = ts_array_new(a->elem_size, len, a->eops);
    tmp->len = len;
    for (int64_t i = 0; i < len; i++) {
      void *val = ts_array_view_get(a, i);
      ts_store_ptr(tmp->data + i * tmp->elem_size, val);
    }
    TsString *out = ts_array_join(tmp, sep, kind);
    ts_array_drop(tmp);
    return out;
  }
  if (a->len == 0) return ts_str_new_lit("");
  const char *sd = ts_str_flatten(sep);
  int64_t gaps = a->len - 1;

  if (kind == K_STR) {
    int64_t total = gaps * sep->len, u16 = gaps * sep->u16len;
    // An empty slot, a match's group that took no part, joins as nothing,
    // which is what `undefined` joins as.
    for (int64_t i = 0; i < a->len; i++) {
      const TsString *e = ts_load_ptr(a->data + i * a->elem_size);
      if (!e) continue;
      total += e->len;
      u16 += e->u16len;
    }
    char *buf = tsi_bump_k((size_t)total + 1, TS_K_STR_DATA);
    char *o = buf;
    for (int64_t i = 0; i < a->len; i++) {
      if (i) o = tsi_wtf8_put(buf, o, sd, (size_t)sep->len);
      TsString *e = ts_load_ptr(a->data + i * a->elem_size);
      if (e) o = tsi_wtf8_put(buf, o, ts_str_flatten(e), (size_t)e->len);
    }
    *o = 0;
    return tsi_str_from_buf(buf, (size_t)total + 1, o - buf, u16);
  }

  // `false` is the longest of the fixed spellings and `[object]` is eight, so
  // `TS_NUM_BUF` bounds every one of them.
  if (a->len > (INT64_MAX - 1) / (TS_NUM_BUF + sep->len + 1)) {
    trap("joined string is too long");
  }
  char *data;
  TsString *s = tsi_str_grow(a->len * (TS_NUM_BUF + sep->len) + 1, &data);
  char *o = data;
  for (int64_t i = 0; i < a->len; i++) {
    if (i) o = tsi_copy_small(o, sd, (size_t)sep->len);
    const char *p = a->data + i * a->elem_size;
    switch (kind) {
      case K_F64: {
        double v;
        memcpy(&v, p, sizeof v);
        o += tsi_num_to_buf(v, o);
        break;
      }
      case K_I64: {
        int64_t v;
        memcpy(&v, p, sizeof v);
        o += tsi_int_to_buf(v, o);
        break;
      }
      case K_BOOL: {
        const char *t = *(const int8_t *)p ? "true" : "false";
        size_t n = *(const int8_t *)p ? 4u : 5u;
        memcpy(o, t, n);
        o += n;
        break;
      }
      default:
        memcpy(o, "[object]", 8);
        o += 8;
        break;
    }
  }
  *o = 0;
  // Every spelling written above is ASCII, so the only place the two lengths
  // can differ is a separator that is not.
  s->len = o - data;
  s->u16len = s->len - gaps * (sep->len - sep->u16len);
  return s;
}

// Whether a double is the absence an optional number holds rather than a
// number, which is `undefined` written where an index goes.
static int index_absent(double v) {
  uint64_t bits;
  memcpy(&bits, &v, sizeof bits);
  return bits == TS_OPT_NUM_UNDEF;
}

// An array ordered by the string each element converts to, where only the
// compiler can write that string: a tuple's. `keys` holds one an element, in
// the array's order, and both are left in the order the strings sort into.
// A stable merge over the positions, so two elements with one string keep
// the order they came in, which is the standard's sort.
void ts_array_sort_keyed(TsArray *a, TsArray *keys) {
  int64_t n = a->len;
  if (n < 2 || keys->len != n) return;
  int64_t *order = malloc((size_t)n * 2 * sizeof *order);
  if (!order) trap("out of memory sorting an array");
  int64_t *spare = order + n;
  for (int64_t i = 0; i < n; i++) order[i] = i;
  for (int64_t width = 1; width < n; width *= 2) {
    for (int64_t lo = 0; lo < n; lo += 2 * width) {
      int64_t mid = lo + width < n ? lo + width : n;
      int64_t hi = lo + 2 * width < n ? lo + 2 * width : n;
      int64_t i = lo, j = mid, k = lo;
      while (i < mid && j < hi) {
        TsString *x, *y;
        memcpy(&x, keys->data + order[i] * (int64_t)sizeof x, sizeof x);
        memcpy(&y, keys->data + order[j] * (int64_t)sizeof y, sizeof y);
        spare[k++] = ts_str_cmp(x, y) <= 0 ? order[i++] : order[j++];
      }
      while (i < mid) spare[k++] = order[i++];
      while (j < hi) spare[k++] = order[j++];
    }
    memcpy(order, spare, (size_t)n * sizeof *order);
  }
  size_t width = (size_t)a->elem_size;
  char *moved = malloc((size_t)n * width);
  if (!moved) trap("out of memory sorting an array");
  for (int64_t i = 0; i < n; i++) {
    memcpy(moved + (size_t)i * width, a->data + (size_t)order[i] * width, width);
  }
  memcpy(a->data, moved, (size_t)n * width);
  free(moved);
  free(order);
}

// The own properties of something indexed, which are its indices as strings:
// `Object.keys(["a", "b"])` is `["0", "1"]`, and an array's, a typed array's
// and a string's are all this over their lengths.
TsArray *ts_index_keys(int64_t len) {
  if (len < 0) len = 0;
  TsArray *keys = ts_array_new((int64_t)sizeof(void *), 0, &ts_elem_str);
  for (int64_t i = 0; i < len; i++) {
    TsString *name = ts_int_to_str(i);
    memcpy(ts_array_push_slot(keys), &name, sizeof name);
  }
  return keys;
}

// The index a property key names, or -1 where it names none: `"0"` and
// `"17"` are indices, and `"01"`, `"-1"`, `"1.5"` and `""` are names like any
// other. Past what a double counts exactly nothing is an index either.
int64_t ts_index_key(TsString *key) {
  int64_t len = key ? key->len : 0;
  if (len <= 0 || len > 15) return -1;
  const char *text = tsi_cstr(key);
  if (text[0] == '0' && len > 1) return -1;
  int64_t index = 0;
  for (int64_t i = 0; i < len; i++) {
    if (text[i] < '0' || text[i] > '9') return -1;
    index = index * 10 + (text[i] - '0');
  }
  return index;
}

// Where `indexOf` and `includes` start for a `fromIndex`, and one past the
// last index `lastIndexOf` looks at for its own, which counts from the end
// where it is negative and may leave nothing to look at.
int64_t ts_array_search_from(double from, int64_t len) {
  return tsi_clamp_index(from, len);
}

int64_t ts_array_search_until(double from, int64_t len) {
  double t = isnan(from) ? 0 : trunc(from);
  if (t < 0) t += (double)len;
  if (t < 0) return 0;
  if (t >= (double)len) return len;
  return (int64_t)t + 1;
}

void *ts_array_pop_slot(TsArray *a);
void *ts_array_shift_slot(TsArray *a);
void *ts_array_unshift_slot(TsArray *a);
void *ts_array_insert_slot(TsArray *a, double at);

static inline TsArray *array_unwrap(TsArray *a) {
  while (a && ((uint32_t)a->kind & TS_ARRAY_VIEW)) {
    a = ((TsArrayView *)(void *)a)->backing;
  }
  return a;
}

TsArray *ts_array_view_new(TsArray *backing,
                           void *(*read_ptr)(TsArray *, int64_t),
                           void (*write_ptr)(TsArray *, int64_t, void *),
                           const TsElemOps *eops) {
  if (!backing) return NULL;
  TsArrayView *v = tsi_bump_k(sizeof(TsArrayView), TS_K_ARRAY_HDR);
  v->base.rc = 1;
  v->base.kind = (int32_t)(TS_OBJ_ARRAY | TS_ARRAY_VIEW);
  v->base.len = 0;
  v->base.cap = 0;
  v->base.elem_size = TS_PTR;
  v->base.data = tsi_no_payload;
  v->base.eops = eops;
  v->base.owner = NULL;
  v->backing = backing;
  v->read_ptr = read_ptr;
  v->write_ptr = write_ptr;
  ts_array_dup(backing);
  return &v->base;
}

int64_t ts_array_view_len(TsArray *a) {
  TsArray *raw = array_unwrap(a);
  return raw ? raw->len : 0;
}

void *ts_array_view_get(TsArray *a, int64_t index) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    return v->read_ptr(v->backing, index);
  }
  void *val = ts_load_ptr(a->data + index * a->elem_size);
  elem_dup_fast(a->eops, val);
  return val;
}

void ts_array_view_set(TsArray *a, int64_t index, void *val) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    v->write_ptr(v->backing, index, val);
    return;
  }
  if (index < 0) return;
  elem_dup_fast(a->eops, val);
  if (index >= a->len) {
    while (a->len < index) {
      void *z = ts_array_push_slot(a);
      memset(z, 0, (size_t)a->elem_size);
    }
    ts_store_ptr(ts_array_push_slot(a), val);
    return;
  }
  char *at = a->data + index * a->elem_size;
  if (a->eops && a->eops->drop) {
    void *old = ts_load_ptr(at);
    elem_drop_fast(a->eops, old);
  }
  ts_store_ptr(at, val);
}

void ts_array_view_push(TsArray *a, void *val) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    v->write_ptr(v->backing, -1, val);
    return;
  }
  elem_dup_fast(a->eops, val);
  ts_store_ptr(ts_array_push_slot(a), val);
}

void ts_array_view_unshift(TsArray *a, void *val) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    v->write_ptr(v->backing, -2, val);
    return;
  }
  elem_dup_fast(a->eops, val);
  ts_store_ptr(ts_array_unshift_slot(a), val);
}

void ts_array_view_insert(TsArray *a, double at, void *val) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    int64_t idx = tsi_clamp_index(at, ts_array_view_len(v->backing));
    v->write_ptr(v->backing, -3 - idx, val);
    return;
  }
  elem_dup_fast(a->eops, val);
  ts_store_ptr(ts_array_insert_slot(a, at), val);
}

void *ts_array_view_pop(TsArray *a) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    TsArray *raw = array_unwrap(v->backing);
    if (!raw || raw->len == 0) return NULL;
    void *res = v->read_ptr(v->backing, raw->len - 1);
    void *slot = ts_array_pop_slot(raw);
    if (raw->eops && raw->eops->drop) {
      void *old = ts_load_ptr(slot);
      elem_drop_fast(raw->eops, old);
    }
    return res;
  }
  return ts_load_ptr(ts_array_pop_slot(a));
}

void *ts_array_view_shift(TsArray *a) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    TsArray *raw = array_unwrap(v->backing);
    if (!raw || raw->len == 0) return NULL;
    void *res = v->read_ptr(v->backing, 0);
    void *slot = ts_array_shift_slot(raw);
    if (raw->eops && raw->eops->drop) {
      void *old = ts_load_ptr(slot);
      elem_drop_fast(raw->eops, old);
    }
    return res;
  }
  return ts_load_ptr(ts_array_shift_slot(a));
}

TsArray *ts_array_slice(TsArray *a, double from, double to, int32_t has_to) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    TsArray *sliced = ts_array_slice(v->backing, from, to, has_to);
    TsArray *wrapped = ts_array_view_new(sliced, v->read_ptr, v->write_ptr, a->eops);
    ts_array_drop(sliced);
    return wrapped;
  }
  int64_t f = tsi_clamp_index(from, a->len);
  int64_t t = has_to && !index_absent(to) ? tsi_clamp_index(to, a->len) : a->len;
  if (t < f) t = f;
  TsArray *r = ts_array_new(a->elem_size, t - f, a->eops);
  memcpy(r->data, a->data + f * a->elem_size, (size_t)((t - f) * a->elem_size));
  array_retain_all(r);
  return r;
}

// Whether an array was made for elements of the type `ops` counts, which is
// what a store through a base class's view of a subclass's array asks.
int32_t ts_array_made_for(const TsArray *a, const TsElemOps *ops) {
  return a && a->eops == ops;
}

// A store the array cannot hold: an instance of a base class into an array a
// subclass made, which every later read at the subclass's offsets would take
// apart. Node stores it; this compiler stops, naming both.
[[noreturn]] void ts_covariant_refuse(TsString *message) {
  trap(tsi_cstr(message));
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
  a = array_unwrap(a);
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
  // One a thread: a worker shifts its own arrays while the main thread
  // shifts its, and the slot handed back is read after this returns.
  static _Thread_local char held[16];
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

// `splice(start, count)`: the elements taken out, as an array.
//
// Nothing is retained and nothing released, which is what makes this a
// `memmove` rather than a walk: the reference each removed slot held moves to
// the array that is handed back, so the count of every element is unchanged and
// exactly one array holds it either side.
TsArray *ts_array_splice(TsArray *a, double start, double count,
                         int32_t has_count) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    TsArrayView *v = (TsArrayView *)(void *)a;
    TsArray *removed = ts_array_splice(v->backing, start, count, has_count);
    TsArray *wrapped = ts_array_view_new(removed, v->read_ptr, v->write_ptr, a->eops);
    ts_array_drop(removed);
    return wrapped;
  }
  int64_t es = a->elem_size;
  int64_t f = tsi_clamp_index(start, a->len);
  int64_t n = has_count ? (int64_t)trunc(count) : a->len - f;
  if (n < 0) n = 0;
  if (n > a->len - f) n = a->len - f;
  TsArray *r = ts_array_new(es, n, a->eops);
  memcpy(r->data, a->data + f * es, (size_t)(n * es));
  memmove(a->data + f * es, a->data + (f + n) * es,
          (size_t)((a->len - f - n) * es));
  a->len -= n;
  return r;
}

// `splice` as a statement, whose answer nobody reads: what it takes out is
// released where it lies rather than moved into an array built to be dropped.
// `types.splice(i, 0, t)` is how a sorted list takes an insert, and the empty
// array each one made was most of what checking a program allocated.
void ts_array_splice_drop(TsArray *a, double start, double count, int32_t has_count) {
  a = array_unwrap(a);
  int64_t es = a->elem_size;
  int64_t f = tsi_clamp_index(start, a->len);
  int64_t n = has_count ? (int64_t)trunc(count) : a->len - f;
  if (n < 0) n = 0;
  if (n > a->len - f) n = a->len - f;
  if (n == 0) return;
  array_drop_range(a->eops, a->data + f * es, es, n);
  memmove(a->data + f * es, a->data + (f + n) * es, (size_t)((a->len - f - n) * es));
  a->len -= n;
}

// One slot opened at `at`, for a value a `splice` inserts. The same shape as
// `ts_array_unshift_slot` at an index rather than at the front.
void *ts_array_insert_slot(TsArray *a, double at) {
  int64_t es = a->elem_size;
  int64_t i = tsi_clamp_index(at, a->len);
  ts_array_push_slot(a);  // grow by one
  memmove(a->data + (i + 1) * es, a->data + i * es,
          (size_t)((a->len - 1 - i) * es));
  return a->data + i * es;
}

// `copyWithin(target, start, end)`: a block of the payload over another.
//
// `memmove` is what the overlap needs; the counting is what it does not
// provide. Every element copied gains a reference and every one overwritten
// loses its own, and the retains happen first: a block copied over itself would
// otherwise release a value it is about to read.
void ts_array_copy_within(TsArray *a, double target, double start, double end,
                          int32_t has_end) {
  a = array_unwrap(a);
  int64_t es = a->elem_size;
  int64_t t = tsi_clamp_index(target, a->len);
  int64_t f = tsi_clamp_index(start, a->len);
  int64_t e = has_end ? tsi_clamp_index(end, a->len) : a->len;
  int64_t n = e - f;
  if (n > a->len - t) n = a->len - t;
  if (n <= 0) return;
  if (a->eops && a->eops->dup) {
    array_dup_range(a->eops, a->data + f * es, es, n);
    array_drop_range(a->eops, a->data + t * es, es, n);
  }
  memmove(a->data + t * es, a->data + f * es, (size_t)(n * es));
}

// The elements of the arrays an array holds, and of theirs, `depth` levels
// down.
//
// The element size changes with the level: every level above the last holds
// pointers to arrays, and only the innermost holds the values. So the recursion
// stops at zero and copies raw slots there, and the size and counting of the
// answer are the innermost array's, which the compiler passes because an empty
// receiver has no inner array to read them off.
static void flat_into(TsArray *out, TsArray *a, int64_t depth) {
  int64_t es = a->elem_size;
  for (int64_t i = 0; i < a->len; i++) {
    if (depth > 0) {
      TsArray *inner = (TsArray *)ts_load_ptr(a->data + i * es);
      if (inner) flat_into(out, inner, depth - 1);
      continue;
    }
    void *slot = ts_array_push_slot(out);
    memcpy(slot, a->data + i * es, (size_t)es);
    elem_dup_fast(out->eops, ts_load_ptr(slot));
  }
}

TsArray *ts_array_flat(TsArray *a, double depth, int64_t elem_size,
                       const TsElemOps *eops) {
  TsArray *out = ts_array_new(elem_size, 0, eops);
  flat_into(out, a, (int64_t)trunc(depth));
  return out;
}

// The index `with` writes at, counted from the end where it is negative.
//
// Node raises rather than clamping here, which is the whole difference between
// this and every other index in the surface: `[1, 2, 3].with(5, 9)` is a
// `RangeError` and not a no-op, and a program that catches one is relying on it.
int64_t ts_array_check_index(TsArray *a, double i) {
  double at = trunc(i);
  if (at < 0) at += (double)a->len;
  if (isnan(at) || at < 0 || at >= (double)a->len) {
    tsi_throw_named("RangeError", "Invalid index");
  }
  return (int64_t)at;
}

// What the comparator below reads, `qsort` taking no context: the sorting
// thread's own, or two workers sorting at once compare by each other's.
static _Thread_local int32_t sort_kind;
static _Thread_local TsClosureRef sort_cmp;

// `Array.prototype.sort` with no comparator compares the *string* forms of
// the elements. That surprises people with numbers ([1,10,2]), but matching
// it is the whole point.
// The string forms are built for the comparison and belong to nobody
// afterwards, so each one is released before the answer is returned. A sort of
static int cmp_via_str(TsString *a, TsString *b) {
  int r = ts_str_cmp(a, b);
  ts_str_drop(a);
  ts_str_drop(b);
  return r;
}

static _Thread_local int32_t sort_inner = -1;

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
      // A sort with no comparator orders by the string each element converts
      // to, and for an array that is its elements joined with commas. Without
      // this every pointer element compared equal, so `[["b"], ["a"]].sort()`
      // was a no-op: not a wrong order but no order at all.
      //
      // Answering zero is still right for the rest of what lands here. A plain
      // object, a map and a class instance all convert to the same `[object
      // ...]` whatever they hold, so every pair really is equal and the array
      // really does keep the order it had, which is what both engines do.
      if (sort_inner >= 0) {
        TsString *sep = ts_str_new_lit(",");
        TsString *a = ts_array_join(*(TsArray *const *)x, sep, sort_inner);
        TsString *b = ts_array_join(*(TsArray *const *)y, sep, sort_inner);
        ts_str_drop(sep);
        return cmp_via_str(a, b);
      }
      return 0;
  }
}

// An integer payload crosses the closure ABI as the doubles it takes, so a
// program whose arrays hold integers keeps them through a sort.
static int cmp_closure(const void *x, const void *y) {
  double r;
  if (sort_kind == K_F64) {
    double (*f)(void *, double, double, int64_t) = (double (*)(void *, double, double, int64_t))sort_cmp.code;
    r = f(sort_cmp.env, *(const double *)x, *(const double *)y, 2);
  } else if (sort_kind == K_I64) {
    double (*f)(void *, double, double, int64_t) = (double (*)(void *, double, double, int64_t))sort_cmp.code;
    r = f(sort_cmp.env, (double)*(const int64_t *)x, (double)*(const int64_t *)y, 2);
  } else {
    double (*f)(void *, void *, void *, int64_t) = (double (*)(void *, void *, void *, int64_t))sort_cmp.code;
    r = f(sort_cmp.env, *(void *const *)x, *(void *const *)y, 2);
  }
  return r < 0 ? -1 : (r > 0 ? 1 : 0);
}

// `sort` with a comparator the compiler wrote at the call, which is nearly
// every comparator: `(a, b) => a.score - b.score` is a lambda whose code the
// emitter names, so the call site hands the address of that code beside the
// closure it built for the environment. Through `qsort` the comparator was a
// call through a pointer inside a call through a pointer, at nine
// nanoseconds a comparison; here the sort is inlined into the call site,
// the comparator is then a call to a known function, and LLVM inlines that
// too. `code` is null where the comparator is a value rather than a lambda,
// and the closure's own code is called instead.
//
// A bottom-up merge over runs an insertion sort has already ordered, which
// is the stable sort the standard requires and what both engines do. An
// element is eight bytes for every kind but a boolean, whose one-byte
// payload takes the general sort above.
typedef double (*TsCmpF64)(void *, double, double, int64_t);
typedef double (*TsCmpPtr)(void *, void *, void *, int64_t);

static inline int sort_after(int32_t kind, void *env, void *code, uint64_t a, uint64_t b) {
  double r;
  if (kind == K_F64) {
    double x, y;
    memcpy(&x, &a, sizeof x);
    memcpy(&y, &b, sizeof y);
    r = ((TsCmpF64)code)(env, x, y, 2);
  } else if (kind == K_I64) {
    r = ((TsCmpF64)code)(env, (double)(int64_t)a, (double)(int64_t)b, 2);
  } else {
    r = ((TsCmpPtr)code)(env, (void *)(uintptr_t)a, (void *)(uintptr_t)b, 2);
  }
  // A comparator answering NaN or nothing orders the pair as equal.
  return r > 0;
}

enum { TS_SORT_RUN = 16, TS_SORT_FRAME = 256 };

__attribute__((always_inline)) void ts_array_sort_by(TsArray *a, void *closure, int32_t kind,
                                                     void *code) {
  int64_t n = a->len;
  if (n < 2) return;
  TsClosureRef *c = closure;
  void *env = c->env;
  if (!code) code = c->code;
  // The payload is the allocator's and so eight-byte aligned, which the cast
  // through `void` says without the warning a `char` pointer draws.
  //
  // Sorted as words whatever the element: a pointer element is four bytes
  // where a pointer is, so the payload is widened into the scratch first and
  // written back narrowed. On the target every element is eight bytes the
  // widening is the copy the merge already makes.
  int64_t esz = a->elem_size;
  void *payload = a->data;
  uint64_t frame[TS_SORT_FRAME];
  int64_t words = esz == 8 ? n : 2 * n;
  uint64_t *scratch = words <= TS_SORT_FRAME ? frame
                    : tsi_bump_k((size_t)words * sizeof(uint64_t), TS_K_MISC);
  uint64_t *v = payload;
  if (esz != 8) {
    v = scratch + n;
    for (int64_t i = 0; i < n; i++) {
      uint64_t w = 0;
      memcpy(&w, (const char *)payload + i * esz, (size_t)esz);
      v[i] = w;
    }
  }
  for (int64_t lo = 0; lo < n; lo += TS_SORT_RUN) {
    int64_t hi = lo + TS_SORT_RUN < n ? lo + TS_SORT_RUN : n;
    for (int64_t i = lo + 1; i < hi; i++) {
      uint64_t x = v[i];
      int64_t j = i;
      while (j > lo && sort_after(kind, env, code, v[j - 1], x)) {
        v[j] = v[j - 1];
        j--;
      }
      v[j] = x;
    }
  }
  uint64_t *src = v, *dst = scratch;
  for (int64_t width = TS_SORT_RUN; width < n; width *= 2) {
    for (int64_t lo = 0; lo < n; lo += 2 * width) {
      int64_t mid = lo + width < n ? lo + width : n;
      int64_t hi = lo + 2 * width < n ? lo + 2 * width : n;
      int64_t i = lo, j = mid, k = lo;
      while (i < mid && j < hi) {
        if (sort_after(kind, env, code, src[i], src[j])) dst[k++] = src[j++];
        else dst[k++] = src[i++];
      }
      while (i < mid) dst[k++] = src[i++];
      while (j < hi) dst[k++] = src[j++];
    }
    uint64_t *t = src;
    src = dst;
    dst = t;
  }
  if (esz != 8) {
    for (int64_t i = 0; i < n; i++) memcpy((char *)payload + i * esz, &src[i], (size_t)esz);
  } else if (src != v) {
    memcpy(v, src, (size_t)n * sizeof(uint64_t));
  }
  if (scratch != frame) tsi_bump_free(scratch, (size_t)words * sizeof(uint64_t));
}

// `inner` is the element kind of what the elements themselves hold, for an
// array of arrays, and -1 for everything else. The runtime cannot work it out:
// a payload is uniform bytes and the compiler is the only side that knows what
// they mean, which is what `kind` already exists to say one level up.
void ts_array_sort(TsArray *a, void *closure, int32_t kind, int32_t inner) {
  sort_kind = kind;
  sort_inner = inner;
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
  // `MAP_DEAD`, `MAP_LIVE` or `MAP_POISONED`.
  int8_t live;
  int8_t enumerable;
  // A dead entry of a string-keyed table still holding its key, which a
  // `for...in` walk open when it was deleted may yet look up: see
  // `map_bury`.
  int8_t kept;
} MapEntry;

// What an entry is. A poisoned one is a property a document had at a value
// its record's type does not hold: `bun.lock`'s `"name": "fl"` in a record of
// records. Node keeps it and throws, or never does, where it is used, so the
// entry keeps its place in the order and the document's value as an
// `unknown` cell, and is left out of the index. A probe that finds a slot has
// therefore proved the slot holds the declared type, and only a miss in a
// table that has one of these asks whether the name was poisoned.
enum { MAP_DEAD = 0, MAP_LIVE = 1, MAP_POISONED = 2 };

// A poisoned value reached where the compiler hands values over at the
// table's type, which it guards with `ts_map_whole` first: a walk that got
// here is a guard missing, and reading the cell as the type would be a wrong
// load.
[[noreturn]] __attribute__((cold)) static void map_poisoned_value(void) {
  fputs("ferrits: a record's value was read past the check that it holds its type\n", stderr);
  abort();
}

// A map keeps its keys and its values, so it holds a reference to each.
//
// A key is a number, a string, or an object compared by identity, which is
// what `Map<object, V>` and every `WeakMap` are. The first two the runtime
// knows how to hash and release by itself; the third is whatever the program
// put there, so `kops` names its counting operations the way `vops` names the
// value's and an array's `eops` names its elements'.
enum { TS_MAP_KEY_NUM = 0, TS_MAP_KEY_STR = 1, TS_MAP_KEY_OBJ = 2 };

// A table allocates nothing until its first entry, as Rust's `HashMap::new`
// and Swift's empty `Dictionary` do: its index is `map_no_index`, one slot
// that is always empty, so every probe misses through the same loop with no
// test in front of it.
//
// The inline room holds four entries and two inline symbol slots (264 bytes
// total for `TsMap`, fitting cleanly in the bump size classes): every 1-4 key
// object or dictionary stays in zero-hash linear mode (`index == map_no_index`)
// with zero `map_block` or side-table allocations and zero separate frees,
// while past four the entries start at eight and the index at eight and both
// double from there. Non-string maps and COW shape-views omit the inline
// storage entirely (`TS_MAP_VF_NO_INLINE`, 104 bytes). The probe is the same
// loop either way, so a table of a thousand keys pays nothing for the small ones.
#define TS_MAP_INLINE 4
#define TS_MAP_FIRST 8
#define TS_MAP_INLINE_SYMS 2
#define TS_MAP_VF_VIEW 1u
#define TS_MAP_VF_NO_INLINE 2u
#define TS_MAP_VF_GLOBAL 8u
// Sealed region table: every key is a persistent constant string and every
// value is a region/frame/constant member needing neither retain nor release.
#define TS_MAP_VF_CLOSED 16u
static uint32_t map_no_index[1];


typedef struct TsMap {
  int32_t rc;
  int32_t kind;
  uint8_t key_kind;
  // Number of live inline symbol-keyed entries (`0..TS_MAP_INLINE_SYMS`) while
  // `symbols == NULL`. Always 0 once spilled into `symbols`.
  uint8_t inline_sym_len;
  uint16_t view_flags;
  // Bit zero is the null prototype. The rest cache an ordered slot count:
  // appending invalidates by changing `used`, without work on that path.
  // Compaction and clear must invalidate before reusing a previous slot count.
  uint32_t flags;
  // Thirty-two bits each, as the index slots are: a compiled checker holds
  // hundreds of thousands of small tables, and these were sixteen bytes of
  // each one's header more than any table needs.
  int32_t len;       // live entries
  int32_t used;      // entries array occupancy, including tombstones
  int32_t cap;
  int32_t index_cap;
  int32_t iterators;
  // How many entries are poisoned, which is what a miss asks first.
  int32_t poisoned;
  MapEntry *entries;
  // Open-addressed: entry index + 1, or 0 for empty. Thirty-two bits, which
  // is four billion entries where node stops a `Map` at sixteen million, and
  // half of what a small table spent on its index.
  uint32_t *index;
  const TsElemOps *kops;
  const TsElemOps *vops;
  TsPropertyGet property_get;
  union {
    void *(*query)(void *, void *, void *, int64_t);
    const TsMapViewOps *view_ops;
  };
  // Lazily allocated side table for symbol-keyed properties on records once
  // more than `TS_MAP_INLINE_SYMS` distinct symbol keys are stored, keyed by
  // `TsSymbol *` pointer identity (`TS_MAP_KEY_OBJ` with `ts_elem_symbol`).
  // NULL for string-only and 1-2 symbol dicts/maps so they pay zero extra
  // allocations and symbol keys never appear in `Object.keys` or `for...in`.
  struct TsMap *symbols;
  // Dynamic prototype chain link for objects created via `new fn()` /
  // `Object.create(proto)` / `Object.setPrototypeOf(obj, proto)`, stored as an
  // owned tagged `unknown` value (`NULL` means default `%Object.prototype%` or
  // null-proto when bit 0 of `flags` is set).
  // When `TS_MAP_VF_VIEW` is set in `view_flags`, holds the owned tagged
  // `unknown` (`TSI_UNK_DESC`) source object that this view wraps instead.
  void *proto;
  void *inline_sym_k[TS_MAP_INLINE_SYMS];
  uint64_t inline_sym_v[TS_MAP_INLINE_SYMS];
  MapEntry inline_entries[TS_MAP_INLINE];
} TsMap;

static inline size_t map_alloc_size(const TsMap *m) {
  return (m->view_flags & TS_MAP_VF_NO_INLINE) ? offsetof(TsMap, inline_sym_k) : sizeof(TsMap);
}

static inline int map_has_inline(const TsMap *m) {
  return !(m->view_flags & TS_MAP_VF_NO_INLINE);
}

static inline int map_entries_inline(const TsMap *m) {
  return !(m->view_flags & TS_MAP_VF_NO_INLINE) && m->entries == m->inline_entries;
}

_Thread_local void *tsi_last_prop_rest_map = NULL;

void tsi_map_mark_proto_cached(void *p) {
  if (!p) return;
  TsMap *m = (TsMap *)p;
  if (!(m->view_flags & TS_MAP_VF_PROTO_CACHED)) {
    m->view_flags |= (uint16_t)TS_MAP_VF_PROTO_CACHED;
  }
}

static inline void map_note_proto_mutated(const TsMap *m) {
  if (__builtin_expect((m->view_flags & TS_MAP_VF_PROTO_CACHED) != 0, 0)) {
    tsi_fn_proto_bump_epoch();
  }
}

static __attribute__((noinline, cold)) void map_materialize_view(TsMap *m) {
  void *src = m->proto;
  const TsMapViewOps *ops = m->view_ops;
  m->view_flags &= (uint16_t)~TS_MAP_VF_VIEW;
  m->proto = NULL;
  m->view_ops = NULL;
  if (ops && ops->materialize) ops->materialize(m, src);
  if (src && tsi_unknown_ops && tsi_unknown_ops->drop)
    elem_drop_unknown_fast(src, tsi_unknown_ops->drop);
}

static inline void map_ensure_materialized(TsMap *m) {
  if (__builtin_expect(m && (m->view_flags & TS_MAP_VF_VIEW), 0))
    map_materialize_view(m);
}

static void map_forget_order(TsMap *m) {
  uint32_t flags = __atomic_load_n(&m->flags, __ATOMIC_RELAXED);
  __atomic_store_n(&m->flags, flags & 1u, __ATOMIC_RELAXED);
}

// The operations an entry's value is held under: the table's, or a cell's
// for a poisoned one.
static inline const TsElemOps *entry_vops(const TsMap *m, const MapEntry *e) {
  return e->live == MAP_POISONED ? tsi_unknown_ops : m->vops;
}

static void map_release_entry(TsMap *m, MapEntry *e) {
  if (m->key_kind == TS_MAP_KEY_STR) map_str_drop_fast(e->ks);
  else if (m->key_kind == TS_MAP_KEY_OBJ && m->kops && m->kops->drop) {
    if (elem_needs_rc(m->kops, e->ks)) m->kops->drop(e->ks);
  }
  const TsElemOps *vops = entry_vops(m, e);
  if (vops && vops->drop) {
    void *v = ts_load_ptr((const char *)&e->val);
    if (elem_needs_rc(vops, v)) vops->drop(v);
  }
}

static inline void map_value_drop(const TsElemOps *vops, uint64_t bits) {
  if (vops && vops->drop) {
    void *v;
    memcpy(&v, &bits, sizeof v);
    if (vops->any == TSI_ANY_UNKNOWN) elem_drop_unknown_fast(v, vops->drop);
    else if (elem_needs_rc(vops, v)) vops->drop(v);
  }
}

static void map_release_inline_syms(TsMap *m) {
  const uint8_t n = m->inline_sym_len;
  const TsElemOps *vops = m->vops;
  m->inline_sym_len = 0;
  for (uint8_t i = 0; i < n; i++) {
    void *k = m->inline_sym_k[i];
    if (elem_needs_rc(&ts_elem_symbol, k)) ts_elem_symbol.drop(k);
    map_value_drop(vops, m->inline_sym_v[i]);
  }
}

// An entry being deleted. `for...in` visits each key the object had when the
// loop began that it still has at its turn, which a key deleted and then set
// again does, under its new entry. So while a walk is open a string-keyed
// table keeps a deleted entry's key, for the walk to look up when it reaches
// that position; the key goes once the entry does, at the compaction no walk
// may be open for, or with the table. Strings are never traced, which is why
// only those are kept.
static void map_bury(TsMap *m, MapEntry *e) {
  if (m->iterators && m->key_kind == TS_MAP_KEY_STR) {
    const TsElemOps *vops = entry_vops(m, e);
    if (vops && vops->drop) {
      void *v = ts_load_ptr((const char *)&e->val);
      if (elem_needs_rc(vops, v)) vops->drop(v);
    }
    e->kept = 1;
    return;
  }
  map_release_entry(m, e);
}

static void map_drop_kept(MapEntry *e) {
  if (!e->kept) return;
  map_str_drop_fast(e->ks);
  e->kept = 0;
}

// The hash a table looks a string up by.
//
// Multiply-fold over eight bytes at a time, which is what wyhash and the
// family after it do, rather than one byte at a time. A property name is four
// to eight bytes and the whole of its hash is two loads and two multiplies; the
// byte loop it replaced was five instructions per byte, and a record's lookup
// cost grew with the length of its keys where an engine's does not.
//
// `crates/ferrits/src/emit.rs::fnv1a` computes the same answer for a literal at compile time,
// so a change here is a change there, and `runtime/tests/hash.c` holds the two
// against the same vectors.
//
// Zero is what "not known" means in a string's cached hash, so it is never
// answered.
static inline uint64_t rd8(const char *p) {
  uint64_t v;
  memcpy(&v, p, 8);
  return tsi_le64(v);
}

static inline uint64_t rd4(const char *p) {
  uint32_t v;
  memcpy(&v, p, 4);
  return tsi_le32(v);
}

// One 64x64 multiply folded to 64 bits, which is the whole of the mixing.
static inline uint64_t mumfold(uint64_t a, uint64_t b) {
  unsigned __int128 r = (unsigned __int128)a * b;
  return (uint64_t)r ^ (uint64_t)(r >> 64);
}

// What `runtime/tests/hash_test.c` calls, and what the JSON reader calls to
// fill a name's cached hash while its bytes are still in cache: a table that
// hashes a key it was handed is doing the work twice.
uint32_t tsi_hash_bytes_for_test(const char *p, int64_t n) { return tsi_hash_bytes(p, n); }

uint32_t tsi_hash_bytes(const char *p, int64_t n) {
  const uint64_t s0 = 0xa0761d6478bd642full, s1 = 0xe7037ed1a0b428dbull,
                 s2 = 0x8ebc6af09c88c6e3ull;
  uint64_t len = (uint64_t)n;
  uint64_t a, b;
  if (n >= 8) {
    // The first eight bytes and the last eight, which overlap for anything
    // under sixteen and cover it all with two loads.
    a = rd8(p);
    b = rd8(p + n - 8);
    if (n > 16) {
      uint64_t seed = s0;
      const char *q = p;
      int64_t left = n;
      while (left > 16) {
        seed = mumfold(rd8(q) ^ s1, rd8(q + 8) ^ seed);
        q += 16;
        left -= 16;
      }
      a ^= seed;
    }
  } else if (n >= 4) {
    a = rd4(p);
    b = rd4(p + n - 4);
  } else if (n > 0) {
    a = ((uint64_t)(unsigned char)p[0] << 16) | ((uint64_t)(unsigned char)p[n >> 1] << 8)
        | (uint64_t)(unsigned char)p[n - 1];
    b = 0;
  } else {
    a = 0;
    b = 0;
  }
  uint64_t h = mumfold(a ^ s1, b ^ (s2 + len));
  h = mumfold(h ^ s0, len);
  uint32_t out = (uint32_t)(h ^ (h >> 32));
  return out ? out : 1;
}

// A string's hash, cached in the string itself.
//
// Once per string rather than once per lookup. A literal arrives with the
// answer already in it and is never written to, which matters: it is in
// read-only memory. The fill is out of line so that a lookup by a string is
// a load and a test at the call site, which is what lets the typed probe
// below inline.
__attribute__((noinline, cold)) static uint32_t str_hash_fill(TsString *ks) {
  uint32_t h = tsi_hash_bytes(ts_str_flatten(ks), ks->len);
  // Relaxed and atomic: a key read by several threads has its hash filled in
  // by whichever asks first, and every one of them writes the same word.
  __atomic_store_n(&ks->hash, (int32_t)h, __ATOMIC_RELAXED);
  return h;
}

static inline uint32_t str_hash(TsString *ks) {
  const int32_t cached = __atomic_load_n(&ks->hash, __ATOMIC_RELAXED);
  if (cached) {
#ifdef TS_RC_CHECK
    // A cached hash that is not the hash of these bytes puts the key in the
    // wrong bucket and the table simply loses it: a wrong answer, not a
    // crash. Every way a string is built has to clear this field, and the
    // one that appends in place has to clear it again; this is what says so
    // rather than leaving it to be discovered.
    if ((uint32_t)cached != tsi_hash_bytes(ts_str_flatten(ks), ks->len)) {
      rc_fail("a string's cached hash is not the hash of its bytes", ks);
    }
#endif
    return (uint32_t)cached;
  }
  return str_hash_fill(ks);
}

// An object is its address: two of them are the same key when they are the
// same object, which is what the specification says and what makes a
// memoisation table keyed by one work at all.
static uint32_t addr_hash(const void *p) {
  uint64_t bits = (uint64_t)(uintptr_t)p;
  uint32_t h = (uint32_t)((bits >> 4) ^ (bits >> 32));
  return h ? h : 1;
}

// A number key's hash, over the value's canonical form.
//
// An integral value that an int64 holds is hashed as that integer, so a key
// the compiler carries as an `i64` hashes without a conversion and a `-0`
// hashes as `0`. Anything else, a fraction, an infinity or a NaN, is hashed
// as its bits, with every NaN read as the one quiet NaN. The two forms never
// meet: a key is integral or it is not.
//
// The mixing is one multiply, which for a table's index has to be read from
// the top of the product rather than the bottom: the low bits of `k * C`
// depend only on the low bits of `k`, so a key with none set below the
// thirty-second bit would land every key in one bucket. Folding the high
// half down first is what makes such a key spread, and the top half of the
// product is what the table indexes by. Measured against the multiply-fold
// over the bytes it replaced, a lookup keyed by a small integer went from
// twenty instructions of hashing to four.
static inline uint32_t hash_word(uint64_t w) {
  w ^= w >> 32;
  return (uint32_t)((w * UINT64_C(0x9E3779B97F4A7C15)) >> 32);
}

// Whether an int64 is the integer the double made from it is, which is every
// value in fifty-three bits and nothing past them.
static inline int fits_double(int64_t k) {
  return ((int64_t)((uint64_t)k << 11) >> 11) == k;
}

uint32_t tsi_hash_number(double kn) {
  if (kn >= -0x1p63 && kn < 0x1p63) {
    int64_t k = (int64_t)kn;
    if ((double)k == kn) return hash_word((uint64_t)k);
  }
  uint64_t bits;
  memcpy(&bits, &kn, sizeof bits);
  if (kn != kn) bits = UINT64_C(0x7ff8000000000000);
  return hash_word(bits);
}

// The same answer for a key the compiler holds as an `i64`. Past fifty-three
// bits the double the table compares against has rounded, and the hash has to
// be the hash of what the table holds. That case is out of line so the other
// stays four instructions: written as one expression, the optimiser merged
// the two into the double's range test and put a conversion and two compares
// on every integer key.
__attribute__((noinline, cold)) static uint32_t hash_rounded(int64_t k) {
  return tsi_hash_number((double)k);
}

static inline uint32_t hash_int(int64_t k) {
  if (__builtin_expect(!fits_double(k), 0)) return hash_rounded(k);
  return hash_word((uint64_t)k);
}

// A tagged key, hashed by what its slot holds rather than by where the
// widening put it.
//
// The two slots that allocate make a fresh cell every time a value crosses
// into a sum, so `m.set(5, v)` and `m.get(5)` are two addresses and the table
// loses the entry. `ts_sum_eq` is the other half of this and the two have to
// agree: two keys it calls equal have to land in the same bucket.
uint32_t tsi_sum_hash(void *p, int64_t slots) {
  uintptr_t w = (uintptr_t)p;
  if (!p) return 1;  // `undefined`, which is the null pointer
  void *x = (void *)(w & ~(uintptr_t)7);
  switch (TSI_SUM_KIND(slots, w & 7)) {
    case TSI_SUM_STR: return str_hash((TsString *)x);
    case TSI_SUM_NUM: return tsi_hash_number(tsi_num_get(p));
    case TSI_SUM_BIGINT: return tsi_bigint_hash((const TsBigInt *)x);
    case TSI_SUM_DESC: {
      int64_t id;
      void *held;
      tsi_desc_unpack(x, &id, &held);
      if (id == tsi_bigint_desc) return tsi_bigint_hash((const TsBigInt *)held);
      held = tsi_desc_identity(held, id);
      return addr_hash(held);
    }
    case TSI_SUM_FN: return addr_hash(ts_closure_identity(x));
    case TSI_SUM_IFACE: return addr_hash(ts_iface_identity(x));
    default: return addr_hash(x);
  }
}

// The table a sum-typed key is read with, or zero where the key is not one.
static int64_t map_sum(const TsMap *m) {
  return m->key_kind == TS_MAP_KEY_OBJ && m->kops ? m->kops->sum : 0;
}

static uint32_t map_hash(TsMap *m, double kn, TsString *ks) {
  if (m->key_kind == TS_MAP_KEY_STR) return str_hash(ks);
  if (m->key_kind == TS_MAP_KEY_OBJ) {
    // An optional number is a double with two NaNs spoken for, and it
    // travels in the number half of the pair: a pointer is where the
    // sixty-four bits do not fit on every target.
    if (m->kops && m->kops->any == TSI_ANY_OPT_NUM) {
      uint64_t bits;
      memcpy(&bits, &kn, sizeof bits);
      if (bits == TS_OPT_NUM_UNDEF || bits == TS_OPT_NUM_NULL) return (uint32_t)bits;
      return tsi_hash_number(kn);
    }
    if (m->kops && (m->kops == &ts_elem_closure || m->kops->drop == ts_closure_drop))
      return addr_hash(ts_closure_identity(ks));
    if (m->kops && (m->kops == &ts_elem_iface || m->kops->drop == ts_iface_drop))
      return addr_hash(ts_iface_identity(ks));
    // A `bigint` key is its value, as a number's is: `m.get(5n + 5n)` finds
    // what `m.set(10n, ...)` put there.
    if (m->kops == &ts_elem_bigint) return tsi_bigint_hash((const TsBigInt *)ks);
    int64_t slots = map_sum(m);
    return slots ? tsi_sum_hash(ks, slots) : addr_hash(ks);
  }
  return tsi_hash_number(kn);
}

static int map_eq(TsMap *m, MapEntry *e, double kn, TsString *ks) {
  if (m->key_kind == TS_MAP_KEY_STR) return ts_str_eq(e->ks, ks);
  if (m->key_kind == TS_MAP_KEY_OBJ) {
    if (m->kops && m->kops->any == TSI_ANY_OPT_NUM) {
      uint64_t a, b;
      memcpy(&a, &e->kn, sizeof a);
      memcpy(&b, &kn, sizeof b);
      if (a == b) return 1;
      if (a == TS_OPT_NUM_UNDEF || a == TS_OPT_NUM_NULL || b == TS_OPT_NUM_UNDEF || b == TS_OPT_NUM_NULL) return 0;
      return e->kn == kn || (isnan(e->kn) && isnan(kn));
    }
    if (m->kops && (m->kops == &ts_elem_closure || m->kops->drop == ts_closure_drop))
      return ts_closure_identity(e->ks) == ts_closure_identity(ks);
    if (m->kops && (m->kops == &ts_elem_iface || m->kops->drop == ts_iface_drop))
      return ts_iface_identity(e->ks) == ts_iface_identity(ks);
    if (m->kops == &ts_elem_bigint) return ts_bigint_cmp((TsBigInt *)e->ks, (TsBigInt *)ks) == 0;
    int64_t slots = map_sum(m);
    if (!slots) return e->ks == ks;
    // A key is looked up by `SameValueZero`, which differs from `===` in one
    // place: `NaN` is the same key as itself, where `NaN === NaN` is false.
    if (e->ks == ks) return 1;
    return ts_sum_eq(e->ks, ks, slots, slots, 1);
  }
  return e->kn == kn || (isnan(e->kn) && isnan(kn));
}

void tsi_map_persist(TsMap *m) {
  map_ensure_materialized(m);
  m->rc = TS_RC_PERSISTENT;
  m->kind = (int32_t)((uint32_t)m->kind & ~TS_TRACED);
  if (m->symbols) tsi_map_persist(m->symbols);
}

// Whether a `TS_OBJ_PLAIN` layout with `kind` can participate in a collectable
// cycle. Once any non-constructor function has had a dynamic property attached
// at runtime, fall back conservatively for numbered layouts.
static inline int plain_may_cycle(uint32_t kind) {
  return tsi_plain_may_cycle(kind);
}

// Whether a value `val` stored under `ops` can participate in a collectable
// cycle (now or after future mutation). Mutable containers (`TsMap`, traced
// `TsArray`) and `TS_TRACED` objects return 1; witnesses/boxes (`TS_OBJ_IFACE`,
// `TS_OBJ_DESC`) unwrap up to `depth < 4` to inspect their wrapped value;
// primitives, strings, immortal/persistent values, and acyclic `TS_OBJ_PLAIN`
// layouts return 0.
static inline int val_may_cycle_at(const TsElemOps *ops, void *val, int depth) {
  for (; depth < 4; depth++) {
    if (!ops || ops->child == TS_CHILD_NONE || !val || val == tsi_null) return 0;
    if (ops->any == TSI_ANY_UNKNOWN && tsi_unknown_ready()) {
#if TSI_NUM_INLINE
      if ((uintptr_t)val & TSI_NUM_MARK) return 0;
#endif
      const int slot = tsi_unknown_slot[(uintptr_t)val & 7];
      if (slot == TSI_UNK_STR || slot == TSI_UNK_NUM || slot == TSI_UNK_BOOL || slot == TSI_UNK_NULL)
        return 0;
      void *bare = (void *)((uintptr_t)val & ~(uintptr_t)7);
      if (!bare) return 0;
      if (slot == TSI_UNK_REC) {
        return tsi_rc_read(&((TsCounted *)bare)->rc) > 0;
      }
      if (slot == TSI_UNK_ARR) {
        const TsArray *a = (const TsArray *)bare;
        return tsi_rc_read(&a->rc) > 0
               && (((uint32_t)a->kind & (TS_TRACED | TS_ARRAY_VIEW)) != 0);
      }
      if (slot == TSI_UNK_DESC) {
        TsHeader *h = ts_header(bare);
        if (tsi_rc_read(&h->rc) <= 0) return 0;
        const uint32_t kind = (uint32_t)h->kind;
        const uint32_t tag = kind & TS_KIND_MASK;
        if (tag == TS_OBJ_PLAIN) {
          if (!(kind & TS_TRACED)) {
            const int32_t lid = TS_KIND_TAG(kind);
            if (lid >= 0 && lid < tsi_layout_to_desc_count && tsi_layout_to_desc[lid] == -2) {
              const TsClosureRef *cl = (const TsClosureRef *)bare;
              if (cl->properties == NULL && cl->edrop == ts_closure_drop && cl->identity != NULL) {
                ops = &ts_elem_closure;
                val = cl->env;
                continue;
              }
            }
          }
          return plain_may_cycle(kind);
        }
        if (tag == TS_OBJ_DESC) {
          int64_t id;
          void *held;
          memcpy(&id, bare, sizeof id);
          memcpy(&held, (const char *)bare + 8, sizeof held);
          ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
          val = held;
          continue;
        }
        if (tag == TS_OBJ_IFACE) {
          if (!(kind & TS_TRACED)) return 0;
          const TsIface *w = (const TsIface *)(const void *)bare;
          ops = (const TsElemOps *)w->vt[0];
          val = w->data;
          continue;
        }
        TsCounted *inner = tsi_child_of(val, ops->child);
        if (!inner || tsi_rc_read(&inner->rc) <= 0) return 0;
        const uint32_t ik = (uint32_t)inner->kind;
        const uint32_t itag = ik & TS_KIND_MASK;
        if (itag == TS_OBJ_IFACE) {
          if (!(ik & TS_TRACED)) return 0;
          const TsIface *w = (const TsIface *)(const void *)((const char *)inner + TS_HDR);
          ops = (const TsElemOps *)w->vt[0];
          val = w->data;
          continue;
        }
        if (ik & TS_TRACED) return 1;
        if (itag == TS_OBJ_MAP) return 1;
        if (itag == TS_OBJ_PLAIN) return plain_may_cycle(ik);
        return tsi_traceable(inner);
      }
      return 0;
    }
    TsCounted *c = tsi_child_of(val, ops->child);
    if (!c || tsi_rc_read(&c->rc) <= 0) return 0;
    const uint32_t kind = (uint32_t)c->kind;
    const uint32_t tag = kind & TS_KIND_MASK;
    if (tag == TS_OBJ_IFACE) {
      if (!(kind & TS_TRACED)) return 0;
      const TsIface *w = (const TsIface *)(const void *)((const char *)c + TS_HDR);
      ops = (const TsElemOps *)w->vt[0];
      val = w->data;
      continue;
    }
    if (tag == TS_OBJ_DESC) {
      const char *box = (const char *)c + TS_HDR;
      int64_t id;
      void *held;
      memcpy(&id, box, sizeof id);
      memcpy(&held, box + 8, sizeof held);
      ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      val = held;
      continue;
    }
    if (kind & TS_TRACED) return 1;
    if (tag == TS_OBJ_MAP) return 1;
    if (tag == TS_OBJ_PLAIN) {
      const int32_t lid = TS_KIND_TAG(kind);
      if (lid >= 0 && lid < tsi_layout_to_desc_count && tsi_layout_to_desc[lid] == -2) {
        const TsClosureRef *cl = (const TsClosureRef *)(const void *)((const char *)c + TS_HDR);
        if (cl->properties == NULL && cl->edrop == ts_closure_drop && cl->identity != NULL) {
          ops = &ts_elem_closure;
          val = cl->env;
          continue;
        }
      }
      return plain_may_cycle(kind);
    }
    return tsi_traceable(c);
  }
  return 1;
}

static inline int val_may_cycle(const TsElemOps *ops, void *val) {
  return val_may_cycle_at(ops, val, 0);
}

__attribute__((noinline)) static void map_mark_traced_slow(TsMap *m, const TsElemOps *ops, void *val) {
  if (val_may_cycle(ops, val)) m->kind = (int32_t)((uint32_t)m->kind | TS_TRACED);
}

static inline void map_mark_traced_val(TsMap *m, const TsElemOps *ops, void *val) {
  if (!ops || ops->child == TS_CHILD_NONE) return;
  if (__builtin_expect(((uint32_t)m->kind & TS_TRACED) != 0 || m->rc <= 0, 0)) return;
#if TSI_NUM_INLINE
  if ((intptr_t)val <= 0 || val == tsi_null) return;
#else
  if (!val || val == tsi_null) return;
#endif
  if (ops->any == TSI_ANY_UNKNOWN && tsi_unknown_ready()) {
    const int slot = tsi_unknown_slot[(uintptr_t)val & 7u];
    if (slot == TSI_UNK_STR || slot == TSI_UNK_NUM || slot == TSI_UNK_BOOL || slot == TSI_UNK_NULL)
      return;
  } else if ((ops->child & 3) == TS_CHILD_TAGGED) {
    if ((((uint32_t)ops->child >> (2u + 2u * (uint32_t)((uintptr_t)val & 7u))) & 3u) == TS_CHILD_NONE)
      return;
  }
  map_mark_traced_slow(m, ops, val);
}

static inline __attribute__((always_inline)) void map_mark_traced_word(TsMap *m, const TsElemOps *ops, uint64_t bits) {
  if (!ops || ops->child == TS_CHILD_NONE) return;
  if (((uint32_t)m->kind & TS_TRACED) != 0 || m->rc <= 0) return;
#if TSI_NUM_INLINE
  if ((int64_t)bits <= 0) return;
#else
  if (bits == 0) return;
#endif
  void *val = tsi_word_ptr(bits);
  if (!val || val == tsi_null) return;
  if (ops->any == TSI_ANY_UNKNOWN && tsi_unknown_ready()) {
    const int slot = tsi_unknown_slot[(uintptr_t)val & 7u];
    if (slot == TSI_UNK_STR || slot == TSI_UNK_NUM || slot == TSI_UNK_BOOL || slot == TSI_UNK_NULL)
      return;
  } else if ((ops->child & 3) == TS_CHILD_TAGGED) {
    if ((((uint32_t)ops->child >> (2u + 2u * (uint32_t)((uintptr_t)val & 7u))) & 3u) == TS_CHILD_NONE)
      return;
  }
  map_mark_traced_slow(m, ops, val);
}

void tsi_map_null_proto(TsMap *m) { __atomic_fetch_or(&m->flags, 1u, __ATOMIC_RELAXED); }
void ts_map_set_null_proto(TsMap *m) {
  if (!m) return;
  map_note_proto_mutated(m);
  map_ensure_materialized(m);
  if (m->proto) {
    if (tsi_unknown_ops && tsi_unknown_ops->drop) elem_drop_unknown_fast(m->proto, tsi_unknown_ops->drop);
    m->proto = NULL;
  }
  tsi_map_null_proto(m);
}
int32_t ts_map_is_null_proto(const TsMap *m) { return (int32_t)(__atomic_load_n(&m->flags, __ATOMIC_RELAXED) & 1u); }

// A table made to hold nothing, a record of `never`, taking the operations
// of what the place it first goes to holds. It is empty, nothing being a
// value of `never`, so no slot is read under the operations it had.
void ts_map_adopt_values(TsMap *m, const TsElemOps *vops) {
  if (m->vops == vops) return;
  map_ensure_materialized(m);
  if (m->len != 0 || m->inline_sym_len != 0 || (m->symbols && m->symbols->len != 0))
    trap("a record of nothing holds something");
  m->vops = vops;
  if (m->symbols) ts_map_adopt_values(m->symbols, vops);
}

// An empty untyped table (`new Map()` / `new Set()`, allocated as
// `TS_MAP_KEY_OBJ` with `unknown` element ops) adopting the key kind and
// element ops of the typed collection it is first narrowed into. Preserves
// pointer identity (`===`) and keeps `TS_MAP_VF_NO_INLINE` intact since
// compact headers have no `inline_entries` tail.
void ts_map_adopt_kind(TsMap *m, int32_t key_kind,
                       const TsElemOps *kops, const TsElemOps *vops) {
  if (!m) return;
  if (m->key_kind == (uint8_t)key_kind && m->kops == kops && m->vops == vops) return;
  if (m->view_flags & TS_MAP_VF_VIEW) return;
  if (m->len == 0 && m->used == 0 && m->inline_sym_len == 0
      && (!m->symbols || m->symbols->len == 0)
      && m->key_kind == TS_MAP_KEY_OBJ
      && (m->kops == tsi_unknown_ops || m->kops == NULL)
      && (m->vops == tsi_unknown_ops || m->vops == NULL)) {
    m->key_kind = (uint8_t)key_kind;
    m->kops = kops;
    m->vops = vops;
    m->query = NULL;
  }
}

TsMap *ts_map_new(int32_t key_kind, const TsElemOps *kops, const TsElemOps *vops) {
  // Only the index has to arrive zeroed, a zero there meaning an empty slot.
  // The entries are bounded by `used` and every field below is assigned, so
  // zeroing the whole block was hundreds of bytes of memset per table.
  // Non-string maps never use inline entries or inline symbols, so they take
  // the compact 104-byte header (`TS_MAP_VF_NO_INLINE`).
  const int compact = key_kind != TS_MAP_KEY_STR;
  TsMap *m = tsi_bump_k(compact ? offsetof(TsMap, inline_sym_k) : sizeof(TsMap), TS_K_MAP);
  m->len = 0;
  m->used = 0;
  m->rc = 1;
  m->kind = TS_OBJ_MAP;
  m->key_kind = (uint8_t)key_kind;
  m->inline_sym_len = 0;
  m->view_flags = compact ? TS_MAP_VF_NO_INLINE : 0;
  m->flags = 0;
  m->kops = kops;
  m->vops = vops;
  m->property_get = NULL;
  m->query = NULL;
  m->symbols = NULL;
  m->proto = NULL;
  m->poisoned = 0;
  m->iterators = 0;
  if (!compact) {
    m->cap = TS_MAP_INLINE;
    m->entries = m->inline_entries;
  } else {
    m->cap = 0;
    m->entries = NULL;
  }
  m->index_cap = 1;
  m->index = map_no_index;
  return m;
}

// A table's entry and index blocks: its region's where it is a member, which
// are never given back on their own, and the size classes' otherwise.
static void *map_block(TsMap *m, size_t n) {
  if ((uint32_t)m->kind & TS_IN_REGION) return tsi_region_raw(tsi_region_of(m), n);
  return tsi_bump_k(n, TS_K_MAP);
}

static void map_block_free(TsMap *m, void *p, size_t n) {
  if (!((uint32_t)m->kind & TS_IN_REGION)) tsi_bump_free(p, n);
}

// A table a region holds: what its entries hold. Its blocks and its header
// go with the region.
static void map_region_release(void *p) {
  TsMap *m = p;
  for (int64_t i = 0; i < m->used; i++) {
    if (m->entries[i].live) map_release_entry(m, &m->entries[i]);
    else map_drop_kept(&m->entries[i]);
  }
  if (m->inline_sym_len) map_release_inline_syms(m);
  if (m->symbols) {
    ts_map_drop(m->symbols);
    m->symbols = NULL;
  }
  if (m->proto) {
    if (tsi_unknown_ops && tsi_unknown_ops->drop) tsi_unknown_ops->drop(m->proto);
    m->proto = NULL;
  }
}

TsMap *ts_map_new_in(void *region, int32_t key_kind, const TsElemOps *kops, const TsElemOps *vops, int32_t closed) {
  const int compact = key_kind != TS_MAP_KEY_STR;
  const size_t sz = compact ? offsetof(TsMap, inline_sym_k) : sizeof(TsMap);
  TsMap *m = (TsMap *)tsi_region_raw(region, sz);
  m->len = 0;
  m->used = 0;
  m->rc = TS_RC_PERSISTENT;
  m->kind = (int32_t)(TS_OBJ_MAP | TS_IN_REGION);
  m->key_kind = (uint8_t)key_kind;
  m->inline_sym_len = 0;
  m->view_flags = (uint16_t)((compact ? TS_MAP_VF_NO_INLINE : 0u) | (closed ? TS_MAP_VF_CLOSED : 0u));
  m->flags = 0;
  m->kops = kops;
  m->vops = vops;
  m->property_get = NULL;
  m->query = NULL;
  m->symbols = NULL;
  m->proto = NULL;
  m->poisoned = 0;
  m->iterators = 0;
  if (!compact) {
    m->cap = TS_MAP_INLINE;
    m->entries = m->inline_entries;
  } else {
    m->cap = 0;
    m->entries = NULL;
  }
  m->index_cap = 1;
  m->index = map_no_index;
  int counted = (kops && kops->drop) || (vops && vops->drop) || key_kind == TS_MAP_KEY_STR;
  if (!closed && counted) ts_region_adopt(region, m, map_region_release);
  return m;
}

static void map_reindex(TsMap *m, int64_t new_cap) {
  if (m->index == map_no_index) {
    if (new_cap <= 1) return;
  } else if (new_cap == m->index_cap) {
    // The same size again, which is what a delete asks: the slots are
    // cleared in place rather than given back and asked for again.
    memset(m->index, 0, sizeof *m->index * (size_t)new_cap);
    goto refill;
  } else {
    map_block_free(m, m->index, sizeof *m->index * (size_t)m->index_cap);
  }
  m->index_cap = (int32_t)new_cap;
  m->index = map_block(m, sizeof *m->index * (size_t)new_cap);
  memset(m->index, 0, sizeof *m->index * (size_t)new_cap);
refill:;
  for (int64_t i = 0; i < m->used; i++) {
    if (m->entries[i].live != MAP_LIVE) continue;
    uint32_t h = m->entries[i].hash;
    if (!h && m->key_kind == TS_MAP_KEY_STR) {
      h = str_hash(m->entries[i].ks);
      m->entries[i].hash = h;
    }
    uint64_t slot = h & (uint64_t)(new_cap - 1);
    while (m->index[slot]) slot = (slot + 1) & (uint64_t)(new_cap - 1);
    m->index[slot] = (uint32_t)(i + 1);
  }
}

// Takes one slot out of the index, which is linear probing's backward shift:
// each entry after it in the run moves back into the gap unless its own home
// slot lies after the gap, so every probe still reaches what it is looking
// for. A delete used to rebuild the whole index, a walk over every entry for
// every delete, which made emptying a table quadratic.
static void map_unindex(TsMap *m, uint64_t gap) {
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  m->index[gap] = 0;
  for (uint64_t at = (gap + 1) & mask; m->index[at]; at = (at + 1) & mask) {
    const uint64_t home = m->entries[m->index[at] - 1].hash & mask;
    // Whether `home` lies cyclically in (gap, at], in which case the entry is
    // already as close to it as the run allows.
    const int stays = gap < at ? (home > gap && home <= at) : (home > gap || home <= at);
    if (stays) continue;
    m->index[gap] = m->index[at];
    m->index[at] = 0;
    gap = at;
  }
}

static void map_compact(TsMap *m) {
  map_forget_order(m);
  int64_t w = 0;
  for (int64_t i = 0; i < m->used; i++) {
    if (m->entries[i].live) m->entries[w++] = m->entries[i];
    else map_drop_kept(&m->entries[i]);
  }
  m->used = w;
}

// Two keys whose hashes agree, compared by their bytes. Out of line because
// what a probe by a string wants inline is the identity test in front of it,
// which is what `m.get(keys[i])` hits every time; a key spelled twice pays
// this call and the `memcmp` it makes either way.
__attribute__((noinline)) static int str_key_eq(TsString *a, TsString *b) {
  return a->len == b->len && tsi_bytes_eq(tsi_bytes(a), tsi_bytes(b), (size_t)a->len);
}

__attribute__((noinline, cold)) static MapEntry *map_find_str_linear_slow(TsMap *m, TsString *ks, uint32_t khash) {
  MapEntry *entries = m->entries;
  const int64_t used = m->used;
  for (int64_t i = 0; i < used; i++) {
    MapEntry *e = &entries[i];
    if (e->live != MAP_LIVE) continue;
    if (e->ks == ks) return e;
    if (khash && e->hash && e->hash != khash) continue;
    if (e->ks->len == ks->len && str_key_eq(e->ks, ks)) return e;
  }
  return NULL;
}

// Small string-keyed tables stay in linear-inline mode (`index == map_no_index`,
// `used <= TS_MAP_INLINE`) so tiny option objects and records never hash keys
// or zero an index table.
static inline __attribute__((always_inline)) MapEntry *map_find_str_linear(TsMap *m, TsString *ks) {
  MapEntry *entries = m->entries;
  const int64_t used = m->used;
  const uint32_t khash = (uint32_t)__atomic_load_n(&ks->hash, __ATOMIC_RELAXED);
  if (__builtin_expect(m->len != used || m->poisoned != 0, 0)) {
    return map_find_str_linear_slow(m, ks, khash);
  }
  for (int64_t i = 0; i < used; i++) {
    MapEntry *e = &entries[i];
    if (e->ks == ks) return e;
    if (khash && e->hash && e->hash != khash) continue;
    if (e->ks->len == ks->len && str_key_eq(e->ks, ks)) return e;
  }
  return NULL;
}

// The index never names a dead entry: a delete zeroes its slot and rebuilds
// the index, a clear zeroes the whole of it, and a rebuild skips what is not
// live. So a probe reads the entry's hash and its key and nothing else.
static MapEntry *map_find_hashed(TsMap *m, uint32_t h, double kn, TsString *ks) {
  if (m->key_kind == TS_MAP_KEY_STR && m->index == map_no_index) {
    return ks ? map_find_str_linear(m, ks) : NULL;
  }
  uint64_t mask = (uint64_t)(m->index_cap - 1);
  uint64_t slot = h & mask;
  while (m->index[slot]) {
    MapEntry *e = &m->entries[m->index[slot] - 1];
    if (e->hash == h && map_eq(m, e, kn, ks)) return e;
    slot = (slot + 1) & mask;
  }
  return NULL;
}

static MapEntry *map_find_entry(TsMap *m, double kn, TsString *ks) {
  if (m->key_kind == TS_MAP_KEY_STR && m->index == map_no_index) {
    return ks ? map_find_str_linear(m, ks) : NULL;
  }
  return map_find_hashed(m, map_hash(m, kn, ks), kn, ks);
}

_Noreturn void ts_unknown_cast(void);
static uint64_t *map_append(TsMap *m, uint32_t h, double kn, TsString *ks);

// The poisoned entry under a key, by a walk: only a miss in a table holding
// one asks, and a document holds few.
__attribute__((noinline, cold)) static MapEntry *map_find_poisoned(TsMap *m, double kn, TsString *ks) {
  for (int64_t i = 0; i < m->used; i++) {
    MapEntry *e = &m->entries[i];
    if (e->live == MAP_POISONED && map_eq(m, e, kn, ks)) return e;
  }
  return NULL;
}

uint64_t *ts_map_slot(TsMap *m, double kn, TsString *ks) {
  if (m->len == 0) {
    if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
      map_materialize_view(m);
      if (m->len == 0) return NULL;
    } else {
      return NULL;
    }
  }
  MapEntry *entry = map_find_entry(m, kn, ks);
  return entry ? &entry->val : NULL;
}

// The probes a table keyed by one kind takes, which the compiler calls where
// the key's type is known. Each is the loop above with the kind's own hash
// and comparison written in, small enough that the link-time pass puts it at
// the call site: `benchmarks/core/map_typed.ts` is one of these per turn, and
// through the general entry it was a call, a second call for the hash and two
// kind tests, at three times bun's time; inline it is under bun's.
//
// A number compares by value with one exception, `NaN` being the same key as
// itself, and `nan` says whether the probe is one so the test costs nothing
// where the key came in as an integer.
static inline MapEntry *map_find_num(TsMap *m, uint32_t h, double kn, int nan) {
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  const uint32_t *const index = m->index;
  MapEntry *const entries = m->entries;
  uint64_t slot = h & mask;
  uint32_t idx;
  while ((idx = index[slot]) != 0) {
    MapEntry *e = &entries[idx - 1];
    if (e->kn == kn || (nan && e->kn != e->kn)) return e;
    slot = (slot + 1) & mask;
  }
  return NULL;
}

// A table keyed by strings never holds `undefined`, a store of one being a
// read through null, so a probe by one finds nothing.
static inline MapEntry *map_find_str(TsMap *m, uint32_t h, TsString *ks) {
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  const uint32_t *const index = m->index;
  MapEntry *const entries = m->entries;
  uint64_t slot = h & mask;
  uint32_t idx;
  while ((idx = index[slot]) != 0) {
    MapEntry *e = &entries[idx - 1];
    if (__builtin_expect(e->ks == ks, 1)) return e;
    if (__builtin_expect(e->hash == h && str_key_eq(e->ks, ks), 0)) return e;
    slot = (slot + 1) & mask;
  }
  return NULL;
}

#ifdef TS_RC_CHECK
static void map_want_kind(TsMap *m, int32_t key_kind) {
  if (m->key_kind != key_kind)
    rc_fail("a typed map operation reached a table keyed by another kind", m);
}
#else
#define map_want_kind(m, key_kind) ((void)0)
#endif

uint64_t *ts_map_slot_int(TsMap *m, int64_t key) {
  map_want_kind(m, TS_MAP_KEY_NUM);
  MapEntry *entry = map_find_num(m, hash_int(key), (double)key, 0);
  return entry ? &entry->val : NULL;
}

uint64_t *ts_map_slot_f64(TsMap *m, double key) {
  map_want_kind(m, TS_MAP_KEY_NUM);
  MapEntry *entry = map_find_num(m, tsi_hash_number(key), key, key != key);
  return entry ? &entry->val : NULL;
}

// The global object read as a record. Its names are the program's surface,
// each made the first time it is asked for by the function the compiler wrote
// for this record's value type, and kept: a table of every global made up
// front would build values no program reads. Per thread, as a worker's
// globals are its own.
static _Thread_local struct {
  TsPropertyGet resolve;
  TsMap *map;
} global_records[8];
static _Thread_local int global_record_count;

TsMap *ts_global_record(TsPropertyGet resolve, const TsElemOps *vops) {
  for (int i = 0; i < global_record_count; i++) {
    if (global_records[i].resolve == resolve) return global_records[i].map;
  }
  if (global_record_count == (int)(sizeof global_records / sizeof global_records[0])) {
    trap("too many types of record read off the global object");
  }
  TsMap *m = ts_map_new(TS_MAP_KEY_STR, &ts_elem_str, vops);
  tsi_map_persist(m);
  m->view_flags |= (uint16_t)TS_MAP_VF_GLOBAL;
  m->property_get = resolve;
  global_records[global_record_count].resolve = resolve;
  global_records[global_record_count].map = m;
  global_record_count++;
  return m;
}

// A name the global record has not made yet, made now where the surface has
// one; a name it has not got stays absent.
static uint64_t *global_record_resolve(TsMap *m, TsString *key) {
  for (int i = 0; i < global_record_count; i++) {
    if (global_records[i].map != m) continue;
    void *value = m->property_get(m, key, 1);
    if (!value) return NULL;
    ts_map_set_str(m, key, (uint64_t)(uintptr_t)value);
    if (m->vops && m->vops->drop) m->vops->drop(value);
    MapEntry *entry = m->index == map_no_index ? map_find_str_linear(m, key)
                                               : map_find_str(m, str_hash(key), key);
    return entry ? &entry->val : NULL;
  }
  return NULL;
}

// A property the document had at a value the record's type does not hold.
// The cell is borrowed, as a store's value is; a key already there gives up
// its value for it.
void ts_map_poison_str(TsMap *m, TsString *key, void *cell) {
  map_note_proto_mutated(m);
  map_ensure_materialized(m);
  tsi_unknown_ops->dup(cell);
  map_mark_traced_val(m, tsi_unknown_ops, cell);
  uint32_t h = str_hash(key);
  MapEntry *e = m->index == map_no_index ? map_find_str_linear(m, key) : map_find_str(m, h, key);
  if (!e && m->poisoned) e = map_find_poisoned(m, 0, key);
  if (e) {
    const TsElemOps *vops = entry_vops(m, e);
    if (vops && vops->drop) vops->drop(ts_load_ptr((const char *)&e->val));
    if (e->live == MAP_LIVE) {
      e->live = MAP_POISONED;
      m->poisoned++;
      map_reindex(m, m->index_cap);
    }
  } else {
    map_append(m, h, 0, key);
    e = &m->entries[m->used - 1];
    e->live = MAP_POISONED;
    m->poisoned++;
    map_reindex(m, m->index_cap);
  }
  e->val = 0;
  ts_store_ptr((char *)&e->val, cell);
}

// The miss of a read at the record's type: nothing, unless the name was
// poisoned, which node would have answered with the document's value and this
// table cannot hold as the type it is read at.
void ts_map_missed_str(TsMap *m, TsString *key) {
  if (__builtin_expect(m->poisoned == 0, 1) || !key) return;
  if (map_find_poisoned(m, 0, key)) ts_unknown_cast();
}

// Before the values are handed over at the table's type, all of them at once.
void ts_map_whole(TsMap *m) {
  if (m && m->poisoned) ts_unknown_cast();
}

// `key in record`, which a poisoned name answers as node does.
int32_t ts_map_has_str(TsMap *m, TsString *key) {
  if (!key) return 0;
  if (m->len == 0 && m->poisoned == 0) {
    if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
      const TsMapViewOps *ops = m->view_ops;
      return (ops && ops->has_own_str && ops->has_own_str(m->proto, key)) ? 1 : 0;
    }
    return 0;
  }
  MapEntry *entry = m->index == map_no_index ? map_find_str_linear(m, key)
                                             : map_find_str(m, str_hash(key), key);
  if (entry) return 1;
  return m->poisoned && map_find_poisoned(m, 0, key);
}

__attribute__((noinline, cold)) static uint64_t *map_slot_str_miss(TsMap *m, TsString *key) {
  if (m->property_get && global_record_count) return global_record_resolve(m, key);
  return NULL;
}

__attribute__((noinline, cold)) static uint64_t *map_slot_str_slow(TsMap *m, TsString *key) {
  if (!key) return NULL;
  if (m->index == map_no_index) {
    if (__builtin_expect(m->len == 0, 0)) {
      if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
        map_materialize_view(m);
        if (m->len == 0) return NULL;
        MapEntry *entry = m->index == map_no_index ? map_find_str_linear(m, key)
                                                   : map_find_str(m, str_hash(key), key);
        return entry ? &entry->val : NULL;
      }
      if (__builtin_expect(m->property_get != NULL, 0)) return map_slot_str_miss(m, key);
      return NULL;
    }
    MapEntry *entry = map_find_str_linear(m, key);
    if (entry) return &entry->val;
    if (__builtin_expect(m->property_get != NULL, 0)) return map_slot_str_miss(m, key);
    return NULL;
  }
  MapEntry *entry = map_find_str(m, str_hash(key), key);
  if (entry) return &entry->val;
  if (__builtin_expect(m->property_get != NULL, 0)) return map_slot_str_miss(m, key);
  return NULL;
}

#ifndef TS_RC_CHECK
__attribute__((noinline)) static uint64_t *map_slot_str_inline(TsMap *m, TsString *key) {
  const int32_t used = m->used;
  if (used == 0) {
    if (__builtin_expect((m->view_flags & TS_MAP_VF_VIEW) != 0 || m->property_get != NULL, 0))
      return map_slot_str_slow(m, key);
    return NULL;
  }
  if (__builtin_expect(m->len == used && m->poisoned == 0, 1)) {
    MapEntry *const entries = m->entries;
    const int64_t klen = key->len;
    for (int32_t i = 0; i < used; i++) {
      MapEntry *const e = &entries[i];
      if (__builtin_expect(e->ks == key, 1)) return &e->val;
      if (__builtin_expect(e->ks->len == klen, 0)) {
        const uint32_t khash = (uint32_t)__atomic_load_n(&key->hash, __ATOMIC_RELAXED);
        if (!khash || !e->hash || e->hash == khash) return map_slot_str_slow(m, key);
      }
    }
    if (__builtin_expect(m->property_get != NULL, 0)) return map_slot_str_slow(m, key);
    return NULL;
  }
  return map_slot_str_slow(m, key);
}
#endif

uint64_t *ts_map_slot_str(TsMap *m, TsString *key) {
  map_want_kind(m, TS_MAP_KEY_STR);
#ifdef TS_RC_CHECK
  return map_slot_str_slow(m, key);
#else
  if (__builtin_expect(!key, 0)) return NULL;
  const uint32_t *const index = m->index;
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  MapEntry *const entries = m->entries;
  const int32_t cached = __atomic_load_n(&key->hash, __ATOMIC_RELAXED);
  if (__builtin_expect(index == map_no_index, 0)) return map_slot_str_inline(m, key);
  if (__builtin_expect(cached == 0, 0)) goto slow;
  const uint32_t h = (uint32_t)cached;
  uint64_t slot = h & mask;
  uint32_t idx;
  while ((idx = index[slot]) != 0) {
    MapEntry *const e = &entries[idx - 1];
    if (__builtin_expect(e->ks == key, 1)) return &e->val;
    if (__builtin_expect(e->hash == h, 0)) goto slow;
    slot = (slot + 1) & mask;
  }
  if (__builtin_expect(m->property_get != NULL, 0)) goto slow;
  return NULL;
slow:
  return map_slot_str_slow(m, key);
#endif
}

// A table keyed by a sum holds a number as a cell under the sum's tag for
// numbers, and a string as its pointer under the tag for strings. A probe by
// either compares what the slot holds, so the key the table would hold is
// never built: `m.get(5)` on a `Map<any, V>` used to allocate a cell for the
// probe and free it after, per lookup.
//
// The tag is found without a loop: the table is a nibble per tag, so the
// nibbles equal to the kind are the zero nibbles of the table xor the kind
// spread across every nibble, and the lowest zero nibble is a count of
// trailing zeros away. Tag zero is the absent values and is masked off.
static int sum_tag_of(int64_t slots, int kind) {
  uint32_t nibbles = (uint32_t)slots ^ (0x11111111u * (uint32_t)kind);
  uint32_t zero = ~nibbles & (nibbles - 0x11111111u) & 0x88888880u;
  return zero ? (int)(__builtin_ctz(zero) / 4) : -1;
}

// The number a sum-keyed entry holds is copied into `kn` when it is added,
// so a probe by a number compares the entry's own word rather than reading
// the cell the key points at, exactly as the number-keyed probe does.
static inline MapEntry *map_find_sum_num(TsMap *m, uint32_t h, double kn, int nan, uintptr_t tag) {
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  const uint32_t *const index = m->index;
  MapEntry *const entries = m->entries;
  uint64_t slot = h & mask;
  uint32_t idx;
  while ((idx = index[slot]) != 0) {
    MapEntry *e = &entries[idx - 1];
    if (((uintptr_t)e->ks & 7u) == tag && (e->kn == kn || (nan && e->kn != e->kn)))
      return e;
    slot = (slot + 1) & mask;
  }
  return NULL;
}

static inline MapEntry *map_find_sum_str(TsMap *m, uint32_t h, TsString *ks, uintptr_t tag) {
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  const uint32_t *const index = m->index;
  MapEntry *const entries = m->entries;
  uint64_t slot = h & mask;
  uint32_t idx;
  while ((idx = index[slot]) != 0) {
    MapEntry *e = &entries[idx - 1];
    uintptr_t w = (uintptr_t)e->ks;
    if ((w & 7u) == tag) {
      TsString *held = (TsString *)(w & ~(uintptr_t)7u);
      if (__builtin_expect(held == ks, 1)) return e;
      if (__builtin_expect(e->hash == h && str_key_eq(held, ks), 0)) return e;
    }
    slot = (slot + 1) & mask;
  }
  return NULL;
}

// The slot a number or a string has in a table of any key kind, for a lookup
// through a type that does not say which: a `Map<any, any>` an `instanceof`
// narrowed an `unknown` to. A table keyed by the other primitive holds no
// such key, one keyed by objects compares by identity and so holds none
// either, and one keyed by a sum is probed under the member's tag.
// Out of line: a lookup through a type that does not say the kind is nearly
// always on a table keyed by numbers, and this half carries the calls that
// would keep the optimiser from lifting the table's shape out of the loop
// around the other. And `pure`, because a call the optimiser has to assume
// writes memory keeps the table's kind and the map's own pointer in the
// loop too; this reads the table and answers a pointer into it.
__attribute__((noinline, pure)) static uint64_t *map_slot_sum_num(TsMap *m, uint32_t h, double kn, int nan) {
  if (m->key_kind == TS_MAP_KEY_STR || !m->kops) return NULL;
  if (m->kops->any == TSI_ANY_OPT_NUM) {
    MapEntry *e = map_find_entry(m, kn, NULL);
    return e ? &e->val : NULL;
  }
  int tag = sum_tag_of(m->kops->sum, TSI_SUM_NUM);
  if (tag < 0) return NULL;
  MapEntry *e = map_find_sum_num(m, h, kn, nan, (uintptr_t)tag);
  return e ? &e->val : NULL;
}

// The same probes for a table the compiler knows is keyed by a sum, under
// the tag that sum holds the member's kind at: `Map<any, V>` and
// `Map<string | number, V>` are built with the sum's own operations and
// nothing narrower ever stands in for one, so the tag is a constant at the
// call and neither the kind nor the table is asked.
uint64_t *ts_map_slot_sum_int(TsMap *m, int64_t key, int64_t tag) {
  map_want_kind(m, TS_MAP_KEY_OBJ);
  MapEntry *e = map_find_sum_num(m, hash_int(key), (double)key, 0, (uintptr_t)tag);
  return e ? &e->val : NULL;
}

uint64_t *ts_map_slot_sum_f64(TsMap *m, double key, int64_t tag) {
  map_want_kind(m, TS_MAP_KEY_OBJ);
  MapEntry *e = map_find_sum_num(m, tsi_hash_number(key), key, key != key, (uintptr_t)tag);
  return e ? &e->val : NULL;
}

uint64_t *ts_map_slot_sum_str(TsMap *m, TsString *key, int64_t tag) {
  map_want_kind(m, TS_MAP_KEY_OBJ);
  if (!key) return NULL;
  MapEntry *e = map_find_sum_str(m, str_hash(key), key, (uintptr_t)tag);
  return e ? &e->val : NULL;
}

uint64_t *ts_map_slot_any_f64(TsMap *m, double key) {
  const uint8_t kk = m->key_kind;
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  const uint32_t *const index = m->index;
  MapEntry *const entries = m->entries;
  if (__builtin_expect(kk == TS_MAP_KEY_NUM, 1)) {
    const uint32_t h = tsi_hash_number(key);
    const int nan = key != key;
    uint64_t slot = h & mask;
    uint32_t idx;
    while ((idx = index[slot]) != 0) {
      MapEntry *e = &entries[idx - 1];
      if (e->kn == key || (nan && e->kn != e->kn)) return &e->val;
      slot = (slot + 1) & mask;
    }
    return NULL;
  }
  if (m->len == 0) return NULL;
  return map_slot_sum_num(m, tsi_hash_number(key), key, key != key);
}

uint64_t *ts_map_slot_any_int(TsMap *m, int64_t key) {
  const uint8_t kk = m->key_kind;
  const uint64_t mask = (uint64_t)(m->index_cap - 1);
  const uint32_t *const index = m->index;
  MapEntry *const entries = m->entries;
  if (__builtin_expect(kk == TS_MAP_KEY_NUM, 1)) {
    const uint32_t h = hash_int(key);
    const double kn = (double)key;
    uint64_t slot = h & mask;
    uint32_t idx;
    while ((idx = index[slot]) != 0) {
      MapEntry *e = &entries[idx - 1];
      if (e->kn == kn) return &e->val;
      slot = (slot + 1) & mask;
    }
    return NULL;
  }
  if (m->len == 0) return NULL;
  return map_slot_sum_num(m, hash_int(key), (double)key, 0);
}

uint64_t *ts_map_slot_any_str(TsMap *m, TsString *key) {
  if (m->key_kind == TS_MAP_KEY_STR) return ts_map_slot_str(m, key);
  if (m->len == 0 || m->key_kind == TS_MAP_KEY_NUM || !m->kops || !key) return NULL;
  if (m->kops->any == TSI_ANY_OPT_NUM) return NULL;
  int tag = sum_tag_of(m->kops->sum, TSI_SUM_STR);
  if (tag < 0) return NULL;
  MapEntry *e = map_find_sum_str(m, str_hash(key), key, (uintptr_t)tag);
  return e ? &e->val : NULL;
}

// What a slot holds, read as `number | undefined` under whatever the table's
// values are, or `TS_MAP_NOT_A_NUMBER` where the slot holds something that is
// not a number and not an absence, which is what a narrowing throws on. The
// answer is a third spare NaN beside the two an optional number uses, for the
// same reason those are: a program's arithmetic never makes one.
//
// A table's number values are always a double's bits, whichever of the two
// number tables its values were declared with, because every store converts
// first; an array's payload is not, which is why `ts_array_unknown_next`
// reads the two apart and this does not.
//
// The two number tables are asked first and as a pair, because a table read
// through `unknown` is nearly always one of them, and a compare is what a
// loop can carry where a switch is a jump through a table.
__attribute__((noinline, pure)) static uint64_t map_slot_read_number_slow(const TsElemOps *ops, uint64_t bits) {
  int32_t any = ops ? ops->any : TSI_ANY_NONE;
  if (any == TSI_ANY_OPT_NUM) return bits;
  if (any == TSI_ANY_UNKNOWN) {
    uintptr_t w = (uintptr_t)bits;
    if (!w) return TS_OPT_NUM_UNDEF;
    if ((const void *)w == tsi_null) return TS_OPT_NUM_NULL;
    if (TSI_SUM_KIND(ops->sum, w & 7) != TSI_SUM_NUM) return TS_MAP_NOT_A_NUMBER;
    const double number = tsi_num_get((const void *)w);
    uint64_t held;
    memcpy(&held, &number, sizeof held);
    return held;
  }
  if (any == TSI_ANY_BOOL) return TS_MAP_NOT_A_NUMBER;
  // A pointer, whose absences are the null pointer and the null block.
  if (!bits) return TS_OPT_NUM_UNDEF;
  if ((const void *)(uintptr_t)bits == tsi_null) return TS_OPT_NUM_NULL;
  return TS_MAP_NOT_A_NUMBER;
}

uint64_t ts_map_slot_read_number(TsMap *m, const uint64_t *slot) {
  const uint64_t bits = *slot;
  const TsElemOps *ops = m->vops;
  if (__builtin_expect(ops != NULL && (ops->any == TSI_ANY_F64 || ops->any == TSI_ANY_INT), 1))
    return bits;
  return map_slot_read_number_slow(ops, bits);
}

// The same question for `string | undefined`, in two halves: whether the slot
// holds one or an absence, and the string, with a reference of its own the
// way a helper's answer always has one.
int32_t ts_map_slot_holds_string(TsMap *m, const uint64_t *slot) {
  uint64_t bits = *slot;
  uintptr_t w = (uintptr_t)bits;
  const TsElemOps *ops = m->vops;
  switch (ops ? ops->any : TSI_ANY_NONE) {
    case TSI_ANY_STR: return 1;
    case TSI_ANY_UNKNOWN:
      return !w || (const void *)w == tsi_null || TSI_SUM_KIND(ops->sum, w & 7) == TSI_SUM_STR;
    case TSI_ANY_OPT_NUM:
      return bits == TS_OPT_NUM_UNDEF || bits == TS_OPT_NUM_NULL;
    case TSI_ANY_F64:
    case TSI_ANY_INT:
    case TSI_ANY_BOOL:
      return 0;
    default:
      return !w || (const void *)w == tsi_null;
  }
}

TsString *ts_map_slot_read_string(TsMap *m, const uint64_t *slot) {
  uint64_t bits = *slot;
  uintptr_t w = (uintptr_t)bits;
  switch (m->vops ? m->vops->any : TSI_ANY_NONE) {
    case TSI_ANY_OPT_NUM:
      return bits == TS_OPT_NUM_NULL ? (TsString *)tsi_null : NULL;
    case TSI_ANY_UNKNOWN:
      if (w && (const void *)w != tsi_null) w &= ~(uintptr_t)7;
      break;
    default: break;
  }
  TsString *s = (TsString *)w;
  if (s && (const void *)s != tsi_null) ts_str_dup(s);
  return s;
}

// Whether a slot of this table can be read back as an `unknown` without the
// table's own query: every kind an `unknown` has a shape for. A class or a
// narrower sum has none, and the query the compiler wrote for the table's
// type is what converts those.
int32_t ts_map_values_boxable(TsMap *m) {
  const TsElemOps *ops = m->vops;
  switch (ops ? ops->any : TSI_ANY_NONE) {
    case TSI_ANY_UNKNOWN: case TSI_ANY_OPT_NUM: case TSI_ANY_F64: case TSI_ANY_INT:
    case TSI_ANY_BOOL: case TSI_ANY_STR: case TSI_ANY_ARR: case TSI_ANY_REC:
      return 1;
    default: return 0;
  }
}

// A slot's value as an `unknown`, for a lookup through a type that does not
// say what the values are; `ts_map_values_boxable` has said the table's can
// be. The answer belongs to the caller: a cell for a number, and a reference
// taken on anything counted.
uint64_t ts_map_slot_unknown(TsMap *m, const uint64_t *slot) {
  uint64_t bits = *slot;
  const TsElemOps *ops = m->vops;
  void *value = (void *)(uintptr_t)bits;
  int kind;
  switch (ops->any) {
    case TSI_ANY_UNKNOWN:
      if (ops->dup) elem_dup_unknown_fast(value, ops->dup);
      return bits;
    case TSI_ANY_OPT_NUM:
      if (bits == TS_OPT_NUM_UNDEF) return 0;
      if (bits == TS_OPT_NUM_NULL) return (uint64_t)(uintptr_t)tsi_null;
      [[fallthrough]];
    case TSI_ANY_F64:
    case TSI_ANY_INT: {
      double number;
      memcpy(&number, &bits, sizeof number);
      return (uint64_t)(uintptr_t)tsi_num_put(number, tsi_unknown_tag[TSI_UNK_NUM]);
    }
    // The singleton under its tag: bare, its low bits are `null`'s.
    case TSI_ANY_BOOL:
      return (uint64_t)(uintptr_t)tsi_unknown(bits ? tsi_unknown_true : tsi_unknown_false, TSI_UNK_BOOL);
    case TSI_ANY_STR: kind = TSI_UNK_STR; break;
    case TSI_ANY_ARR: kind = TSI_UNK_ARR; break;
    case TSI_ANY_REC: kind = TSI_UNK_REC; break;
    default: trap("a map's values have no unknown shape");
  }
  if (!value || value == tsi_null) return bits;
  if (ops->dup) ops->dup(value);
  return (uint64_t)(uintptr_t)tsi_unknown(value, kind);
}

// The entry keeps its original key, and the caller is about to overwrite the
// value through this slot, so the one already there is let go here.
static uint64_t *map_replace(TsMap *m, MapEntry *e) {
  map_note_proto_mutated(m);
  const TsElemOps *vops = m->vops;
  if (vops && vops->drop) {
    void *v = ts_load_ptr((const char *)&e->val);
    e->val = 0;
    if (vops->any == TSI_ANY_UNKNOWN) elem_drop_unknown_fast(v, vops->drop);
    else if (elem_needs_rc(vops, v)) vops->drop(v);
  }
  return &e->val;
}

// Room for one more entry. Out of line for the same reason `grow_to` is: a
// store whose common path is a compare and a bump inlines into the program
// only while the growth it carries does not count against it.
__attribute__((noinline, cold)) static void map_grow(TsMap *m) {
  if (m->used == m->cap) {
    const int64_t before = m->used;
    if (!m->iterators) map_compact(m);
    // The index holds positions rather than addresses, so moving the
    // entries to a bigger block leaves it right, and only a compaction that
    // dropped something moved a position. Indexing the same table again
    // whatever happened was a second pass over it on every growth, a fifth
    // of tsc-ts's time in tables.
    const int moved = m->used != before;
    if (m->cap == 0 || m->used * 2 > m->cap) {
      const int64_t was = m->cap;
      if (was == 0) {
        if (map_has_inline(m)) {
          m->cap = TS_MAP_INLINE;
          m->entries = m->inline_entries;
        } else {
          m->cap = TS_MAP_FIRST;
          m->entries = map_block(m, sizeof(MapEntry) * (size_t)m->cap);
        }
      } else if (map_entries_inline(m)) {
        m->cap = TS_MAP_FIRST;
        MapEntry *block = map_block(m, sizeof(MapEntry) * (size_t)m->cap);
        memcpy(block, m->inline_entries, sizeof(MapEntry) * (size_t)was);
        m->entries = block;
      } else if ((uint32_t)m->kind & TS_IN_REGION) {
        m->cap = was * 2;
        MapEntry *block = map_block(m, sizeof(MapEntry) * (size_t)m->cap);
        memcpy(block, m->entries, sizeof(MapEntry) * (size_t)was);
        m->entries = block;
      } else {
        m->cap = was * 2;
        // From the size classes, as an array's payload is: a table's first
        // entries are a few hundred bytes, which the C library's `realloc`
        // made the most expensive part of an insert.
        m->entries = tsi_bump_grow(m->entries, sizeof(MapEntry) * (size_t)was,
                                   sizeof(MapEntry) * (size_t)m->cap, TS_K_MAP);
      }
    }
    if (moved && (m->len + 1) * 2 <= m->index_cap) map_reindex(m, m->index_cap);
  }
  if ((m->len + 1) * 2 > m->index_cap) {
    int64_t next = m->index_cap < 8 ? 8 : (int64_t)m->index_cap * 2;
    while ((m->len + 1) * 2 > next) next *= 2;
    map_reindex(m, next);
  }
}

// A new entry under a hash already computed, taking the key's reference.
static uint64_t *map_append(TsMap *m, uint32_t h, double kn, TsString *ks) {
  map_note_proto_mutated(m);
  // Half full at most. Linear probing past that is long on a miss, a miss
  // walking to the next empty slot: at three quarters that is eight and a half
  // probes on average, and a cache in front of a computation is looked up
  // mostly to miss. tsc-ts spent 180 million instructions in that walk under
  // `getResolvedSymbol` alone.
  if (m->used == m->cap || (m->len + 1) * 2 > m->index_cap) map_grow(m);
  if (m->key_kind == TS_MAP_KEY_STR) map_str_dup_fast(ks);
  else if (m->key_kind == TS_MAP_KEY_OBJ && m->kops && m->kops->dup) {
    if (elem_needs_rc(m->kops, ks)) m->kops->dup(ks);
  }
  MapEntry *e = &m->entries[m->used];
  // `set` and `add` both normalise `-0` to `+0`, so the key a program reads
  // back is what node answers; the hash already treated them as one key.
  e->kn = kn == 0 ? 0 : kn;
  e->ks = ks;
  // A sum holding a number keeps the number beside the cell, for the probe
  // by a bare number to compare against.
  if (m->key_kind == TS_MAP_KEY_OBJ && ks && m->kops) {
    uintptr_t w = (uintptr_t)ks;
    if (m->kops->any != TSI_ANY_OPT_NUM && TSI_SUM_KIND(m->kops->sum, w & 7) == TSI_SUM_NUM)
      e->kn = tsi_num_get((const void *)w);
  }
  e->val = 0;
  e->hash = h;
  e->live = 1;
  e->enumerable = 1;
  e->kept = 0;
  uint64_t slot = h & (uint64_t)(m->index_cap - 1);
  while (m->index[slot]) slot = (slot + 1) & (uint64_t)(m->index_cap - 1);
  m->index[slot] = (uint32_t)(m->used + 1);
  m->used++;
  m->len++;
  return &e->val;
}

// A store under a key the table has poisoned takes the entry back where it
// stands, as an assignment to a property node already has keeps its place.
__attribute__((noinline, cold)) static uint64_t *map_revive(TsMap *m, MapEntry *e) {
  map_note_proto_mutated(m);
  tsi_unknown_ops->drop(ts_load_ptr((const char *)&e->val));
  e->val = 0;
  e->live = MAP_LIVE;
  m->poisoned--;
  map_reindex(m, m->index_cap);
  return &e->val;
}

// The slot a store under a key it did not find writes.
static inline uint64_t *map_add(TsMap *m, uint32_t h, double kn, TsString *ks) {
  if (__builtin_expect(m->poisoned != 0, 0)) {
    MapEntry *e = map_find_poisoned(m, kn, ks);
    if (e) return map_revive(m, e);
  }
  return map_append(m, h, kn, ks);
}

static inline uint64_t *map_insert_raw(TsMap *m, double kn, TsString *ks) {
  if (m->key_kind == TS_MAP_KEY_STR && m->index == map_no_index) {
    MapEntry *found = m->used ? map_find_str_linear(m, ks) : NULL;
    if (found) return map_replace(m, found);
    if (__builtin_expect(m->poisoned == 0 && map_has_inline(m) && m->used < TS_MAP_INLINE, 1)) {
      map_str_dup_fast(ks);
      MapEntry *e = &m->entries[m->used++];
      e->kn = 0;
      e->ks = ks;
      e->val = 0;
      e->hash = (uint32_t)__atomic_load_n(&ks->hash, __ATOMIC_RELAXED);
      e->live = MAP_LIVE;
      e->enumerable = 1;
      e->kept = 0;
      m->len++;
      return &e->val;
    }
    return map_add(m, str_hash(ks), 0, ks);
  }
  uint32_t h = map_hash(m, kn, ks);
  MapEntry *found = map_find_hashed(m, h, kn, ks);
  if (found) return map_replace(m, found);
  if (m->key_kind == TS_MAP_KEY_OBJ && m->kops && m->kops->child) {
    map_mark_traced_val(m, m->kops, ks);
  }
  return map_add(m, h, kn, ks);
}

uint64_t *ts_map_insert(TsMap *m, double kn, TsString *ks) {
  map_note_proto_mutated(m);
  map_ensure_materialized(m);
  uint64_t *slot = map_insert_raw(m, kn, ks);
  if (m->vops && m->vops->child && m->rc > 0) {
    m->kind = (int32_t)((uint32_t)m->kind | TS_TRACED);
  }
  return slot;
}

void tsi_map_set_enumerable(TsMap *m, TsString *key, int enumerable) {
  map_ensure_materialized(m);
  MapEntry *entry = map_find_entry(m, 0, key);
  if (entry) entry->enumerable = enumerable != 0;
}

// The value's reference is taken before the old one is let go, so
// `m.set(k, m.get(k))` hands the slot the reference it already held.
static inline __attribute__((always_inline)) void map_value_dup(TsMap *m, uint64_t bits) {
  const TsElemOps *vops = m->vops;
  if (vops && vops->dup) {
    void *value;
    memcpy(&value, &bits, sizeof value);
    if (vops->any == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(value, vops->dup);
    else if (elem_needs_rc(vops, value)) vops->dup(value);
  }
}

#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
__attribute__((noinline)) static void map_retain_trace_other(TsMap *m, const TsElemOps *vops, uint64_t bits) {
  if (vops->dup) {
    void *value;
    memcpy(&value, &bits, sizeof value);
    if (vops->any == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(value, vops->dup);
    else if (vops->any == TSI_ANY_STR) map_str_dup_fast((TsString *)value);
    else if (elem_needs_rc(vops, value)) vops->dup(value);
  }
  map_mark_traced_word(m, vops, bits);
}
#endif

// Fused value retain + cycle-traced check for string-keyed maps/records.
// On the common `m->vops == tsi_unknown_ops` path, decodes the unknown tag once
// via `tsi_unknown_slot`, skips RC and cycle checks in a single signed branch
// for `undefined` / inline numbers, skips `val_may_cycle` for strings/booleans/
// boxed numbers/non-traced arrays, and handles traced arrays and nested records
// using the `rc`/`kind` already loaded for the retain.
static inline __attribute__((always_inline)) void map_retain_and_trace_word(TsMap *m, uint64_t bits) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  map_value_dup(m, bits);
  map_mark_traced_word(m, m->vops, bits);
#else
  const TsElemOps *vops = m->vops;
  if (!vops) return;
  if (__builtin_expect(vops == tsi_unknown_ops, 1)) {
#if TSI_NUM_INLINE
    if ((int64_t)bits <= 0) return;
#else
    if (bits == 0) return;
#endif
    void *v = tsi_word_ptr(bits);
    const uint32_t tag = (uint32_t)((uintptr_t)v & 7u);
    if (__builtin_expect(tag != 0, 1)) {
      const unsigned char slot = tsi_unknown_slot[tag];
      if (slot == TSI_UNK_BOOL || slot == TSI_UNK_NULL) return;
      char *bare = (char *)((uintptr_t)v & ~(uintptr_t)7u);
      if (__builtin_expect(bare != NULL, 1)) {
        int32_t *rcp = (slot == TSI_UNK_DESC || slot == TSI_UNK_NUM)
            ? (int32_t *)(void *)(bare - TS_HDR)
            : (int32_t *)(void *)bare;
        int32_t rc = tsi_rc_read(rcp);
        if (rc == TS_RC_PERSISTENT) return;
        if (__builtin_expect(rc > 0, 1)) {
          *rcp = rc + 1;
          if (slot > TSI_UNK_NULL && slot != TSI_UNK_STR && slot != TSI_UNK_NUM
              && !((uint32_t)m->kind & TS_TRACED) && m->rc > 0) {
            if (slot == TSI_UNK_ARR) {
              if (((uint32_t)((TsArray *)(void *)bare)->kind & (TS_TRACED | TS_ARRAY_VIEW)) != 0)
                m->kind = (int32_t)((uint32_t)m->kind | TS_TRACED);
            } else if (slot == TSI_UNK_REC) {
              m->kind = (int32_t)((uint32_t)m->kind | TS_TRACED);
            } else {
              map_mark_traced_slow(m, vops, v);
            }
          }
          return;
        }
        vops->dup(v);
        return;
      }
    } else if (v == tsi_null) {
      return;
    }
    map_retain_trace_other(m, vops, bits);
    return;
  }
  if (!vops->dup && vops->child == TS_CHILD_NONE) return;
  map_retain_trace_other(m, vops, bits);
#endif
}

static inline __attribute__((always_inline)) void map_str_dup_nonnull(TsString *s) {
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  ts_str_dup(s);
#else
  int32_t rc = tsi_rc_read(&s->rc);
  if (rc == TS_RC_PERSISTENT) return;
  if (__builtin_expect(rc > 0, 1)) {
    s->rc = rc + 1;
    return;
  }
  ts_str_dup(s);
#endif
}

void ts_map_set_value(TsMap *m, double kn, TsString *ks, uint64_t bits) {
  map_note_proto_mutated(m);
  map_ensure_materialized(m);
  map_value_dup(m, bits);
  map_mark_traced_word(m, m->vops, bits);
  uint64_t *slot = map_insert_raw(m, kn, ks);
  *slot = bits;
}

void ts_map_set_int(TsMap *m, int64_t key, uint64_t bits) {
  map_note_proto_mutated(m);
  map_want_kind(m, TS_MAP_KEY_NUM);
  map_value_dup(m, bits);
  map_mark_traced_word(m, m->vops, bits);
  uint32_t h = hash_int(key);
  double kn = (double)key;
  MapEntry *found = map_find_num(m, h, kn, 0);
  uint64_t *slot = found ? map_replace(m, found) : map_append(m, h, kn, NULL);
  *slot = bits;
}

void ts_map_set_f64(TsMap *m, double key, uint64_t bits) {
  map_note_proto_mutated(m);
  map_want_kind(m, TS_MAP_KEY_NUM);
  map_value_dup(m, bits);
  map_mark_traced_word(m, m->vops, bits);
  uint32_t h = tsi_hash_number(key);
  MapEntry *found = map_find_num(m, h, key, key != key);
  uint64_t *slot = found ? map_replace(m, found) : map_append(m, h, key, NULL);
  *slot = bits;
}

__attribute__((noinline)) static MapEntry *map_find_str_linear_cold(TsMap *m, TsString *ks) {
  return map_find_str_linear(m, ks);
}

__attribute__((noinline)) static void map_set_str_replace(TsMap *m, MapEntry *found, uint64_t bits) {
#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
  if ((m->view_flags & (TS_MAP_VF_CLOSED | TS_MAP_VF_PROTO_CACHED)) == TS_MAP_VF_CLOSED) {
    found->val = bits;
    return;
  }
#endif
  map_retain_and_trace_word(m, bits);
  *map_replace(m, found) = bits;
}

__attribute__((noinline)) static void map_set_str_slow(TsMap *m, TsString *key, uint64_t bits) {
  map_note_proto_mutated(m);
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) map_materialize_view(m);
#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
  const int closed = (m->view_flags & TS_MAP_VF_CLOSED) != 0;
#else
  const int closed = 0;
#endif
  if (m->index == map_no_index) {
    MapEntry *found = m->used ? map_find_str_linear(m, key) : NULL;
    if (found) {
      if (found->val == bits) return;
      if (closed) {
        found->val = bits;
        return;
      }
      map_retain_and_trace_word(m, bits);
      *map_replace(m, found) = bits;
      return;
    }
    if (!closed) map_retain_and_trace_word(m, bits);
    uint32_t h = str_hash(key);
    *map_add(m, h, 0, key) = bits;
    return;
  }
  uint32_t h = str_hash(key);
  MapEntry *found = map_find_str(m, h, key);
  if (found && found->val == bits) return;
  if (found && closed) {
    found->val = bits;
    return;
  }
  if (!closed) map_retain_and_trace_word(m, bits);
  uint64_t *slot = found ? map_replace(m, found) : map_add(m, h, 0, key);
  *slot = bits;
}

int32_t ts_map_is_empty(const TsMap *m) {
  if (!m) return 1;
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0))
    map_materialize_view((TsMap *)(uintptr_t)m);
  return m->used == 0;
}

void ts_map_set_str_hint(TsMap *m, TsString *key, uint64_t bits, int32_t fresh) {
  if (__builtin_expect(fresh && m->index == map_no_index && m->poisoned == 0
                       && (m->view_flags & ~TS_MAP_VF_CLOSED) == 0 && m->used < TS_MAP_INLINE, 1)) {
    map_want_kind(m, TS_MAP_KEY_STR);
#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
    if (!(m->view_flags & TS_MAP_VF_CLOSED)) {
      map_retain_and_trace_word(m, bits);
      map_str_dup_nonnull(key);
    }
#else
    map_retain_and_trace_word(m, bits);
    map_str_dup_nonnull(key);
#endif
    MapEntry *e = &m->entries[m->used++];
    e->kn = 0;
    e->ks = key;
    e->val = bits;
    e->hash = (uint32_t)__atomic_load_n(&key->hash, __ATOMIC_RELAXED);
    e->live = MAP_LIVE;
    e->enumerable = 1;
    e->kept = 0;
    m->len++;
    return;
  }
  ts_map_set_str(m, key, bits);
}

void ts_map_set_str(TsMap *m, TsString *key, uint64_t bits) {
  map_want_kind(m, TS_MAP_KEY_STR);
  if (__builtin_expect((m->view_flags & ~TS_MAP_VF_CLOSED) != 0 || m->index != map_no_index || m->poisoned != 0, 0)) {
    map_set_str_slow(m, key, bits);
    return;
  }
  const int32_t used = m->used;
  const uint32_t khash = (uint32_t)__atomic_load_n(&key->hash, __ATOMIC_RELAXED);
  if (used != 0) {
    MapEntry *found = NULL;
    if (__builtin_expect(m->len != used, 0)) {
      found = map_find_str_linear_cold(m, key);
    } else {
      MapEntry *entries = m->inline_entries;
      const int64_t klen = key->len;
      for (int32_t i = 0; i < used; i++) {
        MapEntry *e = &entries[i];
        if (e->ks == key) { found = e; break; }
        if (e->ks->len != klen) continue;
        if (khash && e->hash && e->hash != khash) continue;
        if (str_key_eq(e->ks, key)) { found = e; break; }
      }
    }
    if (__builtin_expect(found != NULL, 0)) {
      if (found->val == bits) return;
      map_set_str_replace(m, found, bits);
      return;
    }
  }
  if (__builtin_expect(used >= TS_MAP_INLINE, 0)) {
    map_set_str_slow(m, key, bits);
    return;
  }
#if !defined(TS_STATS) && !defined(TS_RC_CHECK)
  if (!(m->view_flags & TS_MAP_VF_CLOSED)) {
    map_retain_and_trace_word(m, bits);
    map_str_dup_nonnull(key);
  }
#else
  map_retain_and_trace_word(m, bits);
  map_str_dup_nonnull(key);
#endif
  MapEntry *e = &m->inline_entries[used];
  e->kn = 0;
  e->ks = key;
  e->val = bits;
  e->hash = khash;
  e->live = MAP_LIVE;
  e->enumerable = 1;
  e->kept = 0;
  m->used = used + 1;
  m->len++;
}

int32_t ts_map_delete(TsMap *m, double kn, TsString *ks) {
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) map_materialize_view(m);
  if (m->key_kind == TS_MAP_KEY_STR && m->index == map_no_index) {
    MapEntry *e = ks ? map_find_str_linear(m, ks) : NULL;
    if (e) {
      map_note_proto_mutated(m);
      map_bury(m, e);
      e->live = 0;
      m->len--;
      return 1;
    }
  } else {
    uint32_t h = map_hash(m, kn, ks);
    uint64_t slot = h & (uint64_t)(m->index_cap - 1);
    while (m->index[slot]) {
      MapEntry *e = &m->entries[m->index[slot] - 1];
      if (e->live && e->hash == h && map_eq(m, e, kn, ks)) {
        map_note_proto_mutated(m);
        map_bury(m, e);
        e->live = 0;
        m->len--;
        map_unindex(m, slot);
        return 1;
      }
      slot = (slot + 1) & (uint64_t)(m->index_cap - 1);
    }
  }
  MapEntry *e = m->poisoned ? map_find_poisoned(m, kn, ks) : NULL;
  if (!e) return 0;
  map_note_proto_mutated(m);
  map_bury(m, e);
  e->live = MAP_DEAD;
  m->poisoned--;
  m->len--;
  return 1;
}

void ts_map_clear(TsMap *m) {
  map_note_proto_mutated(m);
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    void *src = m->proto;
    m->view_flags &= (uint16_t)~TS_MAP_VF_VIEW;
    m->proto = NULL;
    m->view_ops = NULL;
    if (src && tsi_unknown_ops && tsi_unknown_ops->drop)
      elem_drop_unknown_fast(src, tsi_unknown_ops->drop);
    return;
  }
  map_forget_order(m);
  for (int64_t i = 0; i < m->used; i++) {
    if (m->entries[i].live) map_release_entry(m, &m->entries[i]);
    else map_drop_kept(&m->entries[i]);
    m->entries[i].live = MAP_DEAD;
  }
  m->len = 0;
  m->poisoned = 0;
  if (!m->iterators) m->used = 0;
  if (m->index != map_no_index) memset(m->index, 0, sizeof *m->index * (size_t)m->index_cap);
  if (m->inline_sym_len) map_release_inline_syms(m);
  if (m->symbols) ts_map_clear(m->symbols);
}

double ts_map_size(TsMap *m) {
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) map_materialize_view(m);
  return (double)m->len;
}

void ts_map_dup(TsMap *m) {
  tsi_stat_rc(TS_RCS_MAP, TS_RCS_DUP);
  if (!m || m->rc == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_MAP, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if (m->rc < 0) rc_fail("dup of a map whose count is already negative", m);
  if ((m->kind & TS_KIND_MASK) != TS_OBJ_MAP)
    rc_fail("dup of a map with a corrupt kind, probably already freed", m);
#endif
  m->rc++;
}

__attribute__((noinline)) static void map_free(TsMap *m) {
  if (__builtin_expect(m->view_flags == 0 && m->key_kind == TS_MAP_KEY_STR
                       && m->poisoned == 0 && m->index == map_no_index
                       && m->entries == m->inline_entries
                       && m->inline_sym_len == 0 && m->symbols == NULL && m->proto == NULL
                       && !((uint32_t)m->kind & TS_BUFFERED)
                       && m->vops != NULL && m->vops->any == TSI_ANY_UNKNOWN
                       && m->vops->drop != NULL, 1)) {
    const int64_t used = m->used;
    void (*const vdrop)(void *) = m->vops->drop;
    MapEntry *const entries = m->inline_entries;
    if (__builtin_expect(m->len == used, 1)) {
      for (int64_t i = 0; i < used; i++) {
        MapEntry *const e = &entries[i];
        map_str_drop_fast(e->ks);
        elem_drop_unknown_fast(ts_load_ptr((const char *)&e->val), vdrop);
      }
    } else {
      for (int64_t i = 0; i < used; i++) {
        MapEntry *const e = &entries[i];
        if (e->live) {
          map_str_drop_fast(e->ks);
          elem_drop_unknown_fast(ts_load_ptr((const char *)&e->val), vdrop);
        } else {
          map_drop_kept(e);
        }
      }
    }
#ifdef TS_RC_CHECK
    memset(m, TS_POISON, sizeof(TsMap));
#endif
    tsi_bump_free(m, sizeof(TsMap));
    return;
  }
  map_note_proto_mutated(m);
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    void *src = m->proto;
    m->proto = NULL;
    m->view_ops = NULL;
    if (src && tsi_unknown_ops && tsi_unknown_ops->drop)
      elem_drop_unknown_fast(src, tsi_unknown_ops->drop);
    if ((uint32_t)m->kind & TS_BUFFERED) {
      tsi_cycle_free((TsCounted *)m);
    } else {
      const size_t alloc_size = map_alloc_size(m);
#ifdef TS_RC_CHECK
      memset(m, TS_POISON, alloc_size);
#endif
      tsi_bump_free(m, alloc_size);
    }
    return;
  }
  MapEntry *entries = m->entries;
  const int64_t used = m->used;
  if (__builtin_expect(used == 0 && m->inline_sym_len == 0 && !m->symbols && !m->proto
                       && !((uint32_t)m->kind & TS_BUFFERED)
                       && (!entries || map_entries_inline(m))
                       && m->index == map_no_index, 0)) {
    const size_t alloc_size = map_alloc_size(m);
#ifdef TS_RC_CHECK
    memset(m, TS_POISON, alloc_size);
#endif
    tsi_bump_free(m, alloc_size);
    return;
  }
  const int32_t key_kind = m->key_kind;
  const TsElemOps *vops = m->vops;
  const int32_t poisoned = m->poisoned;
  if (__builtin_expect(!poisoned && key_kind == TS_MAP_KEY_STR, 1)) {
    void (*vdrop)(void *) = vops ? vops->drop : NULL;
    if (!vdrop) {
      for (int64_t i = 0; i < used; i++) {
        MapEntry *e = &entries[i];
        if (e->live) map_str_drop_fast(e->ks);
        else map_drop_kept(e);
      }
    } else if (vops->any == TSI_ANY_STR) {
      for (int64_t i = 0; i < used; i++) {
        MapEntry *e = &entries[i];
        if (e->live) {
          map_str_drop_fast(e->ks);
          map_str_drop_fast((TsString *)ts_load_ptr((const char *)&e->val));
        } else {
          map_drop_kept(e);
        }
      }
    } else if (vops->any == TSI_ANY_UNKNOWN) {
      if (__builtin_expect(m->len == used, 1)) {
        for (int64_t i = 0; i < used; i++) {
          MapEntry *e = &entries[i];
          map_str_drop_fast(e->ks);
          elem_drop_unknown_fast(ts_load_ptr((const char *)&e->val), vdrop);
        }
      } else {
        for (int64_t i = 0; i < used; i++) {
          MapEntry *e = &entries[i];
          if (e->live) {
            map_str_drop_fast(e->ks);
            elem_drop_unknown_fast(ts_load_ptr((const char *)&e->val), vdrop);
          } else {
            map_drop_kept(e);
          }
        }
      }
    } else {
      const int32_t vany = vops->any;
      for (int64_t i = 0; i < used; i++) {
        MapEntry *e = &entries[i];
        if (e->live) {
          map_str_drop_fast(e->ks);
          void *v = ts_load_ptr((const char *)&e->val);
          if (elem_needs_rc_any(vany, v)) vdrop(v);
        } else {
          map_drop_kept(e);
        }
      }
    }
  } else {
    for (int64_t i = 0; i < used; i++) {
      if (entries[i].live) map_release_entry(m, &entries[i]);
      else map_drop_kept(&entries[i]);
    }
  }
  if (m->inline_sym_len) map_release_inline_syms(m);
  if (m->symbols) {
    ts_map_drop(m->symbols);
    m->symbols = NULL;
  }
  if (m->proto) {
    if (tsi_unknown_ops && tsi_unknown_ops->drop) elem_drop_unknown_fast(m->proto, tsi_unknown_ops->drop);
    m->proto = NULL;
  }
  if ((uint32_t)m->kind & TS_BUFFERED) {
    tsi_cycle_free((TsCounted *)m);
  } else if (__builtin_expect((!m->entries || map_entries_inline(m))
                              && m->index == map_no_index, 1)) {
    const size_t alloc_size = map_alloc_size(m);
#ifdef TS_RC_CHECK
    memset(m, TS_POISON, alloc_size);
#endif
    tsi_bump_free(m, alloc_size);
  } else {
    tsi_map_free_blocks(m);
  }
}

void ts_map_drop(TsMap *m) {
  tsi_stat_rc(TS_RCS_MAP, TS_RCS_DROP);
  if (!m || m->rc == TS_RC_PERSISTENT) {
    tsi_stat_rc(TS_RCS_MAP, TS_RCS_INERT);
    return;
  }
#ifdef TS_RC_CHECK
  if (m->rc < 0) rc_fail("drop of a map whose count is already negative", m);
  if ((m->kind & TS_KIND_MASK) != TS_OBJ_MAP)
    rc_fail("drop of a map with a corrupt kind, probably already freed", m);
#endif
  if (--m->rc > 0) {
    if (((uint32_t)m->kind & (TS_TRACED | TS_BUFFERED)) == TS_TRACED)
      tsi_cycle_candidate((TsCounted *)m);
    return;
  }
  tsi_stat_rc(TS_RCS_MAP, TS_RCS_FREED);
  map_free(m);
}

// The collector separates releasing children from freeing storage so every
// child remains readable throughout the release pass.
void tsi_map_free_blocks(TsMap *m) {
  const size_t alloc_size = map_alloc_size(m);
  if (m->entries && !map_entries_inline(m)) map_block_free(m, m->entries, sizeof(MapEntry) * (size_t)m->cap);
  if (m->index && m->index != map_no_index)
    map_block_free(m, m->index, sizeof *m->index * (size_t)m->index_cap);
  m->entries = NULL;
  m->index = NULL;
  m->inline_sym_len = 0;
  m->symbols = NULL;
  m->proto = NULL;
#ifdef TS_RC_CHECK
  memset(m, TS_POISON, alloc_size);
#endif
  tsi_bump_free(m, alloc_size);
}

void tsi_map_trace(TsMap *m, TsTrace *t) {
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    if (m->proto && tsi_unknown_ops) tsi_trace_push(t, tsi_child_of(m->proto, tsi_unknown_ops->child));
    return;
  }
  if (m->inline_sym_len && m->vops && m->vops->child) {
    const int32_t vchild = m->vops->child;
    for (uint8_t i = 0, n = m->inline_sym_len; i < n; i++) {
      tsi_trace_push(t, tsi_child_of(ts_load_ptr((const char *)&m->inline_sym_v[i]), vchild));
    }
  }
  if (m->symbols) tsi_trace_push(t, (TsCounted *)m->symbols);
  if (m->proto && tsi_unknown_ops) tsi_trace_push(t, tsi_child_of(m->proto, tsi_unknown_ops->child));
  for (int64_t i = 0; i < m->used; i++) {
    MapEntry *e = &m->entries[i];
    if (!e->live) continue;
    if (m->key_kind == TS_MAP_KEY_OBJ && m->kops) {
      tsi_trace_push(t, tsi_child_of(e->ks, m->kops->child));
    }
    const TsElemOps *vops = entry_vops(m, e);
    if (vops) tsi_trace_push(t, tsi_child_of(ts_load_ptr((const char *)&e->val), vops->child));
  }
}

static void map_release_untraced(void *p, const TsElemOps *ops) {
  if (!ops || !ops->drop) return;
  TsCounted *c = tsi_child_of(p, ops->child);
  if (!tsi_doomed(c)) ops->drop(p);
}

void tsi_map_release(TsMap *m) {
  map_note_proto_mutated(m);
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    if (m->proto) {
      map_release_untraced(m->proto, tsi_unknown_ops);
      m->proto = NULL;
    }
    m->view_ops = NULL;
    return;
  }
  for (int64_t i = 0; i < m->used; i++) {
    MapEntry *e = &m->entries[i];
    if (!e->live) {
      map_drop_kept(e);
      continue;
    }
    if (m->key_kind == TS_MAP_KEY_STR) ts_str_drop(e->ks);
    else if (m->key_kind == TS_MAP_KEY_OBJ)
      map_release_untraced(e->ks, m->kops);
    map_release_untraced(ts_load_ptr((const char *)&e->val), entry_vops(m, e));
  }
  if (m->inline_sym_len) {
    const uint8_t n = m->inline_sym_len;
    m->inline_sym_len = 0;
    for (uint8_t i = 0; i < n; i++) {
      void *k = m->inline_sym_k[i];
      if (elem_needs_rc(&ts_elem_symbol, k)) ts_elem_symbol.drop(k);
      map_release_untraced(ts_load_ptr((const char *)&m->inline_sym_v[i]), m->vops);
    }
  }
  if (m->symbols) {
    map_release_untraced(m->symbols, &ts_elem_map);
    m->symbols = NULL;
  }
  if (m->proto) {
    map_release_untraced(m->proto, tsi_unknown_ops);
    m->proto = NULL;
  }
}

TS_ELEM_OPS_CHILD(ts_elem_map, TsMap, ts_map_dup, ts_map_drop,
                  TSI_ANY_NONE, TS_CHILD_HEAD);

// A table's value operations, for the one caller outside this file that has to
// ask: `ts_unknown_record` checks that a record narrowed out of an `unknown`
// holds `unknown`s. `TsMap` is opaque everywhere else and stays so.
const TsElemOps *tsi_map_vops(const TsMap *m) { return m->vops; }

// The first one handed over stays. It is the reader for the type the table
// was made at, and a table that then travels under a wider type is handed
// that type's, which reads its slots as what they are not.
void ts_map_set_property_get(TsMap *m, TsPropertyGet get) {
  if (!m) return;
  map_note_proto_mutated(m);
  map_ensure_materialized(m);
  if (!m->property_get) m->property_get = get;
}

void ts_map_set_query(TsMap *m, void *(*query)(void *, void *, void *, int64_t)) {
  if (!m) return;
  map_ensure_materialized(m);
  if (!m->query) m->query = query;
}

void *ts_map_query(TsMap *m, void *key, void *val, int64_t operation,
                   void *(*fallback)(void *, void *, void *, int64_t)) {
  map_ensure_materialized(m);
  return (m->query ? m->query : fallback)(m, key, val, operation);
}

int32_t ts_map_matches(TsMap *m, int32_t key_kind,
                       const TsElemOps *kops, const TsElemOps *vops) {
  return m->key_kind == key_kind && m->kops == kops && m->vops == vops;
}

// Whether the table's values are exactly this type's, so a slot reads as one.
int32_t ts_map_values_are(TsMap *m, const TsElemOps *vops) {
  return m->vops == vops;
}

typedef void *(*TsMapProtoGet)(void *proto, TsString *name, void *receiver);
static TsMapProtoGet map_proto_get_cb = NULL;
static TsPropertyHas map_proto_has_cb = NULL;

static inline TsMap *map_proto_as_rec(void *u) {
  if (!u || !tsi_unknown_ready()) return NULL;
#if TSI_NUM_INLINE
  if ((uintptr_t)u & TSI_NUM_MARK) return NULL;
#endif
  if (tsi_unknown_slot[(uintptr_t)u & 7] != TSI_UNK_REC) return NULL;
  return (TsMap *)((uintptr_t)u & ~(uintptr_t)7);
}

int32_t tsi_map_seal_proto_chain(void *p);
int32_t tsi_map_seal_proto_chain(void *p) {
  void *cur = p;
  for (int hop = 0; hop < 16 && cur != NULL; hop++) {
    TsMap *m = (hop == 0) ? (TsMap *)cur : map_proto_as_rec(cur);
    if (!m) return 0;
    if (m->property_get != NULL || (m->view_flags & TS_MAP_VF_VIEW) != 0) return 0;
    tsi_map_mark_proto_cached(m);
    cur = m->proto;
  }
  return cur == NULL ? 1 : 0;
}

TsMap *ts_map_new_proto(void *proto, void *get_cb, void *has_cb) {
  if (get_cb && __atomic_load_n(&map_proto_get_cb, __ATOMIC_RELAXED) != (TsMapProtoGet)get_cb)
    __atomic_store_n(&map_proto_get_cb, (TsMapProtoGet)get_cb, __ATOMIC_RELAXED);
  if (has_cb && __atomic_load_n(&map_proto_has_cb, __ATOMIC_RELAXED) != (TsPropertyHas)has_cb)
    __atomic_store_n(&map_proto_has_cb, (TsPropertyHas)has_cb, __ATOMIC_RELAXED);
  TsMap *m = tsi_bump_k(sizeof(TsMap), TS_K_MAP);
  m->rc = 1;
  m->kind = TS_OBJ_MAP;
  m->key_kind = TS_MAP_KEY_STR;
  m->inline_sym_len = 0;
  m->view_flags = 0;
  m->flags = 0;
  m->len = 0;
  m->used = 0;
  m->cap = TS_MAP_INLINE;
  m->index_cap = 1;
  m->iterators = 0;
  m->poisoned = 0;
  m->entries = m->inline_entries;
  m->index = map_no_index;
  m->kops = NULL;
  m->vops = tsi_unknown_ops;
  m->property_get = NULL;
  m->query = NULL;
  m->symbols = NULL;
  if (proto && ts_is_js_object(proto)) {
    if (tsi_unknown_ops && tsi_unknown_ops->dup) elem_dup_unknown_fast(proto, tsi_unknown_ops->dup);
    m->proto = proto;
    if (val_may_cycle(tsi_unknown_ops, proto)) m->kind = (int32_t)(TS_OBJ_MAP | TS_TRACED);
  } else {
    m->proto = NULL;
  }
  return m;
}

// A 104-byte zero-copy COW view over a shape/class value held as an owned
// tagged `unknown` (`TSI_UNK_DESC`) in `m->proto`, with rodata dispatch ops
// in `m->view_ops`.
TsMap *ts_map_new_view(void *src, const void *ops) {
  TsMap *m = tsi_bump_k(offsetof(TsMap, inline_sym_k), TS_K_MAP);
  m->rc = 1;
  m->kind = TS_OBJ_MAP;
  m->key_kind = TS_MAP_KEY_STR;
  m->inline_sym_len = 0;
  m->view_flags = (uint16_t)(TS_MAP_VF_VIEW | TS_MAP_VF_NO_INLINE);
  m->flags = 0;
  m->len = 0;
  m->used = 0;
  m->cap = 0;
  m->index_cap = 1;
  m->iterators = 0;
  m->poisoned = 0;
  m->entries = NULL;
  m->index = map_no_index;
  m->kops = &ts_elem_str;
  m->vops = tsi_unknown_ops;
  m->property_get = NULL;
  m->view_ops = (const TsMapViewOps *)ops;
  m->symbols = NULL;
  if (src && tsi_unknown_ops && tsi_unknown_ops->dup) {
    elem_dup_unknown_fast(src, tsi_unknown_ops->dup);
  }
  m->proto = src;
  if (src && val_may_cycle(tsi_unknown_ops, src)) {
    m->kind = (int32_t)(TS_OBJ_MAP | TS_TRACED);
  }
  return m;
}

void *ts_map_view_source(TsMap *m) {
  if (!m || !(m->view_flags & TS_MAP_VF_VIEW)) return NULL;
  void *src = m->proto;
  if (src && tsi_unknown_ops && tsi_unknown_ops->dup) {
    elem_dup_unknown_fast(src, tsi_unknown_ops->dup);
  }
  return src;
}

void ts_map_set_proto(TsMap *m, void *proto, void *get_cb, void *has_cb) {
  if (get_cb && __atomic_load_n(&map_proto_get_cb, __ATOMIC_RELAXED) != (TsMapProtoGet)get_cb)
    __atomic_store_n(&map_proto_get_cb, (TsMapProtoGet)get_cb, __ATOMIC_RELAXED);
  if (has_cb && __atomic_load_n(&map_proto_has_cb, __ATOMIC_RELAXED) != (TsPropertyHas)has_cb)
    __atomic_store_n(&map_proto_has_cb, (TsPropertyHas)has_cb, __ATOMIC_RELAXED);
  if (!m) return;
  if (!ts_is_js_object(proto)) return;
  map_note_proto_mutated(m);
  map_ensure_materialized(m);
  // A freshly constructed empty object with `rc == 1` cannot be referenced by
  // any prototype chain link (`pm->proto` owns a reference), so only a direct
  // self-proto call needs checking.
  if (__builtin_expect(m->rc == 1 && !m->proto && m->len == 0 && m->inline_sym_len == 0 && !m->symbols, 1)) {
    if (__builtin_expect(map_proto_as_rec(proto) == m, 0))
      tsi_throw_named("TypeError", "Cyclic __proto__ value");
  } else {
    void *cur = proto;
    for (;;) {
      TsMap *pm = map_proto_as_rec(cur);
      if (!pm) break;
      if (pm == m) tsi_throw_named("TypeError", "Cyclic __proto__ value");
      if (pm->view_flags & TS_MAP_VF_VIEW) break;
      cur = pm->proto;
    }
  }
  if (tsi_unknown_ops && tsi_unknown_ops->dup) elem_dup_unknown_fast(proto, tsi_unknown_ops->dup);
  if (m->proto && tsi_unknown_ops && tsi_unknown_ops->drop) elem_drop_unknown_fast(m->proto, tsi_unknown_ops->drop);
  m->proto = proto;
  __atomic_fetch_and(&m->flags, ~1u, __ATOMIC_RELAXED);
  map_mark_traced_val(m, tsi_unknown_ops, proto);
}

void *ts_map_get_proto(TsMap *m) {
  if (!m) return NULL;
  map_ensure_materialized(m);
  if (!m->proto) return NULL;
  if (tsi_unknown_ops && tsi_unknown_ops->dup) tsi_unknown_ops->dup(m->proto);
  return m->proto;
}

int32_t ts_map_proto_has(TsMap *m, TsString *name) {
  if (!m) return -1;
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    const TsMapViewOps *ops = m->view_ops;
    return (ops && ops->has_in_str && ops->has_in_str(m->proto, name)) ? 1 : 0;
  }
  if (!m->proto) return -1;
  void *cur = m->proto;
  for (;;) {
    TsMap *pm = map_proto_as_rec(cur);
    if (!pm) break;
    if (__builtin_expect(pm->view_flags & TS_MAP_VF_VIEW, 0)) {
      const TsMapViewOps *ops = pm->view_ops;
      return (ops && ops->has_in_str && ops->has_in_str(pm->proto, name)) ? 1 : 0;
    }
    if (ts_map_has_str(pm, name)) return 1;
    if (pm->proto) {
      cur = pm->proto;
      continue;
    }
    return ts_map_is_null_proto(pm) ? 0 : -1;
  }
  if (!cur) return -1;
  TsPropertyHas cb = __atomic_load_n(&map_proto_has_cb, __ATOMIC_RELAXED);
  if (cb) return cb(cur, name, 1) != 0 ? 1 : 0;
  return 0;
}

int32_t tsi_map_proto_has_sym(TsMap *m, void *sym) {
  if (!m) return 0;
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    const TsMapViewOps *ops = m->view_ops;
    return (ops && ops->has_sym && ops->has_sym(m->proto, sym)) ? 1 : 0;
  }
  if (!m->proto) return 0;
  void *cur = m->proto;
  for (;;) {
    TsMap *pm = map_proto_as_rec(cur);
    if (!pm) break;
    if (__builtin_expect(pm->view_flags & TS_MAP_VF_VIEW, 0)) {
      const TsMapViewOps *ops = pm->view_ops;
      return (ops && ops->has_sym && ops->has_sym(pm->proto, sym)) ? 1 : 0;
    }
    if (!pm->symbols) {
      for (uint8_t i = 0, n = pm->inline_sym_len; i < n; i++) {
        if (pm->inline_sym_k[i] == sym) return 1;
      }
    } else if (ts_map_slot(pm->symbols, 0, (TsString *)sym) != NULL) {
      return 1;
    }
    cur = pm->proto;
  }
  return 0;
}

static void *map_read_property_slot(TsMap *m, uint64_t *slot) {
  if (m->vops && m->vops->any != TSI_ANY_UNKNOWN && ts_map_values_boxable(m))
    return (void *)(uintptr_t)ts_map_slot_unknown(m, slot);
  tsi_unknown_record_check(m);
  void *result;
  memcpy(&result, slot, sizeof result);
  if (m->vops->dup) m->vops->dup(result);
  return result;
}

static inline void *map_slot_to_unknown_fast(TsMap *m, uint64_t *slot) {
  const TsElemOps *ops = m->vops;
  if (__builtin_expect(ops && ops->any == TSI_ANY_UNKNOWN, 1)) {
    void *v = ts_load_ptr((const char *)slot);
    if (ops->dup) elem_dup_unknown_fast(v, ops->dup);
    return v;
  }
  if (ops && ops->any == TSI_ANY_DESC) {
    void *v = ts_load_ptr((const char *)slot);
    if (!v || v == tsi_null) return v;
    if (ops->dup) ops->dup(v);
    return tsi_unknown_desc(v, ops->desc);
  }
  return map_read_property_slot(m, slot);
}

void *ts_map_property_get(void *value, TsString *name, int64_t argc) {
  (void)argc;
  TsMap *m = value;
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    tsi_last_prop_rest_map = (void *)(uintptr_t)1;
    const TsMapViewOps *ops = m->view_ops;
    return (ops && ops->get_str) ? ops->get_str(m->proto, name) : NULL;
  }
  if (m->property_get && !(m->view_flags & TS_MAP_VF_GLOBAL)) {
    tsi_last_prop_rest_map = (void *)(uintptr_t)1;
    return m->property_get(m, name, 1);
  }
  uint64_t *slot = __builtin_expect(m->key_kind == TS_MAP_KEY_STR, 1)
                       ? ts_map_slot_str(m, name)
                       : ts_map_slot(m, 0, name);
  if (slot) {
    if (tsi_last_prop_rest_map == NULL && !(m->view_flags & TS_MAP_VF_GLOBAL))
      tsi_last_prop_rest_map = m;
    else tsi_last_prop_rest_map = (void *)(uintptr_t)1;
    return map_slot_to_unknown_fast(m, slot);
  }
  tsi_last_prop_rest_map = (void *)(uintptr_t)1;
  if (__builtin_expect(m->proto != NULL, 0)) {
    void *cur = m->proto;
    for (;;) {
      TsMap *pm = map_proto_as_rec(cur);
      if (!pm) break;
      if (__builtin_expect(pm->view_flags & TS_MAP_VF_VIEW, 0)) {
        const TsMapViewOps *ops = pm->view_ops;
        return (ops && ops->get_str) ? ops->get_str(pm->proto, name) : NULL;
      }
      uint64_t *pslot = __builtin_expect(pm->key_kind == TS_MAP_KEY_STR, 1)
                            ? ts_map_slot_str(pm, name)
                            : ts_map_slot(pm, 0, name);
      if (pslot) return map_slot_to_unknown_fast(pm, pslot);
      cur = pm->proto;
    }
    if (cur) {
      TsMapProtoGet cb = __atomic_load_n(&map_proto_get_cb, __ATOMIC_RELAXED);
      if (cb) {
        // `tsi_unknown` only tags the pointer without allocating or altering RC,
        // and `cb` borrows `recv` under the standard calling convention.
        void *recv = tsi_unknown(m, TSI_UNK_REC);
        void *res = cb(cur, name, recv);
        tsi_last_prop_rest_map = (void *)(uintptr_t)1;
        return res;
      }
    }
  }
  return NULL;
}

static __attribute__((noinline, cold)) void *map_get_str_unknown_own_slow(TsMap *m, TsString *key) {
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    const TsMapViewOps *ops = m->view_ops;
    if (!ops || !ops->get_str) return NULL;
    if (ops->has_own_str) {
      return ops->has_own_str(m->proto, key) ? ops->get_str(m->proto, key) : NULL;
    }
    map_materialize_view(m);
  }
  if (m->len == 0) {
    if (__builtin_expect(m->poisoned != 0, 0)) {
      MapEntry *pe = map_find_poisoned(m, 0, key);
      if (pe) {
        void *cell = ts_load_ptr((const char *)&pe->val);
        if (tsi_unknown_ops && tsi_unknown_ops->dup) elem_dup_unknown_fast(cell, tsi_unknown_ops->dup);
        return cell;
      }
    }
    return NULL;
  }
  MapEntry *entry = m->key_kind == TS_MAP_KEY_STR
                        ? (m->index == map_no_index ? map_find_str_linear(m, key)
                                                    : map_find_str(m, str_hash(key), key))
                        : map_find_entry(m, 0, key);
  if (entry) return map_slot_to_unknown_fast(m, &entry->val);
  if (__builtin_expect(m->poisoned != 0, 0)) {
    MapEntry *pe = map_find_poisoned(m, 0, key);
    if (pe) {
      void *cell = ts_load_ptr((const char *)&pe->val);
      if (tsi_unknown_ops && tsi_unknown_ops->dup) elem_dup_unknown_fast(cell, tsi_unknown_ops->dup);
      return cell;
    }
  }
  return NULL;
}

void *ts_map_get_str_unknown_own(TsMap *m, TsString *key) {
  if (__builtin_expect(!m || !key, 0)) return NULL;
  if (__builtin_expect(m->index != map_no_index
                       || (m->view_flags & TS_MAP_VF_VIEW) != 0
                       || m->key_kind != TS_MAP_KEY_STR
                       || m->poisoned != 0
                       || m->vops == NULL
                       || m->vops != tsi_unknown_ops, 0)) {
    return map_get_str_unknown_own_slow(m, key);
  }
  const int32_t used = m->used;
  if (used == 0) return NULL;
  if (__builtin_expect(m->len != used, 0)) {
    return map_get_str_unknown_own_slow(m, key);
  }
  const MapEntry *const entries = m->entries;
  if (used == 1) {
    const TsString *ks = entries[0].ks;
    if (__builtin_expect(ks == key, 1)) {
      return map_retain_unknown_fast(tsi_word_ptr(entries[0].val));
    }
    if (ks->len != key->len) return NULL;
    return map_get_str_unknown_own_slow(m, key);
  }
  for (int32_t i = 0; i < used; i++) {
    if (entries[i].ks == key) {
      return map_retain_unknown_fast(tsi_word_ptr(entries[i].val));
    }
  }
  const int64_t klen = key->len;
  for (int32_t i = 0; i < used; i++) {
    if (entries[i].ks->len == klen) {
      return map_get_str_unknown_own_slow(m, key);
    }
  }
  return NULL;
}

int64_t ts_map_can_match_keys(TsMap *m, int64_t min_keys) {
  if (__builtin_expect(!m, 0)) return 0;
  if (__builtin_expect(m->proto == NULL && m->property_get == NULL
                       && (m->view_flags & TS_MAP_VF_VIEW) == 0
                       && (int64_t)m->len < min_keys, 0)) {
    return 0;
  }
  return 1;
}

void *ts_map_get_str_unknown(TsMap *m, TsString *key) {
  if (!m || !key) return NULL;
  if (m->len == 0) {
    if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
      const TsMapViewOps *ops = m->view_ops;
      return (ops && ops->get_str) ? ops->get_str(m->proto, key) : NULL;
    }
    if (__builtin_expect(m->poisoned != 0, 0)) {
      MapEntry *pe = map_find_poisoned(m, 0, key);
      if (pe) {
        void *cell = ts_load_ptr((const char *)&pe->val);
        if (tsi_unknown_ops && tsi_unknown_ops->dup) elem_dup_unknown_fast(cell, tsi_unknown_ops->dup);
        return cell;
      }
    }
    if (__builtin_expect(m->property_get != NULL || m->proto != NULL, 0))
      return ts_map_property_get(m, key, 1);
    return NULL;
  }
  if (__builtin_expect(m->property_get != NULL && !(m->view_flags & TS_MAP_VF_GLOBAL), 0)) {
    return m->property_get(m, key, 1);
  }
  MapEntry *entry = __builtin_expect(m->index == map_no_index, 1)
                        ? map_find_str_linear(m, key)
                        : map_find_str(m, str_hash(key), key);
  if (entry) return map_slot_to_unknown_fast(m, &entry->val);
  if (__builtin_expect(m->poisoned != 0, 0)) {
    MapEntry *pe = map_find_poisoned(m, 0, key);
    if (pe) {
      void *cell = ts_load_ptr((const char *)&pe->val);
      if (tsi_unknown_ops && tsi_unknown_ops->dup) elem_dup_unknown_fast(cell, tsi_unknown_ops->dup);
      return cell;
    }
  }
  if (__builtin_expect(m->property_get != NULL || m->proto != NULL, 0))
    return ts_map_property_get(m, key, 1);
  return NULL;
}

static __attribute__((noinline, cold)) int32_t record_match_inline_slow(
    TsMap *m, const TsString *const *keys, int64_t nkeys, int64_t *slots) {
  const MapEntry *entries = m->inline_entries;
  const int64_t used = m->used;
  for (int64_t i = 0; i < nkeys; i++) {
    TsString *k = (TsString *)(uintptr_t)keys[i];
    if (!k) {
      slots[i] = -1;
      continue;
    }
    const uint32_t khash = (uint32_t)__atomic_load_n(&k->hash, __ATOMIC_RELAXED);
    int64_t found = -1;
    for (int64_t j = 0; j < used; j++) {
      const MapEntry *e = &entries[j];
      if (e->live != MAP_LIVE) continue;
      if (e->ks == k) {
        found = j;
        break;
      }
      if (khash && e->hash && e->hash != khash) continue;
      if (e->ks->len == k->len && str_key_eq(e->ks, k)) {
        found = j;
        break;
      }
    }
    slots[i] = found;
  }
  return 1;
}

int32_t ts_record_match_inline(TsMap *m, const void *keys_raw, int64_t nkeys, void *slots_raw) {
  if (__builtin_expect(!m || (m->view_flags & (TS_MAP_VF_VIEW | TS_MAP_VF_NO_INLINE)) != 0, 0))
    return 0;
  if (__builtin_expect(m->key_kind != TS_MAP_KEY_STR || m->poisoned != 0
                       || m->entries != m->inline_entries
                       || m->inline_sym_len != 0 || m->symbols != NULL || m->proto != NULL
                       || m->property_get != NULL || m->vops != tsi_unknown_ops, 0))
    return 0;
  const TsString *const *keys = (const TsString *const *)keys_raw;
  int64_t *slots = (int64_t *)slots_raw;
  const int64_t used = m->used;
  if (__builtin_expect(m->len != used, 0)) {
    return record_match_inline_slow(m, keys, nkeys, slots);
  }
  const MapEntry *entries = m->inline_entries;
  for (int64_t i = 0; i < nkeys; i++) {
    const TsString *k = keys[i];
    if (__builtin_expect(!k, 0)) {
      slots[i] = -1;
      continue;
    }
    const int64_t klen = k->len;
    const char *kdata = k->data;
    int64_t found = -1;
    for (int64_t j = 0; j < used; j++) {
      const TsString *ek = entries[j].ks;
      if (ek == k) {
        found = j;
        break;
      }
      if (ek->len != klen) continue;
      const char *edata = ek->data;
      if (__builtin_expect(!edata || !kdata || (uint64_t)klen > 16u, 0)) {
        return record_match_inline_slow(m, keys, nkeys, slots);
      }
      if (tsi_bytes_eq(edata, kdata, (size_t)klen)) {
        found = j;
        break;
      }
    }
    slots[i] = found;
  }
  return 1;
}

void *ts_map_inline_get(TsMap *m, int64_t slot) {
  if (__builtin_expect(!m || slot < 0 || slot >= m->used, 0)) return NULL;
  return map_retain_unknown_fast(ts_load_ptr((const char *)&m->inline_entries[slot].val));
}
// The same table under a second name, because a `Record<string, T>` and a
// `Map<K, V>` are one runtime object under two types and only the first is
// what an `unknown` calls a record. Reading a map out of one is the described
// box, not this.
TS_ELEM_OPS_CHILD(ts_elem_rec, TsMap, ts_map_dup, ts_map_drop, TSI_ANY_REC, TS_CHILD_HEAD);

// Element types that own nothing, which had no table at all until a container
// of them had to be able to say what its slots mean. `dup` and `drop` are
// still absent, so nothing walks the payload; what the table carries is the
// one word that makes a read through an `unknown` possible.
const TsElemOps ts_elem_f64 = { NULL, NULL, TSI_ANY_F64, TS_CHILD_NONE, 0, -1 };
const TsElemOps ts_elem_int = { NULL, NULL, TSI_ANY_INT, TS_CHILD_NONE, 0, -1 };
const TsElemOps ts_elem_bool = { NULL, NULL, TSI_ANY_BOOL, TS_CHILD_NONE, 0, -1 };
const TsElemOps ts_elem_opt_num = { NULL, NULL, TSI_ANY_OPT_NUM, TS_CHILD_NONE, 0, -1 };
// A slot of nothing, `undefined[]` and `void[]`: the word in it is the one an
// `unknown` holding `undefined` is, so it is read as one.
const TsElemOps ts_elem_nothing = { NULL, NULL, TSI_ANY_UNKNOWN, TS_CHILD_NONE, 0, -1 };

/// Dense snapshot of the live entries, so iteration is a plain array walk.
///
/// The snapshot outlives the map it came from: `for (const k of m.keys())`
/// reads the map for the last time when it builds this, so the map is released
/// while the array is still being walked. The array therefore owns what it
/// holds rather than borrowing it.
// Walking a table in place, for a caller that wants the pairs and not two
// arrays of them.
//
// `ts_map_keys` and `ts_map_values` each allocate an array and retain every
// element, which is right for a program that asked for one and wrong for a
// writer that is about to append the bytes and forget them. These borrow: the
// key and the value belong to the table for as long as it is alive, and
// nothing here takes a reference.
//
// The slots are the entry array's, tombstones included, which is why the walk
// is by index and asks whether each is live.
int64_t tsi_map_slots(const TsMap *m) {
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0))
    map_materialize_view((TsMap *)(uintptr_t)m);
  return m->used;
}

int tsi_map_at(const TsMap *m, int64_t i, TsString **key, void **val) {
  const MapEntry *e = &m->entries[i];
  if (!e->live || !e->enumerable) return 0;
  if (e->live == MAP_POISONED) ts_unknown_cast();
  *key = e->ks;
  memcpy(val, &e->val, sizeof *val);
  return 1;
}

int tsi_map_entry(const TsMap *m, int64_t i, double *kn, void **ks, void **val) {
  const MapEntry *e = &m->entries[i];
  if (!e->live) return 0;
  if (e->live == MAP_POISONED) ts_unknown_cast();
  *kn = e->kn;
  *ks = e->ks;
  memcpy(val, &e->val, sizeof *val);
  return 1;
}

TsMap *tsi_map_like(const TsMap *m) {
  TsMap *result = ts_map_new(m->key_kind, m->kops, m->vops);
  result->property_get = (m->view_flags & TS_MAP_VF_GLOBAL) ? NULL : m->property_get;
  result->query = (m->view_flags & TS_MAP_VF_VIEW) ? NULL : m->query;
  return result;
}

// The same table with its entries and its index copied rather than rebuilt.
//
// A clone that reinserted key by key hashed every key again and grew the index
// as it went, which for a thousand strings is a thousand hashes and four
// rehashes for a table whose shape is already known. The entries carry their
// hashes and the index is a function of them, so both are bytes to copy.
//
// The live entries come out holding the *source's* key and value pointers with
// no reference taken on either, which is why this is not a public copy: the
// caller has to overwrite every live slot before anything releases the table.
// `runtime/clone.c` is the one caller and does exactly that in the loop that
// follows the call, which cannot throw.
//
// Only a table keyed by a number or a string: those hash and compare by value,
// so a key the caller replaces with a copy lands in the slot the index already
// points at. An object key hashes by address, and a copy of one is a different
// address, so that table is rebuilt the slow way.
TsMap *tsi_map_dense_copy(const TsMap *m) {
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0))
    map_materialize_view((TsMap *)(uintptr_t)m);
  if (m->key_kind == TS_MAP_KEY_OBJ || m->poisoned) return NULL;
  const int compact = m->key_kind != TS_MAP_KEY_STR;
  TsMap *d = tsi_bump_k(compact ? offsetof(TsMap, inline_sym_k) : sizeof(TsMap), TS_K_MAP);
  d->rc = 1;
  d->kind = (int32_t)(TS_OBJ_MAP | ((uint32_t)m->kind & TS_TRACED));
  d->key_kind = m->key_kind;
  d->inline_sym_len = 0;
  d->view_flags = compact ? TS_MAP_VF_NO_INLINE : 0;
  // Node's clone answers an ordinary object for one made without a prototype,
  // the copy getting `%Object.prototype%` whatever the source had.
  d->flags = 0;
  d->len = m->len;
  d->used = m->used;
  d->cap = m->cap;
  d->index_cap = m->index_cap;
  d->kops = m->kops;
  d->vops = m->vops;
  d->property_get = (m->view_flags & TS_MAP_VF_GLOBAL) ? NULL : m->property_get;
  d->query = m->query;
  d->symbols = NULL;
  d->proto = NULL;
  d->iterators = 0;
  d->poisoned = 0;
  d->entries = NULL;
  if (m->cap) {
    d->entries = (!compact && m->cap <= TS_MAP_INLINE)
                     ? d->inline_entries
                     : tsi_bump_k(sizeof(MapEntry) * (size_t)m->cap, TS_K_MAP);
    memcpy(d->entries, m->entries, sizeof(MapEntry) * (size_t)m->used);
    // A key a walk of the source is keeping is the source's to release.
    for (int64_t i = 0; i < m->used; i++) d->entries[i].kept = 0;
  } else if (!compact) {
    d->cap = TS_MAP_INLINE;
    d->entries = d->inline_entries;
  }
  d->index = map_no_index;
  if (m->index != map_no_index) {
    d->index = tsi_bump_k(sizeof *m->index * (size_t)m->index_cap, TS_K_MAP);
    memcpy(d->index, m->index, sizeof *m->index * (size_t)m->index_cap);
  }
  return d;
}

// `Object.fromEntries(map)`, which is the same table under the other type.
//
// A `Dict` and a `Map<string, V>` are one runtime object, so what this answers
// is the source's own shape with a reference taken on every key and value. The
// entries and the index are copied rather than rebuilt for the reason
// `tsi_map_dense_copy` gives: a string key hashes by value, so it lands in the
// slot the source's index already points at.
TsMap *ts_dict_from_map(TsMap *m) {
  if (!m) return ts_map_new(TS_MAP_KEY_STR, NULL, NULL);
  if (m->poisoned) {
    TsMap *d = ts_map_new(m->key_kind, m->kops, m->vops);
    ts_map_extend(d, m);
    return d;
  }
  TsMap *d = tsi_map_dense_copy(m);
  if (!d) return ts_map_new(m->key_kind, m->kops, m->vops);
  for (int64_t i = 0, n = d->used; i < n; i++) {
    MapEntry *e = &d->entries[i];
    if (!e->live) continue;
    if (d->key_kind == TS_MAP_KEY_STR) ts_str_dup(e->ks);
    if (d->vops && d->vops->dup) {
      void *v;
      memcpy(&v, &e->val, sizeof v);
      d->vops->dup(v);
    }
    map_mark_traced_word(d, d->vops, e->val);
  }
  return d;
}

// One live entry's key and value, written over what `tsi_map_dense_copy` left
// there. The slot's hash and its place in the index are the source's and stay
// as they are, the two keys being equal by value.
void tsi_map_put_entry(TsMap *m, int64_t i, void *ks, void *val) {
  map_note_proto_mutated(m);
  MapEntry *e = &m->entries[i];
  e->ks = ks;
  e->val = tsi_ptr_word(val);
  if (m->key_kind == TS_MAP_KEY_OBJ && m->kops && m->kops->child) {
    map_mark_traced_val(m, m->kops, ks);
  }
  map_mark_traced_val(m, m->vops, val);
}

// The key alone, for a copy whose value is not a pointer and was carried
// over as the word it is.
void tsi_map_put_key(TsMap *m, int64_t i, void *ks) {
  map_note_proto_mutated(m);
  map_forget_order(m);
  m->entries[i].ks = ks;
  if (m->key_kind == TS_MAP_KEY_OBJ && m->kops && m->kops->child) {
    map_mark_traced_val(m, m->kops, ks);
  }
}

// The value as the word the slot holds, which is a number's bits or a
// pointer, for a copy that must not know which.
uint64_t tsi_map_word(const TsMap *m, int64_t i) { return m->entries[i].val; }

void tsi_map_key_drop(TsMap *m, void *k) {
  if (m->key_kind == TS_MAP_KEY_STR) ts_str_drop(k);
  else if (m->key_kind == TS_MAP_KEY_OBJ && m->kops && m->kops->drop) m->kops->drop(k);
}

static TsArray *map_keys(TsMap *m, int all) {
  map_ensure_materialized(m);
  const TsElemOps *kops = m->key_kind == TS_MAP_KEY_STR ? &ts_elem_str
                        : m->key_kind == TS_MAP_KEY_OBJ ? m->kops
                                                        : NULL;
  TsArray *a = ts_array_new(tsi_elem_width(kops), 0, kops);
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live || (!all && !m->entries[i].enumerable)) continue;
    void *slot = ts_array_push_slot(a);
    if (m->key_kind == TS_MAP_KEY_NUM || (kops && kops->any == TSI_ANY_OPT_NUM))
      memcpy(slot, &m->entries[i].kn, 8);
    else ts_store_ptr(slot, m->entries[i].ks);
  }
  array_retain_all(a);
  return a;
}

TsArray *ts_map_keys(TsMap *m) { return map_keys(m, 0); }
TsArray *ts_map_own_names(TsMap *m) { return map_keys(m, 1); }

static uint64_t map_key_unknown(const TsMap *m, const MapEntry *e);

// The keys as `unknown`s, for a walk whose type said nothing of them: what a
// `Set<any>` narrowed out of an `unknown` by `instanceof` hands `for...of`.
// Each is boxed by what the table holds, since the type did not say.
TsArray *ts_map_keys_unknown(TsMap *m) {
  map_ensure_materialized(m);
  TsArray *a = ts_array_new(TS_PTR, 0, tsi_unknown_ops);
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live || !m->entries[i].enumerable) continue;
    void *slot = ts_array_push_slot(a);
    uint64_t key = map_key_unknown(m, &m->entries[i]);
    ts_store_ptr(slot, (void *)(uintptr_t)key);
  }
  return a;
}

static uint32_t record_index(TsString *key) {
  int64_t len = key->len;
  if (len == 0) return UINT32_MAX;
  const unsigned char *bytes = (const unsigned char *)tsi_bytes(key);
  if (bytes[0] < '0' || bytes[0] > '9') return UINT32_MAX;
  if (len > 10) return UINT32_MAX;
  if (len > 1 && bytes[0] == '0') return UINT32_MAX;
  uint64_t index = 0;
  for (int64_t i = 0; i < len; i++) {
    if (bytes[i] < '0' || bytes[i] > '9') return UINT32_MAX;
    index = index * 10 + bytes[i] - '0';
  }
  return index < UINT32_MAX ? (uint32_t)index : UINT32_MAX;
}

static int record_order_compare(const void *a, const void *b) {
  const TsPropertyOrder *left = a, *right = b;
  if (left->index != right->index) return left->index < right->index ? -1 : 1;
  return (left->position > right->position) - (left->position < right->position);
}

__attribute__((noinline, cold)) static TsArray *record_order_slow(TsMap *m) {
  uint32_t previous = 0;
  int ordered = 1;
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live) continue;
    uint32_t index = record_index(m->entries[i].ks);
    if (index < previous) {
      ordered = 0;
      break;
    }
    previous = index;
  }
  if (ordered) {
    if (m->used <= INT32_MAX) {
      uint32_t flags = __atomic_load_n(&m->flags, __ATOMIC_RELAXED);
      flags = (flags & 1u) | ((uint32_t)m->used << 1);
      __atomic_store_n(&m->flags, flags, __ATOMIC_RELAXED);
    }
    return NULL;
  }
  TsArray *order = ts_array_new(sizeof(TsPropertyOrder), 0, NULL);
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live) continue;
    TsPropertyOrder *entry = ts_array_push_slot(order);
    entry->index = record_index(m->entries[i].ks);
    entry->position = i;
  }
  qsort(order->data, (size_t)order->len, sizeof(TsPropertyOrder), record_order_compare);
  return order;
}

TsArray *tsi_record_order(TsMap *m) {
  map_ensure_materialized(m);
  if (m->used <= 1) return NULL;
  uint32_t flags = __atomic_load_n(&m->flags, __ATOMIC_RELAXED);
  if ((int64_t)(flags >> 1) == m->used) return NULL;
  return record_order_slow(m);
}

static TsArray *record_snapshot(TsMap *m, int values, int all) {
  map_ensure_materialized(m);
  const TsElemOps *ops = values ? m->vops : &ts_elem_str;
  int64_t width = tsi_elem_width(ops);
  TsArray *a = ts_array_new(width, 0, ops);
  if (m->len > 0) tsi_array_reserve(a, m->len);
  TsArray *order = tsi_record_order(m);
  int64_t len = order ? order->len : m->used;
  for (int64_t i = 0; i < len; i++) {
    const MapEntry *entry = &m->entries[tsi_record_position(order, i)];
    if (!entry->live || (!all && !entry->enumerable)) continue;
    if (values && entry->live == MAP_POISONED) map_poisoned_value();
    void *slot = ts_array_push_slot(a);
    if (values) memcpy(slot, &entry->val, (size_t)width);
    else ts_store_ptr(slot, entry->ks);
  }
  ts_array_drop(order);
  array_retain_all(a);
  return a;
}

TsArray *ts_record_keys(TsMap *m) { return record_snapshot(m, 0, 0); }
TsArray *ts_record_values(TsMap *m) { return record_snapshot(m, 1, 0); }
TsArray *ts_record_own_names(TsMap *m) { return record_snapshot(m, 0, 1); }

TsArray *ts_map_values(TsMap *m) {
  map_ensure_materialized(m);
  // At the width the compiled code reads the element back at, which for a
  // boolean is one byte: the low byte of the word, this being little-endian
  // everywhere this runs.
  int64_t width = tsi_elem_width(m->vops);
  TsArray *a = ts_array_new(width, 0, m->vops);
  for (int64_t i = 0; i < m->used; i++) {
    if (!m->entries[i].live || !m->entries[i].enumerable) continue;
    if (m->entries[i].live == MAP_POISONED) map_poisoned_value();
    memcpy(ts_array_push_slot(a), &m->entries[i].val, (size_t)width);
  }
  array_retain_all(a);
  return a;
}

// A walk over the dense entries in place, which is what `for...of` and
// `forEach` over a table are. The position is the caller's rather than a
// cursor's, so a `set` that moves the entries between two steps is a reload
// and not a stale pointer, and an entry appended during the walk is reached
// the way node reaches it. The count is what keeps a `delete` from
// compacting the array under the position; `close` runs on every way out of
// the loop, a throw included.
//
// A table every thread can read, published or shared, is walked from several
// at once, and nothing may compact one anyway: the count goes up and down
// atomically there so the walks do not lose each other's.
static inline void map_walkers(TsMap *m, int64_t by) {
  if (tsi_rc_read(&m->rc) > 0) m->iterators += by;
  else __atomic_fetch_add(&m->iterators, by, __ATOMIC_RELAXED);
}

void ts_map_walk_open(TsMap *m) {
  map_ensure_materialized(m);
  map_walkers(m, 1);
}
void ts_map_walk_close(TsMap *m) { map_walkers(m, -1); }

// `for...in` over a record, in place: the keys the record has when the loop
// begins, in the order it lists them, each one visited if the record still
// has it at its turn. Opening answers that order where it is not the order
// the entries are in, which only integer-like keys make it; the walk count
// opening takes is what keeps a delete from compacting the entries under the
// positions. A key set during the loop is appended past the bound and is not
// visited, as node does not visit one.
//
// A loop over a union of records and layouts is one loop either way, handed
// the table where the value is a record and the layout's names where it is
// not, so each of these takes both and asks which it has.
TsArray *ts_record_walk_open(TsMap *m) {
  if (!m) return NULL;
  map_ensure_materialized(m);
  map_walkers(m, 1);
  return tsi_record_order(m);
}

void ts_record_walk_close(TsMap *m) {
  if (m) map_walkers(m, -1);
}

int64_t ts_record_walk_bound(TsMap *m, TsArray *order, TsArray *names) {
  if (!m) return names ? names->len : 0;
  map_ensure_materialized(m);
  return order ? order->len : m->used;
}

// The key at the walk's `i`th turn, a reference the caller owns, or null for
// a turn with nothing to visit: an entry dead before the loop began, one not
// enumerable, or one deleted since and not set again.
TsString *ts_record_walk_key(TsMap *m, TsArray *order, TsArray *names, int64_t i) {
  if (!m) {
    TsString *name = ts_load_ptr(names->data + i * TS_PTR);
    ts_str_dup(name);
    return name;
  }
  const MapEntry *e = &m->entries[tsi_record_position(order, i)];
  if (e->live) {
    if (!e->enumerable) return NULL;
    ts_str_dup(e->ks);
    return e->ks;
  }
  if (!e->kept) return NULL;
  const MapEntry *now = m->index == map_no_index ? map_find_str_linear(m, e->ks)
                                                 : map_find_str(m, str_hash(e->ks), e->ks);
  if (!now && m->poisoned) now = map_find_poisoned(m, 0, e->ks);
  if (!now || !now->enumerable) return NULL;
  ts_str_dup(now->ks);
  return now->ks;
}

// Zero-allocation read-only record walk for `each_open_key` and `record_shape`.
// `order` is NULL whenever keys are already in entry order (no out-of-order
// integer-index keys), avoiding a `ts_record_keys` `TsArray` allocation.
TsArray *ts_record_order_open(TsMap *m) {
  return m ? tsi_record_order(m) : NULL;
}

int64_t ts_record_step_next(TsMap *m, TsArray *order, int64_t pos) {
  if (!m) return -1;
  if (pos == 0) map_ensure_materialized(m);
  int64_t len = order ? order->len : m->used;
  const MapEntry *entries = m->entries;
  for (; pos < len; pos++) {
    const MapEntry *e = &entries[tsi_record_position(order, pos)];
    if (e->live && e->enumerable) return pos;
  }
  return -1;
}

TsString *ts_record_step_key(TsMap *m, TsArray *order, int64_t pos) {
  TsString *ks = m->entries[tsi_record_position(order, pos)].ks;
  map_str_dup_fast(ks);
  return ks;
}

void *ts_record_step_val(TsMap *m, TsArray *order, int64_t pos) {
  const MapEntry *e = &m->entries[tsi_record_position(order, pos)];
  if (e->live == MAP_POISONED) {
    void *cell = ts_load_ptr((const char *)&e->val);
    if (tsi_unknown_ops && tsi_unknown_ops->dup && elem_needs_rc_any(TSI_ANY_UNKNOWN, cell))
      tsi_unknown_ops->dup(cell);
    return cell;
  }
  if (m->vops && m->vops->any == TSI_ANY_UNKNOWN) {
    void *v = ts_load_ptr((const char *)&e->val);
    if (m->vops->dup && elem_needs_rc_any(TSI_ANY_UNKNOWN, v)) m->vops->dup(v);
    return v;
  }
  uint64_t u = ts_map_slot_unknown(m, &e->val);
  void *v;
  memcpy(&v, &u, sizeof v);
  return v;
}

int64_t ts_map_walk_next(TsMap *m, int64_t pos) {
  if (pos == 0) map_ensure_materialized(m);
  const MapEntry *e = m->entries;
  for (int64_t used = m->used; pos < used; pos++)
    if (e[pos].live && e[pos].enumerable) return pos;
  return -1;
}

double *ts_map_walk_kn(TsMap *m, int64_t pos) { return &m->entries[pos].kn; }

// The key and the value at a position as `unknown`s the caller owns, boxed
// by what the table holds, for a walk whose type said nothing of them.
uint64_t ts_map_walk_key_unknown(TsMap *m, int64_t pos) { return map_key_unknown(m, &m->entries[pos]); }
uint64_t ts_map_walk_val_unknown(TsMap *m, int64_t pos) {
  const MapEntry *e = &m->entries[pos];
  if (e->live == MAP_POISONED) {
    void *cell = ts_load_ptr((const char *)&e->val);
    tsi_unknown_ops->dup(cell);
    return (uint64_t)(uintptr_t)cell;
  }
  return ts_map_slot_unknown(m, &m->entries[pos].val);
}
TsString **ts_map_walk_ks(TsMap *m, int64_t pos) { return &m->entries[pos].ks; }
uint64_t *ts_map_walk_val(TsMap *m, int64_t pos) { return &m->entries[pos].val; }

TsArray *ts_str_chars(TsString *s);
static TsArray *ts_str_units(TsString *s);

// The limit is a count of pieces rather than of separators, and a limit of
// zero is an empty array rather than the whole string. Negative means none,
// which is what the table passes when the caller left it off.
TsArray *ts_str_split(TsString *s, TsString *sep, double limit) {
  const char *d = ts_str_flatten(s);
  int64_t cap = limit < 0 || isnan(limit) ? INT64_MAX : (int64_t)limit;
  if (cap == 0) return ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (sep->len == 0) {
    TsArray *units = ts_str_units(s);
    if (units->len > cap) units->len = cap;
    return units;
  }
  const char *sd = ts_str_flatten(sep);

  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  int64_t start = 0;
  for (int64_t i = 0; i + sep->len <= s->len;) {
    if (out->len >= cap) return out;
    int64_t at = tsi_find_sub(d, s->len, sd, sep->len, i);
    if (at < 0) break;
    TsString *piece = tsi_str_sub(s, start, at);
    ts_store_ptr(ts_array_push_slot(out), piece);
    i = at + sep->len;
    start = i;
  }
  if (out->len >= cap) return out;
  TsString *last = tsi_str_sub(s, start, s->len);
  ts_store_ptr(ts_array_push_slot(out), last);
  return out;
}

// `Number.prototype.toFixed`.
//
// The rounding is the whole of the difference from `printf`, and it has to be
// against the value rather than against a scaling of it. What was here
// multiplied by 10^d and looked for a half, and `1.45 * 10` is 14.5 exactly
// though 1.45 is 1.44999999999999995559: the nudge fired and answered "1.5"
// where node answers "1.4".
//
// So the digits come out exact. Every double's decimal expansion terminates,
// within 1074 places for the smallest subnormal, so asking `printf` for that
// many is the value itself and not a rounding of it. Then the digit at the cut
// decides, and it decides alone: the standard rounds a tie away from zero and
// anything above a half up, so a five rounds up whatever follows it.
#define TS_FIXED_BUF 128
// A double's exact decimal has at most 767 significant digits, which is
// what the smallest subnormal needs.
#define TS_SIGNIFICANT 800
#define TS_EXACT_PLACES 1074
#define TS_EXACT_BUF (TS_EXACT_PLACES + 64)

TsString *ts_num_to_fixed(double v, double digits) {
  int d = (int)digits;
  if (d < 0 || d > 100) trap("toFixed digits out of range");
  if (isnan(v)) return ts_str_new_lit("NaN");
  if (isinf(v)) return ts_str_new_lit(v > 0 ? "Infinity" : "-Infinity");
  // At or past 10^21 the standard says `toFixed` answers what `String` does,
  // so `(1e21).toFixed(3)` is "1e+21" rather than twenty-one zeros and three
  // more. That is `tsi_num_to_buf`, which is where a number's ordinary
  // spelling is decided and the only place it is.
  if (!(fabs(v) < 1e21)) {
    char out[TS_NUM_BUF];
    int64_t n = tsi_num_to_buf(v, out);
    char *b = bump((size_t)n + 1);
    memcpy(b, out, (size_t)n + 1);
    return tsi_str_known(b, n, n);
  }

  // The sign is taken for a negative and not for a negative zero, which is
  // what makes `(-0).toFixed(1)` "0.0" rather than "-0.0".
  int neg = v < 0;
  // `fabs` rather than a negation, because negating a negative zero leaves it
  // negative and `printf` would then write the sign this line just declined.
  double mag = fabs(v);

  char exact[TS_EXACT_BUF];
  int n = snprintf(exact, sizeof exact, "%.*f", TS_EXACT_PLACES, mag);
  if (n < 0 || (size_t)n >= sizeof exact) trap("toFixed overflowed its buffer");
  char *dot = memchr(exact, '.', (size_t)n);
  if (!dot) trap("toFixed produced no decimal point");
  int64_t int_len = dot - exact;

  // The kept digits, then the carry the cut may push through them.
  char out[TS_FIXED_BUF];
  int64_t k = 0;
  memcpy(out, exact, (size_t)int_len);
  k = int_len;
  for (int i = 0; i < d; i++) out[k++] = dot[1 + i];
  if (dot[1 + d] >= '5') {
    int64_t i = k - 1;
    while (i >= 0 && out[i] == '9') out[i--] = '0';
    if (i < 0) {
      // Every digit carried, so the number grew a place: 9.99 to two digits
      // is 10.00 rather than 00.00.
      memmove(out + 1, out, (size_t)k);
      out[0] = '1';
      k++;
      int_len++;
    } else {
      out[i]++;
    }
  }

  int64_t len = k + (d > 0 ? 1 : 0) + neg;
  char *b = bump((size_t)len + 1);
  char *o = b;
  if (neg) *o++ = '-';
  memcpy(o, out, (size_t)int_len);
  o += int_len;
  if (d > 0) {
    *o++ = '.';
    memcpy(o, out + int_len, (size_t)d);
    o += d;
  }
  *o = 0;
  // Digits, a sign and a point: nothing here needs counting.
  return tsi_str_known(b, len, len);
}

// `Number.prototype.toExponential`, one digit before the point and `d` after.
//
// `printf`'s `%e` is the same shape and not the same answer: it writes at
// least two exponent digits where JavaScript writes as few as one, so 1e+05
// against 1e+5. The digits are exact for the same reason `toFixed`'s are.
TsString *ts_num_to_exponential(double v, double digits, int32_t has_digits) {
  int d = (int)digits;
  if (has_digits && (d < 0 || d > 100)) trap("toExponential digits out of range");
  if (isnan(v)) return ts_str_new_lit("NaN");
  if (isinf(v)) return ts_str_new_lit(v > 0 ? "Infinity" : "-Infinity");

  int neg = v < 0;
  double mag = fabs(v);
  char buf[TS_EXACT_BUF];
  int64_t mant_len;
  int exp;
  if (has_digits) {
    // The exact significant digits, then the cut, for the reason `toFixed`
    // does the same: `%.*e` rounds a tie to even and the standard rounds it
    // away from zero, so `(2.5).toExponential(0)` is 3e+0 and not 2e+0. A
    // double needs at most 767 significant decimal digits to be exact.
    char ex[TS_EXACT_BUF];
    int n = snprintf(ex, sizeof ex, "%.*e", TS_SIGNIFICANT, mag);
    if (n < 0 || (size_t)n >= sizeof ex) trap("toExponential overflowed its buffer");
    char *e = memchr(ex, 'e', (size_t)n);
    if (!e) trap("toExponential produced no exponent");
    exp = (int)strtol(e + 1, NULL, 10);
    // The significant digits, with the point taken out.
    char sig[TS_SIGNIFICANT + 2];
    sig[0] = ex[0];
    memcpy(sig + 1, ex + 2, (size_t)TS_SIGNIFICANT);
    int keep = d + 1;
    if (sig[keep] >= '5') {
      int i = keep - 1;
      while (i >= 0 && sig[i] == '9') sig[i--] = '0';
      if (i < 0) {
        // Every digit carried, so the value moved up a power of ten: 9.99
        // to two digits is 1.0e+1 rather than 0.0e+0.
        sig[0] = '1';
        exp++;
      } else {
        sig[i]++;
      }
    }
    buf[0] = sig[0];
    mant_len = 1;
    if (d > 0) {
      buf[1] = '.';
      memcpy(buf + 2, sig + 1, (size_t)d);
      mant_len = d + 2;
    }
  } else if (mag == 0) {
    buf[0] = '0';
    mant_len = 1;
    exp = 0;
  } else {
    // No argument means as many digits as the value needs to read back, which
    // is the shortest round-trip spelling: the same Dragonbox digits `String`
    // uses, laid out differently. Asking `printf` for seventeen and trimming
    // gave `1e-7` as `9.9999999999999995e-8`.
    uint64_t sig;
    int32_t e10;
    tsi_shortest_digits(mag, &sig, &e10);
    char ds[32];
    int64_t k = tsi_uint_to_buf(sig, ds);
    // A trailing zero belongs to the exponent rather than to the digits.
    while (k > 1 && ds[k - 1] == '0') {
      k--;
      e10++;
    }
    buf[0] = ds[0];
    mant_len = 1;
    if (k > 1) {
      buf[1] = '.';
      memcpy(buf + 2, ds + 1, (size_t)(k - 1));
      mant_len = k + 1;
    }
    exp = (int)(k - 1 + e10);
  }

  char out[TS_EXACT_BUF];
  char *o = out;
  if (neg) *o++ = '-';
  memcpy(o, buf, (size_t)mant_len);
  o += mant_len;
  *o++ = 'e';
  *o++ = exp < 0 ? '-' : '+';
  o += tsi_uint_to_buf((uint64_t)(exp < 0 ? -exp : exp), o);
  int64_t len = o - out;
  char *b = bump((size_t)len + 1);
  memcpy(b, out, (size_t)len);
  b[len] = 0;
  return tsi_str_known(b, len, len);
}

// `Number.prototype.toPrecision`, which is `toExponential` or `toFixed`
// depending on where the exponent lands, and `String` when no argument is
// given at all.
TsString *ts_num_to_precision(double v, double digits, int32_t has_digits) {
  if (!has_digits) {
    char out[TS_NUM_BUF];
    int64_t n = tsi_num_to_buf(v, out);
    char *b = bump((size_t)n + 1);
    memcpy(b, out, (size_t)n + 1);
    return tsi_str_known(b, n, n);
  }
  int p = (int)digits;
  if (p < 1 || p > 100) trap("toPrecision digits out of range");
  if (isnan(v)) return ts_str_new_lit("NaN");
  if (isinf(v)) return ts_str_new_lit(v > 0 ? "Infinity" : "-Infinity");
  if (v == 0) return ts_num_to_fixed(v, p - 1);

  // Where the most significant digit sits decides which form the standard
  // asks for: outside -6 to p it is exponential, and inside it is fixed with
  // whatever is left of the precision after the integer part.
  char probe[TS_EXACT_BUF];
  int n = snprintf(probe, sizeof probe, "%.*e", p - 1, fabs(v));
  if (n < 0 || (size_t)n >= sizeof probe) trap("toPrecision overflowed its buffer");
  char *e = memchr(probe, 'e', (size_t)n);
  if (!e) trap("toPrecision produced no exponent");
  int exp = (int)strtol(e + 1, NULL, 10);
  if (exp < -6 || exp >= p) return ts_num_to_exponential(v, p - 1, 1);
  return ts_num_to_fixed(v, p - 1 - exp);
}

// ---------------------------------------------------------------- iterators
//
// Array-backed and source-driven cursors share stepping and ownership.
// Source metadata determines whether completion is permanent.

typedef struct TsIter {
  int32_t rc;
  int32_t kind;
  TsArray *items;
  int64_t pos;
  int64_t drained_end;
  const TsIterSource *source;
  const TsElemOps *elements;
  uint64_t current;
  int32_t has_current;
  _Alignas(8) char state[];
} TsIter;

TsIter *tsi_iter_source_new(const TsIterSource *source, const TsElemOps *elements) {
  TsIter *it = tsi_bump_k(sizeof(*it) + source->state_size, TS_K_MISC);
  memset(it, 0, sizeof(*it) + source->state_size);
  it->rc = 1;
  it->kind = TS_OBJ_ITER;
  it->source = source;
  it->elements = elements;
  return it;
}

void *tsi_iter_source_state(TsIter *it) { return it->state; }

typedef struct {
  void *value;
  const TsElemOps *ops;
  int64_t (*next)(void *, int64_t, uint64_t *);
  void (*close)(void *);
} TsIterAdapter;

static int32_t iter_adapter_next(void *state, int64_t position, uint64_t *value) {
  TsIterAdapter *adapter = state;
  *value = 0;
  return adapter->next(adapter->value, position, value) != 0;
}

static void iter_adapter_drop(void *state) {
  TsIterAdapter *adapter = state;
  if (adapter->ops && adapter->ops->drop) adapter->ops->drop(adapter->value);
}

static void iter_adapter_close(void *state) {
  TsIterAdapter *adapter = state;
  if (adapter->close) adapter->close(adapter->value);
}

static const TsIterSource iter_adapter_source = {
  sizeof(TsIterAdapter), 1, iter_adapter_next, iter_adapter_drop, iter_adapter_close
};

int64_t ts_array_unknown_next(void *value, int64_t position, uint64_t *out);

TsIter *ts_iter_adapt(void *value, const TsElemOps *ops,
                      int64_t (*next)(void *, int64_t, uint64_t *),
                      void (*close)(void *), const TsElemOps *elements) {
  if (next == ts_array_unknown_next && !close && value && value != tsi_null) {
    TsArray *a = array_unwrap((TsArray *)value);
    if (a && a->eops && a->eops->any == TSI_ANY_UNKNOWN
        && (a->eops == elements || a->eops != &ts_elem_nothing)
        && a->elem_size == TS_PTR) {
      return ts_iter_new(a);
    }
  }
  TsIter *it = tsi_iter_source_new(&iter_adapter_source, elements);
  TsIterAdapter *adapter = tsi_iter_source_state(it);
  *adapter = (TsIterAdapter){ value, ops, next, close };
  if (ops && ops->dup) ops->dup(value);
  return it;
}

void ts_iter_close(void *value) {
  TsIter *it = value;
  if (it->pos < 0 || !it->source || !it->source->close) return;
  it->source->close(it->state);
  it->pos = -1;
}

// An array of elements the runtime lays out, told the operations the program
// has for that element where it goes into an `unknown`.
//
// `made` is the table the runtime gave it and `held` the element type's own,
// which counts the same way and says what `made` cannot: that a slot is an
// object of one type, and the id a box of it carries. An array that has been
// told, or was handed another table, keeps what it has.
void ts_array_holds(TsArray *a, const TsElemOps *made, const TsElemOps *held) {
  if (a && (const void *)a != tsi_null && a->eops == made) array_set_eops(a, held);
}

// An `unknown` as the slot of a container whose operations say what its
// slots hold: the word that goes in, with a reference of the container's
// own taken on anything counted. Zero where the value is not one the slots
// can hold.
static int unknown_into_slot(const TsElemOps *ops, void *value, uint64_t *stored) {
  const uintptr_t bits = (uintptr_t)value;
  void *bare = (void *)(bits & ~(uintptr_t)7);
  const int slot = value && value != tsi_null ? tsi_unknown_slot[bits & 7] : TSI_UNK_NULL;
  switch (ops ? ops->any : TSI_ANY_NONE) {
    case TSI_ANY_UNKNOWN:
      if (ops->dup && value) elem_dup_unknown_fast(value, ops->dup);
      *stored = (uint64_t)bits;
      return 1;
    case TSI_ANY_OPT_NUM:
      if (slot == TSI_UNK_NULL) {
        *stored = value ? TS_OPT_NUM_NULL : TS_OPT_NUM_UNDEF;
        return 1;
      }
      [[fallthrough]];
    case TSI_ANY_F64: {
      if (slot != TSI_UNK_NUM) return 0;
      const double number = tsi_num_get(value);
      memcpy(stored, &number, sizeof *stored);
      return 1;
    }
    case TSI_ANY_INT: {
      if (slot != TSI_UNK_NUM) return 0;
      const double number = tsi_num_get(value);
      if (number != (double)(int64_t)number) return 0;
      *stored = (uint64_t)(int64_t)number;
      return 1;
    }
    case TSI_ANY_BOOL:
      if (slot != TSI_UNK_BOOL) return 0;
      *stored = bare == tsi_unknown_true;
      return 1;
    case TSI_ANY_STR:
    case TSI_ANY_ARR:
    case TSI_ANY_REC: {
      const int want = ops->any == TSI_ANY_STR ? TSI_UNK_STR : ops->any == TSI_ANY_ARR ? TSI_UNK_ARR : TSI_UNK_REC;
      if (slot != want) return 0;
      if (ops->dup) ops->dup(bare);
      *stored = (uint64_t)(uintptr_t)bare;
      return 1;
    }
    case TSI_ANY_DESC: {
      if (slot == TSI_UNK_NULL) {
        *stored = (uint64_t)(uintptr_t)value;
        return 1;
      }
      if (slot != TSI_UNK_DESC) return 0;
      int64_t id = 0;
      void *inner = NULL;
      tsi_desc_unpack(bare, &id, &inner);
      if (ops->desc < 0 || !tsi_desc_assignable(id, ops->desc)) return 0;
      if (ops->dup && inner) ops->dup(inner);
      *stored = (uint64_t)(uintptr_t)inner;
      return 1;
    }
    default: return 0;
  }
}

[[noreturn]] static void unknown_slot_refused(void) {
  tsi_throw_named("TypeError",
                  "this array holds values of one type under a name that takes any, and "
                  "the value stored through that name is not of that type");
}

// `list[i] = value` through a name that says the array holds `unknown`s,
// where the array may be one of another element type: the slot takes the
// value as what it holds, and a value it cannot hold stops the program.
void ts_array_store_num(TsArray *a, int64_t index, double v) {
  if (index < 0 || index > a->len) {
    tsi_throw_named("RangeError", "an array written past its end through a name that takes any");
  }
  const TsElemOps *ops = a->eops;
  if (__builtin_expect((!ops || ops->any == TSI_ANY_F64) && a->elem_size == (int64_t)sizeof(double), 1)) {
    if (index == a->len) {
      memcpy(ts_array_push_slot(a), &v, sizeof v);
    } else {
      memcpy(a->data + index * (int64_t)sizeof(double), &v, sizeof v);
    }
    return;
  }
  void *boxed = tsi_num_put(v, tsi_unknown_tag[TSI_UNK_NUM]);
  ts_array_store_unknown(a, index, boxed);
  if (tsi_num_is_cell(boxed) && tsi_unknown_ops && tsi_unknown_ops->drop) {
    tsi_unknown_ops->drop(boxed);
  }
}

void ts_array_store_unknown(TsArray *a, int64_t index, void *value) {
  a = array_unwrap(a);
  if (index < 0 || index > a->len) tsi_throw_named("RangeError", "an array written past its end through a name that takes any");
  const TsElemOps *ops = a->eops;
  if (__builtin_expect(ops && ops->any == TSI_ANY_UNKNOWN && a->elem_size == TS_PTR, 1)) {
    if (ops->dup && value) elem_dup_unknown_fast(value, ops->dup);
    if (index == a->len) {
      ts_store_ptr(ts_array_push_slot(a), value);
      return;
    }
    char *at = a->data + index * TS_PTR;
    void *old = ts_load_ptr(at);
    ts_store_ptr(at, value);
    if (ops->drop && old) elem_drop_unknown_fast(old, ops->drop);
    return;
  }
  uint64_t stored = 0;
  if (!unknown_into_slot(ops, value, &stored)) unknown_slot_refused();
  if (index == a->len) {
    memcpy(ts_array_push_slot(a), &stored, (size_t)a->elem_size);
    return;
  }
  char *at = a->data + index * a->elem_size;
  if (ops && ops->drop) {
    void *old = ts_load_ptr(at);
    if (old) elem_drop_fast(ops, old);
  }
  memcpy(at, &stored, (size_t)a->elem_size);
}

// `list.push(value)` the same way.
void ts_array_push_unknown(TsArray *a, void *value) {
  a = array_unwrap(a);
  const TsElemOps *ops = a->eops;
  if (__builtin_expect(ops && ops->any == TSI_ANY_UNKNOWN && a->elem_size == TS_PTR, 1)) {
    if (ops->dup && value) elem_dup_unknown_fast(value, ops->dup);
    ts_store_ptr(ts_array_push_slot(a), value);
    return;
  }
  uint64_t stored = 0;
  if (!unknown_into_slot(ops, value, &stored)) unknown_slot_refused();
  memcpy(ts_array_push_slot(a), &stored, (size_t)a->elem_size);
}

int64_t ts_array_unknown_next(void *value, int64_t position, uint64_t *out) {
  TsArray *array = array_unwrap((TsArray *)value);
  if (position >= array->len) return 0;
  const TsElemOps *ops = array->eops;
  if (__builtin_expect(ops && ops->any == TSI_ANY_UNKNOWN && array->elem_size == TS_PTR, 1)) {
    void *v = ts_load_ptr(array->data + position * TS_PTR);
    if (ops->dup) elem_dup_unknown_fast(v, ops->dup);
    *out = (uint64_t)(uintptr_t)v;
    return 1;
  }
  if (array->elem_size > (int64_t)sizeof(uint64_t))
    tsi_throw_named("TypeError", "this array has no element conversion to unknown");
  uint64_t bits = 0;
  memcpy(&bits, array->data + position * array->elem_size, (size_t)array->elem_size);
  value = (void *)(uintptr_t)bits;
  if (ops && (ops->any == TSI_ANY_STR || ops->any == TSI_ANY_ARR || ops->any == TSI_ANY_REC)
      && (!value || value == tsi_null)) {
    *out = bits;
    return 1;
  }
  int slot;
  switch (ops ? ops->any : TSI_ANY_NONE) {
    case TSI_ANY_UNKNOWN:
      if (ops->dup) elem_dup_unknown_fast(value, ops->dup);
      *out = bits;
      return 1;
    case TSI_ANY_OPT_NUM:
      if (bits == TS_OPT_NUM_UNDEF || bits == TS_OPT_NUM_NULL) {
        *out = bits == TS_OPT_NUM_UNDEF ? 0 : (uint64_t)(uintptr_t)tsi_null;
        return 1;
      }
      [[fallthrough]];
    case TSI_ANY_F64:
    case TSI_ANY_INT: {
      double number;
      if (ops->any == TSI_ANY_INT) number = (double)(int64_t)bits;
      else memcpy(&number, &bits, sizeof number);
      // Untagged here, the tag going on below as every other member's does.
      value = tsi_num_put(number, 0);
      slot = TSI_UNK_NUM;
      break;
    }
    case TSI_ANY_BOOL:
      value = bits ? tsi_unknown_true : tsi_unknown_false;
      slot = TSI_UNK_BOOL;
      break;
    case TSI_ANY_STR: slot = TSI_UNK_STR; break;
    case TSI_ANY_ARR: slot = TSI_UNK_ARR; break;
    case TSI_ANY_REC: slot = TSI_UNK_REC; break;
    // The object itself goes in the box, as it does where one is widened on
    // its own, so what is read out twice is one object.
    case TSI_ANY_DESC:
      if (!value || value == tsi_null) {
        *out = bits;
        return 1;
      }
      if (ops->dup) ops->dup(value);
      *out = (uint64_t)(uintptr_t)tsi_unknown_desc(value, ops->desc);
      return 1;
    default: tsi_throw_named("TypeError", "this array has no element conversion to unknown");
  }
  if (ops && ops->dup && ops->any != TSI_ANY_BOOL) ops->dup(value);
  *out = (uint64_t)(uintptr_t)tsi_unknown(value, slot);
  return 1;
}

// One element of the array an `unknown` holds, as an `unknown`, whatever the
// array's own elements are: the read above, by index. What `x as string[]`
// reads each element through, the array under the tag being as often a
// `string[]` that was widened as one `JSON.parse` built.
void *ts_array_unknown_at(void *value, int64_t index) {
  uint64_t out = 0;
  ts_array_unknown_next(value, index, &out);
  return (void *)(uintptr_t)out;
}

// Convert any `TsArray` to a `TsArray` of `unknown` slots (zero-copy dup when
// the array already holds `TSI_ANY_UNKNOWN` elements, boxing elements otherwise).
TsArray *ts_array_as_unknown(TsArray *a) {
  a = array_unwrap(a);
  if (a && a->eops && a->eops->any == TSI_ANY_UNKNOWN) {
    ts_array_dup(a);
    return a;
  }
  TsArray *out = ts_array_new(TS_PTR, a ? a->len : 0, tsi_unknown_ops);
  if (a) {
    for (int64_t i = 0; i < a->len; i++) {
      void *v = ts_array_unknown_at(a, i);
      ts_store_ptr(ts_array_push_slot(out), v);
    }
  }
  return out;
}

[[noreturn]] void ts_not_iterable(void) { tsi_throw_named("TypeError", "value is not iterable"); }

// A cursor over the entries in place, which is what `keys()`, `values()`
// and `entries()` hand back: an entry added after the cursor was made is
// reached and one deleted before its turn is skipped, as node's are. The
// callback builds the element out of the entry's fields, and where it is
// handed the value it owns the reference the cursor took; a cursor made for
// the keys alone takes none.
typedef struct {
  TsMap *map;
  int64_t position;
  // How many the cursor has handed out, which is the position the driver
  // counts in: a chain that stops early seeks the driver back by what it
  // left, and the cursor answers that by rewinding to the entry that many
  // live ones in.
  int64_t yielded;
  // Answers the element as the word the cursor keeps, a pointer's bits or
  // a number's, so that one signature serves every element type on every
  // target: a `call_indirect` checks it.
  uint64_t (*box)(double, void *, uint64_t);
  int32_t values;
  // Which halves the callback was compiled to read as an `unknown`: bit zero
  // the key, bit one the value. A `Map<any, any>` is what a table narrowed
  // out of an `unknown` by `instanceof` reads as, and the table itself may
  // hold anything: its keys as strings, its values as doubles. The callback
  // knows only what the type said, so the entry is boxed here by what the
  // table says it holds, which is the one place both are known.
  int32_t boxed;
} TsMapCursor;

// A key as an `unknown` the caller owns, for a callback that reads one. A
// key that is one already is handed over as it is, with a reference.
static uint64_t map_key_unknown(const TsMap *m, const MapEntry *e) {
  const TsElemOps *ops = m->kops;
  if (m->key_kind == TS_MAP_KEY_STR) {
    ts_str_dup(e->ks);
    return (uint64_t)(uintptr_t)tsi_unknown(e->ks, TSI_UNK_STR);
  }
  if (m->key_kind == TS_MAP_KEY_NUM) {
    int any = ops ? ops->any : TSI_ANY_F64;
    if (any == TSI_ANY_BOOL) {
      return (uint64_t)(uintptr_t)tsi_unknown(e->kn != 0 ? tsi_unknown_true : tsi_unknown_false, TSI_UNK_BOOL);
    }
    return (uint64_t)(uintptr_t)tsi_unknown_num(e->kn);
  }
  if (ops && ops->dup) ops->dup(e->ks);
  if (ops && ops->any == TSI_ANY_UNKNOWN) return (uint64_t)(uintptr_t)e->ks;
  return (uint64_t)(uintptr_t)ts_exc_unknown_of(e->ks, ops);
}

static int32_t map_cursor_next(void *state, int64_t position, uint64_t *value) {
  TsMapCursor *cursor = state;
  TsMap *map = cursor->map;
  if (position != cursor->yielded) {
    int64_t skip = position, at = 0;
    while (skip > 0 && at < map->used)
      if (map->entries[at++].live) skip--;
    cursor->position = at;
    cursor->yielded = position;
  }
  int keys_boxed = (cursor->boxed & 1)
                   && !(map->key_kind == TS_MAP_KEY_OBJ && map->kops && map->kops->any == TSI_ANY_UNKNOWN);
  int values_boxed = (cursor->boxed & 2) && map->vops && map->vops->any != TSI_ANY_UNKNOWN;
  while (cursor->position < map->used) {
    MapEntry *entry = &map->entries[cursor->position++];
    if (!entry->live) continue;
    // The callback borrows the key and takes a reference to what it keeps,
    // so a boxed one is let go once it has answered.
    void *key = entry->ks;
    uint64_t owned_key = 0;
    if (keys_boxed) {
      owned_key = map_key_unknown(map, entry);
      key = (void *)(uintptr_t)owned_key;
    }
    uint64_t val = entry->val;
    if (cursor->values) {
      if (values_boxed) val = ts_map_slot_unknown(map, &entry->val);
      else if (map->vops && map->vops->dup) map->vops->dup((void *)(uintptr_t)val);
    }
    *value = cursor->box(entry->kn, key, val);
    if (owned_key && tsi_unknown_ops && tsi_unknown_ops->drop) tsi_unknown_ops->drop((void *)(uintptr_t)owned_key);
    cursor->yielded++;
    return 1;
  }
  return 0;
}

static void map_cursor_drop(void *state) {
  TsMapCursor *cursor = state;
  map_walkers(cursor->map, -1);
  ts_map_drop(cursor->map);
}

static const TsIterSource map_cursor_source = {
  sizeof(TsMapCursor), 1, map_cursor_next, map_cursor_drop, NULL
};

static TsIter *map_iter(TsMap *map, uint64_t (*box)(double, void *, uint64_t),
                        const TsElemOps *elements, int32_t values, int32_t boxed) {
  map_ensure_materialized(map);
  TsIter *iterator = tsi_iter_source_new(&map_cursor_source, elements);
  TsMapCursor *cursor = tsi_iter_source_state(iterator);
  *cursor = (TsMapCursor){ map, 0, 0, box, values, boxed };
  map_walkers(map, 1);
  ts_map_dup(map);
  return iterator;
}

TsIter *ts_map_iter(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements) {
  return map_iter(map, box, elements, 1, 0);
}

TsIter *ts_map_iter_values(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements) {
  return map_iter(map, box, elements, 1, 0);
}

TsIter *ts_map_iter_keys(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements) {
  return map_iter(map, box, elements, 0, 0);
}

// The cursor for a callback that reads a half as an `unknown`: `boxed` says
// which, and `values` whether the value travels at all. Its own entry so
// that a program walking a typed table never pays for the `unknown` layout.
TsIter *ts_map_iter_boxed(TsMap *map, uint64_t (*box)(double, void *, uint64_t), const TsElemOps *elements,
                          int32_t values, int32_t boxed) {
  return map_iter(map, box, elements, values, boxed);
}

static void iter_clear_current(TsIter *it) {
  if (!it->has_current) return;
  if (it->elements && it->elements->drop) {
    void *value;
    memcpy(&value, &it->current, sizeof(value));
    it->elements->drop(value);
  }
  it->has_current = 0;
}

/// An iterator keeps the array it walks, so it takes a reference to it. The
/// snapshot `Map.keys()` builds has no other owner once the expression that
/// produced it has been consumed, and iterating a freed one is the bug this
/// exists to prevent.
static int64_t array_view_iter_next(void *value, int64_t position, uint64_t *out) {
  TsArray *a = (TsArray *)value;
  if (position >= ts_array_view_len(a)) return 0;
  *out = (uint64_t)(uintptr_t)ts_array_view_get(a, position);
  return 1;
}

TsIter *ts_iter_new(TsArray *a) {
  if (__builtin_expect(((uint32_t)a->kind & TS_ARRAY_VIEW) != 0, 0)) {
    return ts_iter_adapt(a, &ts_elem_array, array_view_iter_next, NULL, a->eops);
  }
  TsIter *it = tsi_bump_k(sizeof(TsIter), TS_K_MISC);
  it->rc = 1;
  it->kind = TS_OBJ_ITER;
  it->items = a;
  it->pos = 0;
  it->drained_end = 0;
  it->source = NULL;
  it->elements = a->eops;
  it->current = 0;
  it->has_current = 0;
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
  size_t size = sizeof(*it);
  iter_clear_current(it);
  if (it->source) {
    if (it->source->drop) it->source->drop(it->state);
    size += it->source->state_size;
  } else {
    ts_array_drop(it->items);
  }
  tsi_bump_free(it, size);
}

/// The elements not yet consumed, as an array; the iterator is left exhausted.
void *ts_iter_next_slot(TsIter *it);

TsArray *ts_iter_rest(TsIter *it) {
  if (it->source) {
    // At the element's own width: a cursor keeps a word, and the array the
    // compiled code reads has the stride its type says.
    int64_t width = tsi_elem_width(it->elements);
    TsArray *out = ts_array_new(width, 0, it->elements);
    void *slot;
    while ((slot = ts_iter_next_slot(it))) {
      uint64_t value;
      memcpy(&value, slot, sizeof(value));
      if (it->elements && it->elements->dup) it->elements->dup(tsi_word_ptr(value));
      memcpy(ts_array_push_slot(out), &value, (size_t)width);
    }
    return out;
  }
  TsArray *a = it->items;
  int64_t n = it->pos < 0 ? 0 : a->len - it->pos;
  if (n < 0) n = 0;
  TsArray *out = ts_array_new(a->elem_size, n, a->eops);
  if (n) memcpy(out->data, a->data + it->pos * a->elem_size, (size_t)(n * a->elem_size));
  array_retain_all(out);
  if (it->pos >= 0) it->drained_end = a->len;
  it->pos = -1;
  return out;
}

// Where a chain over an iterator leaves it.
//
// `ts_iter_rest` copies the elements the cursor had not reached and moves the
// cursor to the end, which is right for a chain that walks all of them and
// wrong for one that stops early: `it.take(2)` on a four-element iterator
// consumes two and leaves two, and this compiler used to leave none. The
// fused loop knows how many of the copy it actually read, so the cursor
// belongs that far past where it was rather than at the end.
void ts_iter_seek_back(TsIter *it, int64_t unconsumed) {
  if (unconsumed <= 0) return;
  int64_t n = it->drained_end;
  int64_t pos = n - unconsumed;
  it->pos = pos < 0 ? 0 : (pos > n ? n : pos);
}

// The count `take` and `drop` are given, as the specification reads it: a NaN
// or a negative is a `RangeError` in the words node uses, everything else
// truncates toward zero, and an infinity is the whole of the remainder.
//
// The message quotes the number as it was written rather than as it was
// truncated, which is what node prints: `take(-1)` says `-1 must be positive`.
int64_t ts_iter_limit(double n) {
  if (isnan(n) || n < 0) {
    TsString *s = ts_num_to_str(n);
    char msg[64];
    snprintf(msg, sizeof msg, "%s must be positive", tsi_cstr(s));
    ts_str_drop(s);
    tsi_throw_named("RangeError", msg);
  }
  if (n >= 9.2233720368547758e18) return INT64_MAX;
  return (int64_t)trunc(n);
}

// How many bytes of the slot `ts_iter_next_slot` answers are the element: a
// cursor keeps a word, and an array's slot is its stride.
int64_t tsi_iter_slot_width(const TsIter *it) { return it->source ? 8 : it->items->elem_size; }

void *ts_iter_next_slot(TsIter *it) {
  // Once done, an iterator stays done even if its backing array grows.
  if (it->pos < 0) return NULL;
  if (it->source) {
    iter_clear_current(it);
    if (!it->source->next(it->state, it->pos, &it->current)) {
      it->drained_end = it->pos;
      if (it->source->terminal) it->pos = -1;
      return NULL;
    }
    it->pos++;
    it->has_current = 1;
    return &it->current;
  }
  if (it->pos >= it->items->len) {
    it->drained_end = it->pos;
    it->pos = -1;
    return NULL;
  }
  return it->items->data + it->pos++ * it->items->elem_size;
}

/// Replaces `dst`'s contents with `src`'s, used when building an array
/// literal that contains a spread.
void ts_array_adopt(TsArray *dst, TsArray *src) {
  // A payload moves only between two arrays that free it the same way: one
  // a region holds is the region's, and an inline payload lives inside `src`'s
  // header block, so either case copies instead of stealing the pointer.
  if ((((uint32_t)dst->kind ^ (uint32_t)src->kind) & TS_IN_REGION) || array_uses_inline(src)) {
    if (!((uint32_t)dst->kind & TS_IN_REGION)) {
      if (array_uses_inline(dst)) {
        dst->cap = src->elem_size > 0 && src->elem_size <= TS_ARRAY_INLINE_BYTES
                       ? (int64_t)(TS_ARRAY_INLINE_BYTES / (size_t)src->elem_size)
                       : 0;
        if (dst->cap == 0) dst->data = tsi_no_payload;
      } else {
        tsi_array_payload_free(dst);
        dst->data = tsi_no_payload;
        dst->cap = 0;
      }
    } else {
      dst->data = tsi_no_payload;
      dst->cap = 0;
    }
    dst->len = 0;
    dst->elem_size = src->elem_size;
    if (src->len > dst->cap) grow_to(dst, src->len);
    if (src->len) memcpy(dst->data, src->data, (size_t)(src->len * src->elem_size));
    if (dst->cap > src->len && !((uint32_t)dst->kind & TS_IN_REGION)) {
      memset(dst->data + src->len * src->elem_size, 0, (size_t)((dst->cap - src->len) * src->elem_size));
    }
    dst->len = src->len;
    array_set_eops(dst, src->eops);
    if (!((uint32_t)src->kind & TS_IN_REGION)) tsi_array_payload_free(src);
    src->data = NULL;
    src->len = 0;
    src->cap = 0;
    return;
  }
  if (!((uint32_t)dst->kind & TS_IN_REGION)) tsi_array_payload_free(dst);
  dst->len = src->len;
  dst->cap = src->cap;
  dst->elem_size = src->elem_size;
  dst->data = src->data;
  array_set_eops(dst, src->eops);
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
  TsArray *out = ts_array_new(TS_PTR, s->u16len, &ts_elem_str);
  out->len = 0;
  const char *d = s->data;
  for (int64_t i = 0; i < s->len;) {
    int adv = utf8_adv((unsigned char)d[i]);
    if (i + adv > s->len) adv = 1;
    if (adv == 4) {
      uint32_t cp = tsi_utf8_decode(d + i, 4) - 0x10000;
      uint32_t hi = 0xD800 + (cp >> 10), lo = 0xDC00 + (cp & 0x3FF);
      for (uint32_t half = 0; half < 2; half++) {
        char b[4];
        int n = tsi_utf8_encode(half ? lo : hi, b);
        char *buf = bump((size_t)n + 1);
        memcpy(buf, b, (size_t)n);
        buf[n] = 0;
        TsString *c = tsi_str_alloc(buf, n);
        c->u16len = 1;  // a surrogate half is one code unit
        ts_store_ptr(ts_array_push_slot(out), c);
      }
    } else {
      TsString *c = tsi_str_sub(s, i, i + adv);
      ts_store_ptr(ts_array_push_slot(out), c);
    }
    i += adv;
  }
  return out;
}

/// One entry per Unicode code point, which is what spreading a string or
/// `for...of` over it yields.
TsArray *ts_str_chars(TsString *s) {
  ts_str_flatten(s);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  const char *d = s->data;
  for (int64_t i = 0; i < s->len;) {
    int adv = utf8_adv((unsigned char)d[i]);
    if (i + adv > s->len) adv = 1;
    TsString *c = tsi_str_sub(s, i, i + adv);
    ts_store_ptr(ts_array_push_slot(out), c);
    i += adv;
  }
  return out;
}

// Every entry of `from` written into `into`, which is what `{ ...a, ...b }`
// over two records is. A key in both takes the later value, which is the order
// the standard gives and the order the caller writes the spreads in.
// ------------------------------------------------------- set operations
//
// The seven the 2025 standard adds. Each answers a new set rather than
// changing either of its arguments, and each keeps the order the standard
// gives it, which is not always the receiver's: `intersection` and
// `isDisjointFrom` walk whichever of the two is smaller, so the answer to
// `a.intersection(b)` is in `b`'s order when `b` is the shorter. That is
// observable through `[...s]` and is what node does.
//
// A set holds no value, so `vops` is null and the slot each insert hands back
// is left as it is; the key is what `ts_map_insert` takes a reference to.
static TsMap *set_like(const TsMap *a) {
  return ts_map_new(a->key_kind, a->kops, NULL);
}

static int set_has(TsMap *m, const MapEntry *e) {
  return ts_map_slot(m, e->kn, e->ks) != NULL;
}

static void set_copy(TsMap *out, const TsMap *from) {
  for (int64_t i = 0; i < from->used; i++) {
    if (from->entries[i].live) ts_map_insert(out, from->entries[i].kn, from->entries[i].ks);
  }
}

TsMap *ts_set_union(TsMap *a, TsMap *b) {
  TsMap *out = set_like(a);
  set_copy(out, a);
  if (b) set_copy(out, b);
  return out;
}

TsMap *ts_set_intersection(TsMap *a, TsMap *b) {
  TsMap *out = set_like(a);
  if (!b) return out;
  // The shorter one is walked, which decides the order as well as the work.
  TsMap *walk = a->len <= b->len ? a : b;
  TsMap *ask = walk == a ? b : a;
  for (int64_t i = 0; i < walk->used; i++) {
    MapEntry *e = &walk->entries[i];
    if (e->live && set_has(ask, e)) ts_map_insert(out, e->kn, e->ks);
  }
  return out;
}

TsMap *ts_set_difference(TsMap *a, TsMap *b) {
  TsMap *out = set_like(a);
  for (int64_t i = 0; i < a->used; i++) {
    MapEntry *e = &a->entries[i];
    if (e->live && (!b || !set_has(b, e))) ts_map_insert(out, e->kn, e->ks);
  }
  return out;
}

TsMap *ts_set_symmetric_difference(TsMap *a, TsMap *b) {
  TsMap *out = set_like(a);
  for (int64_t i = 0; i < a->used; i++) {
    MapEntry *e = &a->entries[i];
    if (e->live && (!b || !set_has(b, e))) ts_map_insert(out, e->kn, e->ks);
  }
  if (!b) return out;
  for (int64_t i = 0; i < b->used; i++) {
    MapEntry *e = &b->entries[i];
    if (e->live && !set_has(a, e)) ts_map_insert(out, e->kn, e->ks);
  }
  return out;
}

int32_t ts_set_is_subset_of(TsMap *a, TsMap *b) {
  if (!b || a->len > b->len) return 0;
  for (int64_t i = 0; i < a->used; i++) {
    MapEntry *e = &a->entries[i];
    if (e->live && !set_has(b, e)) return 0;
  }
  return 1;
}

int32_t ts_set_is_superset_of(TsMap *a, TsMap *b) {
  return b ? ts_set_is_subset_of(b, a) : 1;
}

int32_t ts_set_is_disjoint_from(TsMap *a, TsMap *b) {
  if (!b) return 1;
  TsMap *walk = a->len <= b->len ? a : b;
  TsMap *ask = walk == a ? b : a;
  for (int64_t i = 0; i < walk->used; i++) {
    MapEntry *e = &walk->entries[i];
    if (e->live && set_has(ask, e)) return 0;
  }
  return 1;
}

__attribute__((noinline, cold)) static TsMap *dict_symbols_spill(TsMap *m) {
  if (!m->symbols) {
    TsMap *s = ts_map_new(TS_MAP_KEY_OBJ, &ts_elem_symbol, m->vops);
    const uint8_t n = m->inline_sym_len;
    m->inline_sym_len = 0;
    for (uint8_t i = 0; i < n; i++) {
      void *k = m->inline_sym_k[i];
      uint64_t v = m->inline_sym_v[i];
      ts_map_set_value(s, 0, (TsString *)k, v);
      if (elem_needs_rc(&ts_elem_symbol, k)) ts_elem_symbol.drop(k);
      map_value_drop(m->vops, v);
    }
    m->symbols = s;
  }
  return m->symbols;
}

static void dict_set_sym_impl(TsMap *m, void *sym, uint64_t bits) {
  map_ensure_materialized(m);
  if (!m->symbols && map_has_inline(m)) {
    const uint8_t n = m->inline_sym_len;
    for (uint8_t i = 0; i < n; i++) {
      if (m->inline_sym_k[i] == sym) {
        if (m->inline_sym_v[i] == bits) return;
        map_value_dup(m, bits);
        map_mark_traced_word(m, m->vops, bits);
        uint64_t old = m->inline_sym_v[i];
        m->inline_sym_v[i] = bits;
        map_value_drop(m->vops, old);
        return;
      }
    }
    if (n < TS_MAP_INLINE_SYMS) {
      map_value_dup(m, bits);
      map_mark_traced_word(m, m->vops, bits);
      if (elem_needs_rc(&ts_elem_symbol, sym)) ts_elem_symbol.dup(sym);
      m->inline_sym_k[n] = sym;
      m->inline_sym_v[n] = bits;
      m->inline_sym_len = (uint8_t)(n + 1);
      return;
    }
  }
  map_mark_traced_word(m, m->vops, bits);
  ts_map_set_value(dict_symbols_spill(m), 0, (TsString *)sym, bits);
}

static void map_extend_symbols(TsMap *into, TsMap *from) {
  if (!into || !from || into == from) return;
  if (from->inline_sym_len) {
    const int boxes = into->vops && into->vops->any == TSI_ANY_UNKNOWN && from->vops
                      && from->vops->any != TSI_ANY_UNKNOWN && ts_map_values_boxable(from);
    for (uint8_t i = 0, n = from->inline_sym_len; i < n; i++) {
      void *k = from->inline_sym_k[i];
      if (boxes) {
        uint64_t word = ts_map_slot_unknown(from, &from->inline_sym_v[i]);
        dict_set_sym_impl(into, k, word);
        tsi_unknown_ops->drop((void *)(uintptr_t)word);
      } else {
        dict_set_sym_impl(into, k, from->inline_sym_v[i]);
      }
    }
    return;
  }
  if (!from->symbols || from->symbols->len == 0) return;
  TsMap *dst_syms = dict_symbols_spill(into);
  ts_map_extend(dst_syms, from->symbols);
  if (((uint32_t)dst_syms->kind & TS_TRACED) && into->rc > 0) {
    into->kind = (int32_t)((uint32_t)into->kind | TS_TRACED);
  }
}

void ts_map_extend(TsMap *into, TsMap *from) {
  if (!into || !from) return;
  map_note_proto_mutated(into);
  map_ensure_materialized(into);
  if (__builtin_expect(from->view_flags & TS_MAP_VF_VIEW, 0)) {
    if (into != from && into->used == 0 && into->inline_sym_len == 0 && !into->symbols
        && into->key_kind == TS_MAP_KEY_STR && into->vops && into->vops->any == TSI_ANY_UNKNOWN) {
      const TsMapViewOps *ops = from->view_ops;
      if (ops && ops->materialize) ops->materialize(into, from->proto);
      return;
    }
    map_materialize_view(from);
  }
  // A table of one value type read under a name that says `unknown`s, copied
  // into one that holds them: each value goes over as the `unknown` it is
  // read as, where copying the slot would put a bare number among tagged
  // words.
  const int boxes = into != from && into->vops && into->vops->any == TSI_ANY_UNKNOWN && from->vops
                    && from->vops->any != TSI_ANY_UNKNOWN && ts_map_values_boxable(from);
  if (into != from && !boxes && from->poisoned == 0 && into->poisoned == 0
      && into->key_kind == TS_MAP_KEY_STR && from->key_kind == TS_MAP_KEY_STR && from->len > 0) {
    if (into->used == 0) {
      const int32_t need = from->len;
      const TsElemOps *vops = into->vops;
      void (*vdup)(void *) = vops ? vops->dup : NULL;
      const int32_t vany = vops ? vops->any : TSI_ANY_NONE;
      const MapEntry *src = from->entries;
      const int64_t from_used = from->used;
      if (need <= TS_MAP_INLINE && into->index == map_no_index && map_has_inline(into)) {
        if (!map_entries_inline(into)) {
          if (into->entries) map_block_free(into, into->entries, sizeof(MapEntry) * (size_t)into->cap);
          into->cap = TS_MAP_INLINE;
          into->entries = into->inline_entries;
        }
        MapEntry *dst = into->entries;
        int32_t w = 0;
        for (int64_t i = 0; i < from_used; i++) {
          const MapEntry *e = &src[i];
          if (!e->live) continue;
          TsString *ks = e->ks;
          map_str_dup_fast(ks);
          uint64_t val = e->val;
          if (vdup) {
            void *v;
            memcpy(&v, &val, sizeof v);
            if (vany == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(v, vdup);
            else if (elem_needs_rc_any(vany, v)) vdup(v);
          }
          map_mark_traced_word(into, vops, val);
          MapEntry *d = &dst[w++];
          d->kn = 0;
          d->ks = ks;
          d->val = val;
          d->hash = e->hash ? e->hash : (uint32_t)__atomic_load_n(&ks->hash, __ATOMIC_RELAXED);
          d->live = MAP_LIVE;
          d->enumerable = 1;
          d->kept = 0;
        }
        into->used = w;
        into->len = w;
        map_forget_order(into);
        map_extend_symbols(into, from);
        return;
      }
      if (need > into->cap) {
        if (into->entries && !map_entries_inline(into)) {
          map_block_free(into, into->entries, sizeof(MapEntry) * (size_t)into->cap);
        }
        if (need <= TS_MAP_INLINE && map_has_inline(into)) {
          into->cap = TS_MAP_INLINE;
          into->entries = into->inline_entries;
        } else {
          int64_t cap = TS_MAP_FIRST;
          while (cap < need) cap *= 2;
          into->cap = (int32_t)cap;
          into->entries = map_block(into, sizeof(MapEntry) * (size_t)cap);
        }
      }
      int64_t want_idx = 8;
      while (want_idx < (int64_t)need * 2) want_idx *= 2;
      if (into->index == map_no_index || want_idx > into->index_cap) {
        if (into->index != map_no_index) {
          map_block_free(into, into->index, sizeof *into->index * (size_t)into->index_cap);
        }
        into->index_cap = (int32_t)want_idx;
        into->index = map_block(into, sizeof *into->index * (size_t)want_idx);
      }
      memset(into->index, 0, sizeof *into->index * (size_t)into->index_cap);
      const uint64_t mask = (uint64_t)(into->index_cap - 1);
      MapEntry *dst = into->entries;
      uint32_t *idx = into->index;
      int32_t w = 0;
      for (int64_t i = 0; i < from_used; i++) {
        const MapEntry *e = &src[i];
        if (!e->live) continue;
        TsString *ks = e->ks;
        map_str_dup_fast(ks);
        uint64_t val = e->val;
        if (vdup) {
          void *v;
          memcpy(&v, &val, sizeof v);
          if (vany == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(v, vdup);
          else if (elem_needs_rc_any(vany, v)) vdup(v);
        }
        map_mark_traced_word(into, vops, val);
        uint32_t h = e->hash ? e->hash : str_hash(ks);
        MapEntry *d = &dst[w];
        d->kn = 0;
        d->ks = ks;
        d->val = val;
        d->hash = h;
        d->live = MAP_LIVE;
        d->enumerable = 1;
        d->kept = 0;
        uint64_t slot = h & mask;
        while (idx[slot]) slot = (slot + 1) & mask;
        idx[slot] = (uint32_t)(w + 1);
        w++;
      }
      into->used = w;
      into->len = w;
      map_forget_order(into);
      map_extend_symbols(into, from);
      return;
    }
    const TsElemOps *vops = into->vops;
    void (*vdup)(void *) = vops ? vops->dup : NULL;
    const int32_t vany = vops ? vops->any : TSI_ANY_NONE;
    for (int64_t i = 0; i < from->used; i++) {
      const MapEntry *e = &from->entries[i];
      if (!e->live) continue;
      uint64_t val = e->val;
      TsString *ks = e->ks;
      if (into->index == map_no_index) {
        MapEntry *found = map_find_str_linear(into, ks);
        if (found) {
          if (found->val == val) continue;
          if (vdup) {
            void *v;
            memcpy(&v, &val, sizeof v);
            if (vany == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(v, vdup);
            else if (elem_needs_rc_any(vany, v)) vdup(v);
          }
          map_mark_traced_word(into, vops, val);
          *map_replace(into, found) = val;
          continue;
        }
        if (vdup) {
          void *v;
          memcpy(&v, &val, sizeof v);
          if (vany == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(v, vdup);
          else if (elem_needs_rc_any(vany, v)) vdup(v);
        }
        map_mark_traced_word(into, vops, val);
        if (map_has_inline(into) && into->used < TS_MAP_INLINE) {
          map_str_dup_fast(ks);
          MapEntry *d = &into->entries[into->used++];
          d->kn = 0;
          d->ks = ks;
          d->val = val;
          d->hash = e->hash ? e->hash : (uint32_t)__atomic_load_n(&ks->hash, __ATOMIC_RELAXED);
          d->live = MAP_LIVE;
          d->enumerable = 1;
          d->kept = 0;
          into->len++;
          continue;
        }
        uint32_t h = e->hash ? e->hash : str_hash(ks);
        *map_append(into, h, 0, ks) = val;
        continue;
      }
      uint32_t h = e->hash ? e->hash : str_hash(ks);
      MapEntry *found = map_find_str(into, h, ks);
      if (found && found->val == val) continue;
      if (vdup) {
        void *v;
        memcpy(&v, &val, sizeof v);
        if (vany == TSI_ANY_UNKNOWN) elem_dup_unknown_fast(v, vdup);
        else if (elem_needs_rc_any(vany, v)) vdup(v);
      }
      map_mark_traced_word(into, vops, val);
      uint64_t *slot = found ? map_replace(into, found) : map_append(into, h, 0, ks);
      *slot = val;
    }
    map_extend_symbols(into, from);
    return;
  }
  for (int64_t i = 0; i < from->used; i++) {
    if (!from->entries[i].live) continue;
    MapEntry *e = &from->entries[i];
    // A spread copies the document's value as node does, and it is no more
    // the declared type in the copy than it was in the source.
    if (e->live == MAP_POISONED) {
      ts_map_poison_str(into, e->ks, ts_load_ptr((const char *)&e->val));
      continue;
    }
    if (boxes) {
      uint64_t word = ts_map_slot_unknown(from, &e->val);
      ts_map_set_value(into, e->kn, e->ks, word);
      tsi_unknown_ops->drop((void *)(uintptr_t)word);
      continue;
    }
    // Snapshot before mutation: into and from may be the same table, and
    // replacing an entry releases and clears its previous value.
    uint64_t value = e->val;
    ts_map_set_value(into, e->kn, e->ks, value);
  }
  map_extend_symbols(into, from);
}

// A record's values as `unknown`s, for a reader that knows the table only as
// a record of them. One that holds them answers what `ts_record_values`
// does; one of another value type, held under the wider name, has each value
// read out as the `unknown` it is.
TsArray *ts_record_values_unknown(TsMap *m) {
  map_ensure_materialized(m);
  if (m->property_get && !(m->view_flags & TS_MAP_VF_GLOBAL) && !ts_map_values_boxable(m)) {
    TsArray *keys = ts_record_keys(m);
    TsArray *out = ts_array_new(TS_PTR, 0, tsi_unknown_ops);
    for (int64_t i = 0; i < keys->len; i++) {
      TsString *key = ts_load_ptr(keys->data + i * TS_PTR);
      void *val = m->property_get(m, key, 1);
      ts_store_ptr(ts_array_push_slot(out), val);
    }
    ts_array_drop(keys);
    return out;
  }
  TsArray *held = ts_record_values(m);
  if (!m->vops || m->vops->any == TSI_ANY_UNKNOWN) return held;
  // By the table's own operations and not the listing's: a table holds every
  // number as a double whatever its listing says of its slots.
  TsArray *out = ts_array_new(TS_PTR, 0, tsi_unknown_ops);
  for (int64_t i = 0; i < held->len; i++) {
    uint64_t slot = 0;
    memcpy(&slot, held->data + i * held->elem_size, (size_t)held->elem_size);
    uint64_t word = ts_map_slot_unknown(m, &slot);
    ts_store_ptr(ts_array_push_slot(out), (void *)(uintptr_t)word);
  }
  ts_array_drop(held);
  return out;
}

// A table of `unknown`s read at a record of strings, numbers or booleans:
// every value is checked to be one, and where each is, its slot is
// rewritten in place and the table takes that type's operations. The names
// that say `unknown` keep reading the same table by asking it what it holds,
// so a key deleted through one is gone through every other. Zero, with
// nothing changed, where a value is not one; the caller then copies, and the
// copy stops on that value by name.
int32_t ts_map_narrow_values(TsMap *m, const TsElemOps *to) {
  map_ensure_materialized(m);
  if (m->vops == to) return 1;
  if (!m->vops || m->vops->any != TSI_ANY_UNKNOWN || !to) return 0;
  if (m->inline_sym_len != 0 || (m->symbols && m->symbols->len > 0)) return 0;
  int want;
  switch (to->any) {
    case TSI_ANY_STR: want = TSI_UNK_STR; break;
    case TSI_ANY_F64: want = TSI_UNK_NUM; break;
    case TSI_ANY_BOOL: want = TSI_UNK_BOOL; break;
    default: return 0;
  }
  for (int64_t i = 0; i < m->used; i++) {
    const MapEntry *e = &m->entries[i];
    if (!e->live) continue;
    void *value = ts_load_ptr((const char *)&e->val);
    const uintptr_t bits = (uintptr_t)value;
    const int slot = value && value != tsi_null ? tsi_unknown_slot[bits & 7] : TSI_UNK_NULL;
    if (slot != want) return 0;
  }
  map_note_proto_mutated(m);
  for (int64_t i = 0; i < m->used; i++) {
    MapEntry *e = &m->entries[i];
    if (!e->live) continue;
    void *value = ts_load_ptr((const char *)&e->val);
    void *bare = (void *)((uintptr_t)value & ~(uintptr_t)7);
    switch (to->any) {
      // The reference the tagged word held is the string's own, and it
      // stays with the bare pointer.
      case TSI_ANY_STR: e->val = 0; ts_store_ptr((char *)&e->val, bare); break;
      case TSI_ANY_F64: {
        const double held = tsi_num_get(value);
        uint64_t number;
        memcpy(&number, &held, sizeof number);
        tsi_unknown_ops->drop(value);
        e->val = number;
        break;
      }
      default: e->val = bare == tsi_unknown_true; break;
    }
  }
  m->vops = to;
  if (m->symbols) m->symbols->vops = to;
  return 1;
}

// `record[key] = value` through a name that says the record holds `unknown`s.
//
// The table may be one of another value type, and what goes into its slot
// has to be that: a number where it holds numbers. TypeScript lets the
// wider name store anything and node stores it; here a value the table
// cannot hold stops the program, the alternative being a slot the table's
// own readers would misread.
static uint64_t map_unbox_unknown_value(const TsElemOps *ops, void *value) {
  const int32_t any = ops ? ops->any : TSI_ANY_NONE;
  const uintptr_t bits = (uintptr_t)value;
  void *bare = (void *)(bits & ~(uintptr_t)7);
  const int slot = value && value != tsi_null ? tsi_unknown_slot[bits & 7] : TSI_UNK_NULL;
  uint64_t stored = 0;
  int fits = 0;
  switch (any) {
    case TSI_ANY_OPT_NUM:
      if (slot == TSI_UNK_NULL) {
        stored = value ? TS_OPT_NUM_NULL : TS_OPT_NUM_UNDEF;
        fits = 1;
        break;
      }
      [[fallthrough]];
    // A table holds every number as a double, whichever of the two its
    // operations say.
    case TSI_ANY_F64:
    case TSI_ANY_INT:
      if (slot == TSI_UNK_NUM) {
        const double number = tsi_num_get(value);
        memcpy(&stored, &number, sizeof stored);
        fits = 1;
      }
      break;
    case TSI_ANY_BOOL:
      if (slot == TSI_UNK_BOOL) {
        stored = bare == tsi_unknown_true;
        fits = 1;
      }
      break;
    case TSI_ANY_STR:
      if (slot == TSI_UNK_STR) {
        stored = (uint64_t)(uintptr_t)bare;
        fits = 1;
      }
      break;
    case TSI_ANY_ARR:
      if (slot == TSI_UNK_ARR) {
        stored = (uint64_t)(uintptr_t)bare;
        fits = 1;
      }
      break;
    case TSI_ANY_REC:
      if (slot == TSI_UNK_REC) {
        stored = (uint64_t)(uintptr_t)bare;
        fits = 1;
      }
      break;
    case TSI_ANY_DESC:
      if (slot == TSI_UNK_NULL) {
        stored = (uint64_t)(uintptr_t)value;
        fits = 1;
      } else if (slot == TSI_UNK_DESC) {
        int64_t id = 0;
        void *inner = NULL;
        tsi_desc_unpack(bare, &id, &inner);
        if (ops->desc >= 0 && tsi_desc_assignable(id, ops->desc)) {
          stored = (uint64_t)(uintptr_t)inner;
          fits = 1;
        }
      }
      break;
    default: break;
  }
  if (!fits) {
    tsi_throw_named("TypeError",
                    "this record holds values of one type under a name that takes any, and "
                    "the value stored through that name is not of that type");
  }
  return stored;
}

void ts_map_set_str_unknown(TsMap *m, TsString *key, void *value) {
  const TsElemOps *ops = m->vops;
  const int32_t any = ops ? ops->any : TSI_ANY_NONE;
  if (any == TSI_ANY_UNKNOWN) {
    ts_map_set_str(m, key, (uint64_t)(uintptr_t)value);
    return;
  }
  uint64_t stored = map_unbox_unknown_value(ops, value);
  ts_map_set_str(m, key, stored);
}

uint64_t *ts_dict_get_sym(TsMap *m, void *sym) {
  if (!m) return NULL;
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    const TsMapViewOps *ops = m->view_ops;
    if (!ops || !ops->has_sym || !ops->has_sym(m->proto, sym)) return NULL;
    map_materialize_view(m);
  }
  if (!m->symbols) {
    for (uint8_t i = 0, n = m->inline_sym_len; i < n; i++) {
      if (m->inline_sym_k[i] == sym) return &m->inline_sym_v[i];
    }
    return NULL;
  }
  return ts_map_slot(m->symbols, 0, (TsString *)sym);
}

void ts_dict_set_sym(TsMap *m, void *sym, uint64_t bits) {
  if (!m) return;
  dict_set_sym_impl(m, sym, bits);
}

void ts_dict_set_sym_unknown(TsMap *m, void *sym, void *value) {
  if (!m) return;
  const TsElemOps *ops = m->vops;
  const int32_t any = ops ? ops->any : TSI_ANY_NONE;
  const uint64_t stored = any == TSI_ANY_UNKNOWN ? (uint64_t)(uintptr_t)value
                                                 : map_unbox_unknown_value(ops, value);
  dict_set_sym_impl(m, sym, stored);
}

int32_t ts_dict_has_sym(TsMap *m, void *sym) {
  if (!m) return 0;
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    const TsMapViewOps *ops = m->view_ops;
    return (ops && ops->has_sym && ops->has_sym(m->proto, sym)) ? 1 : 0;
  }
  if (!m->symbols) {
    for (uint8_t i = 0, n = m->inline_sym_len; i < n; i++) {
      if (m->inline_sym_k[i] == sym) return 1;
    }
    return 0;
  }
  return ts_map_slot(m->symbols, 0, (TsString *)sym) != NULL;
}

int32_t ts_dict_del_sym(TsMap *m, void *sym) {
  if (!m) return 0;
  if (__builtin_expect(m->view_flags & TS_MAP_VF_VIEW, 0)) {
    const TsMapViewOps *ops = m->view_ops;
    if (!ops || !ops->has_sym || !ops->has_sym(m->proto, sym)) return 0;
    map_materialize_view(m);
  }
  if (!m->symbols) {
    const uint8_t n = m->inline_sym_len;
    for (uint8_t i = 0; i < n; i++) {
      if (m->inline_sym_k[i] == sym) {
        void *k = m->inline_sym_k[i];
        uint64_t v = m->inline_sym_v[i];
        for (uint8_t j = (uint8_t)(i + 1); j < n; j++) {
          m->inline_sym_k[j - 1] = m->inline_sym_k[j];
          m->inline_sym_v[j - 1] = m->inline_sym_v[j];
        }
        m->inline_sym_len = (uint8_t)(n - 1);
        if (elem_needs_rc(&ts_elem_symbol, k)) ts_elem_symbol.drop(k);
        map_value_drop(m->vops, v);
        return 1;
      }
    }
    return 0;
  }
  return ts_map_delete(m->symbols, 0, (TsString *)sym);
}

TsArray *ts_dict_own_symbols(TsMap *m) {
  if (!m) return ts_array_new(TS_PTR, 0, &ts_elem_symbol);
  map_ensure_materialized(m);
  if (!m->symbols) {
    const uint8_t n = m->inline_sym_len;
    TsArray *out = ts_array_new(TS_PTR, (int64_t)n, &ts_elem_symbol);
    for (uint8_t i = 0; i < n; i++) {
      void *k = m->inline_sym_k[i];
      if (elem_needs_rc(&ts_elem_symbol, k)) ts_elem_symbol.dup(k);
      ts_store_ptr(out->data + (int64_t)i * TS_PTR, k);
    }
    return out;
  }
  if (m->symbols->len == 0) return ts_array_new(TS_PTR, 0, &ts_elem_symbol);
  return map_keys(m->symbols, 1);
}
