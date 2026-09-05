// The copy a message is, and the memo that makes it a structured clone.
//
// `postMessage` clones, so a sender that keeps its value sees an unchanged one
// and the two threads share no counted object. The *walk* is not here: the
// compiler knows every field of every layout and its type, so the emitter
// writes one function per layout and this holds only the part no layout
// decides.
//
// That part is the memo, and it is what separates a structured clone from a
// deep copy. Two fields holding one object clone to two fields holding one
// copy, and an object that reaches itself terminates rather than recursing
// until the stack runs out. Node's algorithm keeps the same map for the same
// two reasons, and `structuredClone` goes through these functions rather than
// a second path so that the two cannot disagree.
//
// A copy is made on the sending thread with a thread-local count and freed on
// the receiving one. That is the case `core.c` already describes: a chunk is
// never unmapped, so a block allocated on one thread and freed on another
// simply joins the freeing thread's list. Nothing counts it concurrently,
// because the sender hands over its only reference and never names the copy
// again.
#include "arraybuffer.h"
#include "collections.h"
#include "rt.h"
#include "text.h"

#include <string.h>

// Every clone function has this shape, the emitted ones and the four here
// alike, so a field's clone is a call through one type whatever the field is.
// Declared as a function pointer rather than a `void *` because C has no
// portable cast between the two and `-Wpedantic` is on.
typedef void *(*TsCloneFn)(void *, void *);

// The source pointers already copied, and what each became.
//
// Open addressed, and sixteen entries inline: a message is a handful of
// objects and the common case should not reach the allocator at all. The
// table grows into `malloc` past that, which is what a `structuredClone` of a
// large graph needs.
#define MEMO_INLINE 16

typedef struct TsCloneMemo {
  void **keys;
  void **vals;
  size_t cap;  // a power of two
  size_t n;
  void *ik[MEMO_INLINE];
  void *iv[MEMO_INLINE];
} TsCloneMemo;

// A pointer's low bits are the allocator's grain and carry nothing, so they
// are shifted off before the multiply spreads what is left across the word.
static size_t memo_slot(void **keys, size_t cap, void *k) {
  size_t i = (size_t)((((uintptr_t)k >> 4) * 0x9E3779B97F4A7C15ull) >> 40) & (cap - 1);
  while (keys[i] && keys[i] != k) i = (i + 1) & (cap - 1);
  return i;
}

// On the caller's stack rather than the allocator's, and only the keys are
// zeroed.
//
// A clone of a two-field record is nine nanoseconds and an allocation and a
// free of three hundred bytes was most of it: the memo is the same size
// whatever is being copied, so the smallest message paid the most for it. A
// value slot is read only where its key is set, so the other half of the table
// does not have to arrive zeroed either.
static void memo_init(TsCloneMemo *m) {
  m->keys = m->ik;
  m->vals = m->iv;
  m->cap = MEMO_INLINE;
  m->n = 0;
  memset(m->ik, 0, sizeof m->ik);
}

// Every copy the memo holds is owned by the value it was put into, except a
// transferred buffer, which the walk found there rather than making. Nothing
// is released here for that reason: a memo is a map from source to copy and
// owns neither side. What goes back is the table itself, where it grew past
// what the stack holds.
static void memo_free(TsCloneMemo *m) {
  if (m->keys != m->ik) {
    free(m->keys);
    free(m->vals);
  }
}

void *ts_clone_find(void *p, void *key) {
  TsCloneMemo *m = p;
  if (!m || !key) return NULL;
  size_t i = memo_slot(m->keys, m->cap, key);
  return m->keys[i] ? m->vals[i] : NULL;
}

static int memo_grow(TsCloneMemo *m) {
  size_t cap = m->cap * 2;
  void **keys = calloc(cap, sizeof *keys);
  void **vals = calloc(cap, sizeof *vals);
  if (!keys || !vals) {
    free(keys);
    free(vals);
    return 0;
  }
  for (size_t i = 0; i < m->cap; i++) {
    if (!m->keys[i]) continue;
    size_t j = memo_slot(keys, cap, m->keys[i]);
    keys[j] = m->keys[i];
    vals[j] = m->vals[i];
  }
  if (m->keys != m->ik) {
    free(m->keys);
    free(m->vals);
  }
  m->keys = keys;
  m->vals = vals;
  m->cap = cap;
  return 1;
}

void ts_clone_add(void *p, void *key, void *val) {
  TsCloneMemo *m = p;
  if (!m || !key) return;
  // Three quarters full. Past that the probe runs long enough to cost more
  // than the rehash, which is the usual place to put the line.
  if (m->n * 4 >= m->cap * 3 && !memo_grow(m)) return;
  size_t i = memo_slot(m->keys, m->cap, key);
  if (!m->keys[i]) m->n++;
  m->keys[i] = key;
  m->vals[i] = val;
}

// A string is shared rather than copied, which is the decision
// `NEXT-CONCURRENCY.md` records: it is immutable, so the second one node's
// clone would have made is one no program can tell from this. It needs no memo
// entry either, since identity of a string is its bytes.
//
// Null and the `null` singleton both fall out: `tsi_rc_share` and `ts_str_dup`
// leave a persistent count alone, and the singleton is one.
void *ts_clone_str(void *s, void *memo) {
  (void)memo;
  if (!s) return s;
  ts_share_str(s);
  ts_str_dup(s);
  return s;
}

// The one entry a caller outside this file uses: the memo lives for the call
// and the copy belongs to whoever asked.
void *ts_clone_value_with(void *p, TsCloneFn f, void *transfers);

void *ts_clone_value(void *p, TsCloneFn f) { return ts_clone_value_with(p, f, NULL); }

// The same with a transfer list, which is a *move* under another name and is
// the memo's own mechanism rather than a second one.
//
// A buffer in the list is handed over before the walk starts and filed under
// itself, so wherever the value reaches it the walk finds the moved buffer and
// copies nothing. The sender is left with the detached buffer a transfer
// always leaves, which is what makes `byteLength` zero there afterwards.
//
// A buffer the value never reaches is detached anyway, which is node's answer
// too: the list says what to take, not what to look for.
void *ts_clone_value_with(void *p, TsCloneFn f, void *transfers) {
  TsCloneMemo on_stack;
  memo_init(&on_stack);
  void *memo = &on_stack;
  TsArray *list = transfers;
  if (list) {
    for (int64_t i = 0; i < list->len; i++) {
      TsBuffer *b = ts_load_ptr(list->data + i * list->elem_size);
      if (!b) continue;
      ts_clone_add(memo, b, tsi_buffer_hand_over(b));
    }
  }
  void *out = f(p, memo);
  // The reference the hand-over made, given back once the walk is done with
  // it. A copy the walk *made* is owned by the slot it went into and there is
  // nothing here to release; a buffer moved in before the walk started is
  // owned by nobody until the walk finds it, which is why this one is. Where
  // the value never reached it, this is its last reference and the bytes go,
  // which is what a transfer of something the message does not carry means.
  if (list) {
    for (int64_t i = 0; i < list->len; i++) {
      TsBuffer *b = ts_load_ptr(list->data + i * list->elem_size);
      if (!b) continue;
      void *moved = ts_clone_find(memo, b);
      if (moved) ts_buffer_drop(moved);
    }
  }
  memo_free(&on_stack);
  return out;
}

// An array whose elements own nothing: the payload is bytes and the copy is a
// `memcpy` however wide an element is.
void *ts_clone_plain(void *p, void *memo) {
  TsArray *a = p;
  if (!a) return NULL;
  void *hit = ts_clone_find(memo, a);
  if (hit) {
    ts_array_dup(hit);
    return hit;
  }
  TsArray *d = ts_array_new(a->elem_size, a->len, a->eops);
  ts_clone_add(memo, a, d);
  if (a->len > 0) memcpy(d->data, a->data, (size_t)(a->len * a->elem_size));
  return d;
}

// An array of strings, which is the plain copy with each element shared.
void *ts_clone_strs(void *p, void *memo) {
  TsArray *a = p;
  if (!a) return NULL;
  void *hit = ts_clone_find(memo, a);
  if (hit) {
    ts_array_dup(hit);
    return hit;
  }
  TsArray *d = ts_array_new(a->elem_size, a->len, a->eops);
  ts_clone_add(memo, a, d);
  for (int64_t i = 0; i < a->len; i++) {
    void *e = ts_load_ptr(a->data + i * a->elem_size);
    ts_store_ptr(d->data + i * d->elem_size, ts_clone_str(e, memo));
  }
  return d;
}

// An array whose elements are themselves cloned, one call each. The array goes
// into the memo before the elements do, so an array reaching itself finds the
// copy rather than making a second one.
void *ts_clone_elems(void *p, void *memo, TsCloneFn f) {
  TsArray *a = p;
  if (!a) return NULL;
  void *hit = ts_clone_find(memo, a);
  if (hit) {
    ts_array_dup(hit);
    return hit;
  }
  TsArray *d = ts_array_new(a->elem_size, a->len, a->eops);
  ts_clone_add(memo, a, d);
  for (int64_t i = 0; i < a->len; i++) {
    void *e = ts_load_ptr(a->data + i * a->elem_size);
    ts_store_ptr(d->data + i * d->elem_size, f(e, memo));
  }
  return d;
}

// The bytes an `ArrayBuffer` holds, copied. Node's clone of one is a second
// buffer with the same bytes, and a view over the original keeps reading the
// original.
void *ts_clone_buffer(void *p, void *memo) {
  TsBuffer *b = p;
  if (!b) return NULL;
  void *hit = ts_clone_find(memo, b);
  if (hit) {
    ts_buffer_dup(hit);
    return hit;
  }
  TsBuffer *d = ts_buffer_new((double)b->len, (double)b->max_len, b->resizable);
  ts_clone_add(memo, b, d);
  if (b->len > 0 && b->data) memcpy(d->data, b->data, (size_t)b->len);
  return d;
}

// A `SharedArrayBuffer` is the one thing here that crosses without being
// copied, and it is the one that may: its bytes are what both threads are
// meant to read and its count is atomic for exactly this. Copying one would
// be the opposite of what the program asked for.
void *ts_clone_shared(void *p, void *memo) {
  (void)memo;
  if (p) ts_buffer_dup(p);
  return p;
}

// A `Map` or a `Record`, key by key. `key` is null where the key is a number,
// which is its own word, and `val` is null where the value is: a
// `Map<string, number>` has no counted value and its slot is eight bytes the
// copy carries over.
//
// `ts_map_insert` takes a reference on the key of its own, so the one the
// walk just made is one too many and goes straight back.
void *ts_clone_map(void *p, void *memo, TsCloneFn key, TsCloneFn val) {
  TsMap *m = p;
  if (!m) return NULL;
  void *hit = ts_clone_find(memo, m);
  if (hit) {
    ts_map_dup(hit);
    return hit;
  }
  TsMap *d = tsi_map_like(m);
  ts_clone_add(memo, m, d);
  for (int64_t i = 0, n = tsi_map_slots(m); i < n; i++) {
    double kn;
    void *ks;
    void *v;
    if (!tsi_map_entry(m, i, &kn, &ks, &v)) continue;
    void *nk = key ? key(ks, memo) : ks;
    uint64_t *slot = ts_map_insert(d, kn, nk);
    if (key) tsi_map_key_drop(d, nk);
    void *nv = val ? val(v, memo) : v;
    memcpy(slot, &nv, 8);
  }
  return d;
}

// A `Set`, which is the same table with no value at all: the slot each insert
// hands back is left as it is, exactly as `set_like` in `collections.c` does.
void *ts_clone_set(void *p, void *memo, TsCloneFn key) {
  TsMap *m = p;
  if (!m) return NULL;
  void *hit = ts_clone_find(memo, m);
  if (hit) {
    ts_map_dup(hit);
    return hit;
  }
  TsMap *d = tsi_map_like(m);
  ts_clone_add(memo, m, d);
  for (int64_t i = 0, n = tsi_map_slots(m); i < n; i++) {
    double kn;
    void *ks;
    void *v;
    if (!tsi_map_entry(m, i, &kn, &ks, &v)) continue;
    void *nk = key ? key(ks, memo) : ks;
    ts_map_insert(d, kn, nk);
    if (key) tsi_map_key_drop(d, nk);
  }
  return d;
}
