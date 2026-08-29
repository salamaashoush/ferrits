// Arrays, Map, Set and the iterators the three of them hand back.
#include "rt.h"

#include <unistd.h>
#include "collections.h"
#include "text.h"

// ----------------------------------------------------------------- arrays

TsArray *ts_array_new(int64_t elem_size, int64_t len, const TsElemOps *eops) {
  // The header stays on the general allocator rather than the bump chunks.
  // Recycling it through a size class is faster on a workload that churns
  // small arrays (300k three-element arrays: 9 ms against 13 ms), and slower
  // on one that keeps a single large one (`03_array_write`: 4 ms against 2 ms,
  // reproducibly, with the emitted code identical either way). Header reuse
  // belongs with Perceus's reuse analysis, where the allocator can be measured
  // as a whole rather than one object at a time.
  TsArray *a = tsi_xalloc_k(sizeof(TsArray), TS_K_ARRAY_HDR);
  a->rc = 1;
  a->kind = TS_OBJ_ARRAY;
  a->len = len;
  a->cap = len < 8 ? 8 : len;
  a->elem_size = elem_size;
  // The payload has to arrive zeroed: a slot past `len` is read as a hole and
  // a counted one is released, and neither survives reading uninitialised
  // memory. It also comes from malloc rather than the bump chunks, so a large
  // one goes back to the OS instead of pinning a chunk.
  a->data = tsi_xalloc_k((size_t)(a->cap * elem_size), TS_K_ARRAY_DATA);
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
  tsi_stat_release((size_t)(a->cap * a->elem_size));
#ifdef TS_RC_CHECK
  memset(a->data, TS_POISON, (size_t)(a->cap * a->elem_size));
#endif
  free(a->data);
  a->data = NULL;
  tsi_stat_release(sizeof(TsArray));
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
static void grow_to(TsArray *a, int64_t cap) {
  int64_t n = a->cap ? a->cap : 8;
  while (n < cap) n *= 2;
  size_t carried = (size_t)(a->cap * a->elem_size);
  char *d = realloc(a->data, (size_t)(n * a->elem_size));
  if (!d) trap("out of memory");
  tsi_stat_req_k((size_t)((n - a->cap) * a->elem_size), TS_K_ARRAY_DATA);
  tsi_stat_reserve((size_t)((n - a->cap) * a->elem_size));
  memset(d + a->cap * a->elem_size, 0, (size_t)((n - a->cap) * a->elem_size));
  claim_pages(d, carried);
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
  if (a->len == 0) return ts_str_new_lit("");
  const char *sd = ts_str_flatten(sep);
  int64_t gaps = a->len - 1;

  if (kind == K_STR) {
    int64_t total = gaps * sep->len, u16 = gaps * sep->u16len;
    for (int64_t i = 0; i < a->len; i++) {
      const TsString *e = ts_load_ptr(a->data + i * a->elem_size);
      total += e->len;
      u16 += e->u16len;
    }
    char *buf = tsi_bump_k((size_t)total + 1, TS_K_STR_DATA);
    char *o = buf;
    for (int64_t i = 0; i < a->len; i++) {
      if (i) o = tsi_copy_small(o, sd, (size_t)sep->len);
      TsString *e = ts_load_ptr(a->data + i * a->elem_size);
      o = tsi_copy_small(o, ts_str_flatten(e), (size_t)e->len);
    }
    *o = 0;
    return tsi_str_known(buf, total, u16);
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

TsArray *ts_array_slice(TsArray *a, double from, double to, int32_t has_to) {
  int64_t f = tsi_clamp_index(from, a->len);
  int64_t t = has_to ? tsi_clamp_index(to, a->len) : a->len;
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

static int32_t sort_kind;
static TsClosureRef sort_cmp;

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

void tsi_map_persist(TsMap *m) { m->rc = TS_RC_PERSISTENT; }

TsMap *ts_map_new(int32_t key_is_string, const TsElemOps *vops) {
  TsMap *m = tsi_xalloc_k(sizeof(TsMap), TS_K_MAP);
  m->rc = 1;
  m->kind = TS_OBJ_MAP;
  m->key_is_string = key_is_string;
  m->vops = vops;
  m->cap = 8;
  m->entries = tsi_xalloc_k(sizeof(MapEntry) * (size_t)m->cap, TS_K_MAP);
  m->index_cap = 16;
  m->index = tsi_xalloc_k(sizeof(int64_t) * (size_t)m->index_cap, TS_K_MAP);
  return m;
}

static void map_reindex(TsMap *m, int64_t new_cap) {
  tsi_stat_release(sizeof(int64_t) * (size_t)m->index_cap);
  free(m->index);
  m->index_cap = new_cap;
  m->index = tsi_xalloc_k(sizeof(int64_t) * (size_t)new_cap, TS_K_MAP);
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
      tsi_stat_req_k(sizeof(MapEntry) * (size_t)m->cap / 2, TS_K_MAP);
      tsi_stat_reserve(sizeof(MapEntry) * (size_t)m->cap / 2);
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
  tsi_stat_release(sizeof(MapEntry) * (size_t)m->cap);
  tsi_stat_release(sizeof(int64_t) * (size_t)m->index_cap);
  free(m->entries);
  free(m->index);
  m->entries = NULL;
  m->index = NULL;
  tsi_stat_release(sizeof(TsMap));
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
    int64_t at = tsi_find_sub(d, s->len, sd, sep->len, i);
    if (at < 0) break;
    TsString *piece = tsi_str_sub(s, start, at);
    memcpy(ts_array_push_slot(out), &piece, 8);
    i = at + sep->len;
    start = i;
  }
  TsString *last = tsi_str_sub(s, start, s->len);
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
  return tsi_str_alloc(b, n);
}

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
  TsIter *it = tsi_bump_k(sizeof(TsIter), TS_K_MISC);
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
  tsi_bump_free(it, sizeof(TsIter));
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
  tsi_stat_release((size_t)(dst->cap * dst->elem_size));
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
        memcpy(ts_array_push_slot(out), &c, 8);
      }
    } else {
      TsString *c = tsi_str_sub(s, i, i + adv);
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
    TsString *c = tsi_str_sub(s, i, i + adv);
    memcpy(ts_array_push_slot(out), &c, 8);
    i += adv;
  }
  return out;
}
