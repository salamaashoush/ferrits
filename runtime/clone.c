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

void *ts_clone_memo_new(void) {
  TsCloneMemo *m = bump(sizeof(TsCloneMemo));
  memset(m, 0, sizeof *m);
  m->keys = m->ik;
  m->vals = m->iv;
  m->cap = MEMO_INLINE;
  return m;
}

void ts_clone_memo_drop(void *p) {
  TsCloneMemo *m = p;
  if (!m) return;
  if (m->keys != m->ik) {
    free(m->keys);
    free(m->vals);
  }
  tsi_bump_free(m, sizeof(TsCloneMemo));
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
void *ts_clone_value(void *p, TsCloneFn f) {
  void *memo = ts_clone_memo_new();
  void *out = f(p, memo);
  ts_clone_memo_drop(memo);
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
