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
#include "bigint.h"
#include "blob.h"
#include "clone.h"
#include "collections.h"
#include "date.h"
#include "except.h"
#include "regexp.h"
#include "rt.h"
#include <pthread.h>
#include "text.h"

#include <stdio.h>
#include <string.h>

int32_t ts_published_head(void *p);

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
  // Whether the strings and bigints this copy carries have to become shared.
  //
  // A `postMessage` hands its copy to another thread, so every immutable value
  // inside it is held by two threads from that moment and its count has to be
  // atomic. `structuredClone` hands its copy back to the caller, on the thread
  // that asked, so nothing about it is shared and a thread-local count is the
  // truth. The difference is worth four times the walk over a `string[]`: a
  // shared count makes both the dup here and the release at the other end a
  // locked read-modify-write, and neither is needed for a copy that stays put.
  //
  // A value that is later sent does get shared, by the send.
  int32_t share;
  // Why a value in the walk cannot be copied, where one could not: a
  // described box whose type has no walk, met under an `unknown`. The walk
  // carries on with `undefined` in its place and the entry point throws once
  // it is over, because an emitted walk is `nounwind` and a throw from inside
  // one would end the program rather than reach a `catch`.
  const char *refused;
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
static void memo_init(TsCloneMemo *m, int32_t share) {
  m->keys = m->ik;
  m->vals = m->iv;
  m->cap = MEMO_INLINE;
  m->n = 0;
  m->share = share;
  m->refused = NULL;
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
// A function reached by a copy, which node's structured clone refuses.
void *ts_clone_function(void *p, void *memo) {
  if (p && !((TsCloneMemo *)memo)->refused) ((TsCloneMemo *)memo)->refused = "a function could not be cloned";
  return NULL;
}

void *ts_clone_str(void *s, void *memo) {
  if (!s) return s;
  if (((const TsCloneMemo *)memo)->share) ts_share_str(s);
  ts_str_dup(s);
  return s;
}

// Where the memo keeps how long a view was before its buffer was transferred:
// under the view's own address with the low bit set, which no object's is.
static void *view_length_key(TsArray *a) { return (char *)a + 1; }

// A `boolean | undefined`, which is a cell of eight bytes where it is there:
// a pointer has the null address to be absent as and a number its spare NaNs,
// and a boolean has neither. The copy is a second cell holding the same word,
// and it needs no memo entry, a cell having no identity a program can ask of.
void *ts_clone_box(void *p, void *memo) {
  (void)memo;
  if (!p || p == tsi_null) return p;
  void *cell = ts_alloc(8);
  memcpy(cell, p, 8);
  return cell;
}

// The one entry a caller outside this file uses: the memo lives for the call
// and the copy belongs to whoever asked. `ops` counts the root, which is what
// lets go of a copy the walk could not finish.
void *ts_clone_value_with(void *p, TsCloneFn f, void *transfers, const TsElemOps *ops);
static void *clone_with(void *p, TsCloneFn f, void *transfers, int32_t share,
                        const TsElemOps *ops);

void *ts_clone_value(void *p, TsCloneFn f, const TsElemOps *ops) {
  return clone_with(p, f, NULL, 1, ops);
}

// The same walk for a copy that stays on this thread, which is every
// `structuredClone`. One entry rather than a second family of emitted walks:
// what differs is the leaf, and the leaf reads the flag off the memo it is
// already handed.
void *ts_copy_value(void *p, TsCloneFn f, void *transfers, const TsElemOps *ops) {
  return clone_with(p, f, transfers, 0, ops);
}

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
void *ts_clone_value_with(void *p, TsCloneFn f, void *transfers, const TsElemOps *ops) {
  return clone_with(p, f, transfers, 1, ops);
}

static void *clone_with(void *p, TsCloneFn f, void *transfers, int32_t share,
                        const TsElemOps *ops) {
  TsCloneMemo on_stack;
  memo_init(&on_stack, share);
  void *memo = &on_stack;
  TsArray *list = transfers;
  if (list) {
    for (int64_t i = 0; i < list->len; i++) {
      TsBuffer *b = ts_load_ptr(list->data + i * list->elem_size);
      if (b && b->detach_key)
        tsi_throw_dom("DataCloneError", "ArrayBuffer cannot be transferred");
    }
    for (int64_t i = 0; i < list->len; i++) {
      TsBuffer *b = ts_load_ptr(list->data + i * list->elem_size);
      if (!b) continue;
      // Its views read empty once it has moved, and a view the message
      // carries arrives over the moved bytes at the length it had, so each
      // length is filed first.
      for (int64_t v = 0; v < b->nviews; v++) {
        ts_clone_add(memo, view_length_key(b->views[v]), (void *)(uintptr_t)(b->views[v]->len + 1));
      }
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
  const char *refused = on_stack.refused;
  memo_free(&on_stack);
  if (refused) {
    if (out && ops && ops->drop) ops->drop(out);
    tsi_throw_dom("DataCloneError", refused);
  }
  return out;
}

// An array whose elements own nothing: the payload is bytes and the copy is a
// `memcpy` however wide an element is.
//
// The payload arrives as it lies rather than zeroed, because the `memcpy`
// below writes every byte of it. `ts_array_new` zeroes, which for a thousand
// numbers was 8 KB written twice.
void *ts_clone_plain(void *p, void *memo) {
  // A published value is immutable and immortal, so it crosses as itself.
  if (ts_published_head(p)) return p;
  TsArray *a = p;
  if (!a) return NULL;
  void *hit = ts_clone_find(memo, a);
  if (hit) {
    ts_array_dup(hit);
    return hit;
  }
  TsArray *d = tsi_array_uninit(a->elem_size, a->len, a->eops);
  ts_clone_add(memo, a, d);
  if (a->len > 0) memcpy(d->data, a->data, (size_t)(a->len * a->elem_size));
  return d;
}

// An array of strings, which is the plain copy with each element shared.
void *ts_clone_strs(void *p, void *memo) {
  // A published value is immutable and immortal, so it crosses as itself.
  if (ts_published_head(p)) return p;
  TsArray *a = p;
  if (!a) return NULL;
  void *hit = ts_clone_find(memo, a);
  if (hit) {
    ts_array_dup(hit);
    return hit;
  }
  int64_t n = a->len;
  int64_t w = a->elem_size;
  TsArray *d = tsi_array_uninit(w, n, a->eops);
  ts_clone_add(memo, a, d);
  // The stride and both payloads are held rather than read per element.
  // Indexing through `a->elem_size` put an `imul` on the critical path and
  // reloaded three header fields each time round, none of which the compiler
  // could hoist past the call in the loop.
  char *src = a->data;
  char *dst = d->data;
  for (int64_t i = 0; i < n; i++, src += w, dst += w) {
    ts_store_ptr(dst, ts_clone_str(ts_load_ptr(src), memo));
  }
  return d;
}

// An array whose elements are themselves cloned, one call each. The array goes
// into the memo before the elements do, so an array reaching itself finds the
// copy rather than making a second one.
void *ts_clone_elems(void *p, void *memo, TsCloneFn f) {
  // A published value is immutable and immortal, so it crosses as itself.
  if (ts_published_head(p)) return p;
  TsArray *a = p;
  if (!a) return NULL;
  void *hit = ts_clone_find(memo, a);
  if (hit) {
    ts_array_dup(hit);
    return hit;
  }
  int64_t n = a->len;
  int64_t w = a->elem_size;
  TsArray *d = tsi_array_uninit(w, n, a->eops);
  ts_clone_add(memo, a, d);
  // Held past the call, which is sound because an element that reaches this
  // array again finds this copy in the memo and takes a reference on it rather
  // than growing it: an array's length is settled before its first element is
  // written.
  char *src = a->data;
  char *dst = d->data;
  for (int64_t i = 0; i < n; i++, src += w, dst += w) {
    ts_store_ptr(dst, f(ts_load_ptr(src), memo));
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
  // A published value is immutable and immortal, so it crosses as itself.
  if (ts_published_head(p)) return p;
  TsMap *m = p;
  if (!m) return NULL;
  void *hit = ts_clone_find(memo, m);
  if (hit) {
    ts_map_dup(hit);
    return hit;
  }
  // The table's shape is already known, so it is copied rather than rebuilt: a
  // key hashed by value lands in the slot the source's index already points
  // at, whether the copy of it is the same string or a second one with the
  // same bytes. A thousand entries took 20.3 microseconds through
  // `ts_map_insert` and 3.6 through this, the difference being a thousand
  // hashes and four rehashes.
  TsMap *d = tsi_map_dense_copy(m);
  if (d) {
    ts_clone_add(memo, m, d);
    // Every live slot still holds the source's key and value with no reference
    // on either, so this loop is not optional and nothing between the two may
    // release the table.
    for (int64_t i = 0, n = tsi_map_slots(d); i < n; i++) {
      double kn;
      void *ks;
      void *v;
      if (!tsi_map_entry(d, i, &kn, &ks, &v)) continue;
      // A value with no clone is a number or a boolean, and the dense copy
      // already carries its word: rewriting it through a pointer would
      // keep half of it where a pointer is narrower.
      if (val) tsi_map_put_entry(d, i, key ? key(ks, memo) : ks, val(v, memo));
      else tsi_map_put_key(d, i, key ? key(ks, memo) : ks);
    }
    return d;
  }
  // A table keyed by an object, whose copy has keys at different addresses and
  // so needs the index built from them.
  d = tsi_map_like(m);
  ts_clone_add(memo, m, d);
  for (int64_t i = 0, n = tsi_map_slots(m); i < n; i++) {
    double kn;
    void *ks;
    void *v;
    if (!tsi_map_entry(m, i, &kn, &ks, &v)) continue;
    void *nk = key ? key(ks, memo) : ks;
    uint64_t *slot = ts_map_insert(d, kn, nk);
    if (key) tsi_map_key_drop(d, nk);
    *slot = val ? tsi_ptr_word(val(v, memo)) : tsi_map_word(m, i);
  }
  return d;
}

// A `Set`, which is the same table with no value at all: the slot each insert
// hands back is left as it is, exactly as `set_like` in `collections.c` does.
void *ts_clone_set(void *p, void *memo, TsCloneFn key) {
  // A published value is immutable and immortal, so it crosses as itself.
  if (ts_published_head(p)) return p;
  TsMap *m = p;
  if (!m) return NULL;
  void *hit = ts_clone_find(memo, m);
  if (hit) {
    ts_map_dup(hit);
    return hit;
  }
  TsMap *d = tsi_map_dense_copy(m);
  if (d) {
    ts_clone_add(memo, m, d);
    for (int64_t i = 0, n = tsi_map_slots(d); i < n; i++) {
      double kn;
      void *ks;
      void *v;
      if (!tsi_map_entry(d, i, &kn, &ks, &v)) continue;
      // The value slot is what `set_like` in `collections.c` leaves as it is,
      // and the copy carries it over exactly.
      tsi_map_put_entry(d, i, key ? key(ks, memo) : ks, v);
    }
    return d;
  }
  d = tsi_map_like(m);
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

// A `Date` is the instant it holds and nothing else: every field a program can
// read off one is arithmetic over that number. Through the memo like any other
// object, so two fields holding one date hold one copy.
void *ts_clone_date(void *p, void *memo) {
  if (!p) return NULL;
  void *hit = ts_clone_find(memo, p);
  if (hit) {
    ts_date_dup(hit);
    return hit;
  }
  TsDate *d = ts_date_new(ts_date_time(p));
  ts_clone_add(memo, p, d);
  return d;
}

// A `bigint` is immutable, so it is shared rather than copied for the reason a
// string is: `1n === 1n` is true by its digits, so the second one node's clone
// would have made is one no program can tell from this. It needs no memo entry
// either, identity of one being its value.
void *ts_clone_bigint(void *p, void *memo) {
  if (!p) return p;
  if (((const TsCloneMemo *)memo)->share) ts_share_bigint(p);
  ts_bigint_dup(p);
  return p;
}

// A `RegExp` copies as its source and its flags, with `lastIndex` back at
// zero. `runtime/regexp.c` holds the copy itself, being the file that knows
// which half of one is owned and which the emitter wrote.
// A copy bound for another thread shares the two strings it takes a
// reference on, the way `ts_clone_str` shares one crossing on its own.
void *ts_clone_regexp(void *p, void *memo) {
  if (!p) return NULL;
  void *hit = ts_clone_find(memo, p);
  if (hit) {
    ts_regexp_dup(hit);
    return hit;
  }
  TsRegExp *d = tsi_regexp_clone(p, ((const TsCloneMemo *)memo)->share);
  ts_clone_add(memo, p, d);
  return d;
}

// A view over a buffer, which is what every typed array with an owner and
// every `DataView` is.
//
// Node clones the *buffer* and views the copy at the source's own offset, so
// `byteOffset` survives the crossing and two views over one buffer arrive as
// two views over one copy. Copying the view's own bytes out into a standalone
// array instead answered a `byteOffset` of zero, a `buffer` the length of the
// view rather than of the buffer, and two unrelated buffers for the pair.
//
// A view over a `SharedArrayBuffer` shares its bytes rather than copying them,
// for the reason `ts_clone_shared` gives: they are what both threads are meant
// to read, and a copy is the opposite of what the program asked for. Node
// makes a second wrapper over the same block; this hands back the same one,
// which is the identity `ts_clone_shared` already answers with.
void *ts_clone_view(void *p, void *memo) {
  TsArray *a = p;
  if (!a) return NULL;
  // An array that owns its payload has no offset into anything, and node's
  // copy of one owns a buffer of exactly its bytes.
  if (!a->owner) return ts_clone_plain(p, memo);
  void *hit = ts_clone_find(memo, a);
  if (hit) {
    ts_array_dup(hit);
    return hit;
  }
  TsBuffer *src = a->owner->buf;
  TsBuffer *b = src->shared ? ts_clone_shared(src, memo) : ts_clone_buffer(src, memo);
  // A buffer on the transfer list moved before the walk began, and its views
  // on this side read empty from then on: the copy views the bytes that moved
  // at the length the view had, which the transfer filed.
  int64_t n = a->len;
  void *was = src->detached ? ts_clone_find(memo, view_length_key(a)) : NULL;
  if (was) n = (int64_t)(uintptr_t)was - 1;
  TsArray *d = tsi_buffer_view_at(b, a->elem_size, a->owner->byte_offset, n, a->owner->tracking);
  // Both clones answer with a reference of their own and the view took a
  // second; what is left after this is the view's.
  ts_buffer_drop(b);
  ts_clone_add(memo, a, d);
  return d;
}

// The seven the specification keeps a name for. A clone reads the value's
// `name`, answers with a value of that class where it is one of these, and
// with a plain `Error` otherwise, which is why a subclass of `Error` arrives
// as an `Error` however it named itself. There is one `Error` class here, so
// what carries over is the field.
static int native_error_name(TsString *n) {
  static const char *const names[] = {
      "Error",       "EvalError", "RangeError", "ReferenceError",
      "SyntaxError", "TypeError", "URIError",
  };
  if (!n) return 0;
  int64_t len = ts_str_bytes(n);
  const char *d = ts_str_flatten(n);
  for (size_t i = 0; i < sizeof names / sizeof *names; i++) {
    if ((int64_t)strlen(names[i]) == len && memcmp(d, names[i], (size_t)len) == 0) return 1;
  }
  return 0;
}

// An `Error`, which is the one class a message may hold.
//
// Node's clone of one drops the prototype exactly as it does for a class of
// the program's own, so a subclass arrives as a plain `Error` with its extra
// fields gone. The difference from a refused class is that there is a shape
// the copy can be: `message` and `name`, both of which this compiler's `Error`
// carries as fields, and a `stack` where the program wrote one. `cause` is
// node's and this has none.
//
// The layout comes from `ts_set_error_layout`, which is what the runtime
// already builds an `Error` through: extending `Error` puts a vtable in front
// of the message, so filling one in by hand rather than asking would put every
// field at the wrong offset.
void *ts_clone_error(void *p, void *memo) {
  if (!p || !tsi_error_size) return NULL;
  void *hit = ts_clone_find(memo, p);
  if (hit) {
    if (tsi_error_ops) tsi_error_ops->dup(hit);
    return hit;
  }
  void *d = tsi_error_alloc();
  TsString *msg;
  memcpy(&msg, (const char *)p + tsi_error_msg_off, sizeof msg);
  msg = ts_clone_str(msg, memo);
  memcpy((char *)d + tsi_error_msg_off, &msg, sizeof msg);
  if (tsi_error_name_off) {
    TsString *name;
    memcpy(&name, (const char *)p + tsi_error_name_off, sizeof name);
    // A fresh string only the copy holds, so it is counted on this thread and
    // released on the other, which is what every value this walk allocates is.
    name = native_error_name(name) ? ts_clone_str(name, memo) : ts_str_new_lit("Error");
    memcpy((char *)d + tsi_error_name_off, &name, sizeof name);
  }
  // A stack the program wrote goes with it, as node's clone carries the one
  // it has.
  TsString *stack = tsi_error_stack_of(p);
  if (stack) tsi_error_set_stack(d, ts_clone_str(stack, memo));
  ts_clone_add(memo, p, d);
  return d;
}

// A `Blob`, which node clones as a second `Blob` with the same bytes and the
// same type. It is immutable, so sharing one would be observationally the copy
// but for `===`, which for an object is identity and which node answers false
// on. So the bytes are copied.
void *ts_clone_blob(void *p, void *memo) {
  if (!p) return NULL;
  void *hit = ts_clone_find(memo, p);
  if (hit) {
    ts_blob_dup(hit);
    return hit;
  }
  TsBlob *d = tsi_blob_copy(p);
  ts_clone_add(memo, p, d);
  return d;
}

// ---- an `unknown` ------------------------------------------------------------------------
//
// Nothing about an `unknown` is known while compiling, so its walk is this one
// rather than an emitted one: the tag says which shape the value is, and a
// container under the array or record tag says what its own slots hold, since
// a `string[]` widened into an `unknown` keeps its strings as strings. What is
// left is a described box, a value of a type the tag cannot name, and for one
// of those the emitter writes a table of the walks by the box's id.

extern const TsCloneFn tsi_desc_clone[];
extern const int32_t tsi_desc_clone_count;

static void *clone_contained(void *p, void *memo, int32_t any);

static void *clone_contained_array(void *p, void *memo) {
  return clone_contained(p, memo, TSI_ANY_ARR);
}

static void *clone_contained_record(void *p, void *memo) {
  return clone_contained(p, memo, TSI_ANY_REC);
}

// A slot's walk by what the container says the slot holds; NULL for a slot
// that is its own word.
static TsCloneFn slot_clone(const TsElemOps *ops, void *memo) {
  switch (ops ? ops->any : TSI_ANY_F64) {
    case TSI_ANY_UNKNOWN: return ts_clone_unknown;
    case TSI_ANY_STR: return ts_clone_str;
    case TSI_ANY_F64:
    case TSI_ANY_INT:
    case TSI_ANY_BOOL:
    case TSI_ANY_OPT_NUM: return NULL;
    case TSI_ANY_ARR: return clone_contained_array;
    case TSI_ANY_REC: return clone_contained_record;
    // An object's own walk, found by the id a box of its type carries.
    case TSI_ANY_DESC:
      if (ops->desc >= 0 && ops->desc < tsi_desc_clone_count
          && tsi_desc_clone[ops->desc])
        return tsi_desc_clone[ops->desc];
      ((TsCloneMemo *)memo)->refused = "a value of this type could not be cloned";
      return NULL;
    default:
      ((TsCloneMemo *)memo)->refused = "a container that reached an `unknown` without saying what it holds could not be cloned";
      return NULL;
  }
}

static void *clone_contained(void *p, void *memo, int32_t any) {
  if (!p) return p;
  if (any == TSI_ANY_ARR) {
    TsArray *a = p;
    TsCloneFn f = slot_clone(a->eops, memo);
    if (((TsCloneMemo *)memo)->refused) return NULL;
    if (!f) return ts_clone_plain(a, memo);
    if (f == ts_clone_str) return ts_clone_strs(a, memo);
    return ts_clone_elems(a, memo, f);
  }
  TsCloneFn f = slot_clone(tsi_map_vops(p), memo);
  if (((TsCloneMemo *)memo)->refused) return NULL;
  return ts_clone_map(p, memo, ts_clone_str, f);
}

// A view: the value behind it copied by its own walk, which its table's
// element operations say, under a new witness over the same table. A table
// is constant data both threads read, so the copy keeps reading members the
// way the original did. A value behind it with no walk of its own stops the
// copy by name.
void *ts_clone_iface(void *p, void *memo) {
  if (!p || p == tsi_null) return p;
  const uint32_t tag = (uint32_t)ts_header(p)->kind & TS_KIND_MASK;
  if (tag == TS_OBJ_PLAIN) {
    void *copy = tsi_plain_clone(p, memo);
    if (!copy && !((TsCloneMemo *)memo)->refused) {
      ((TsCloneMemo *)memo)->refused = "a value of this type could not be cloned";
    }
    return copy;
  }
  if (tag == TS_OBJ_DESC) {
    if (tsi_rc_read(&ts_header(p)->rc) == TS_RC_PERSISTENT) return p;
    void *hit = ts_clone_find(memo, p);
    if (hit) {
      ts_obj_dup(hit);
      return hit;
    }
    int64_t id = -1;
    void *inner = NULL;
    tsi_desc_unpack(p, &id, &inner);
    TsCloneFn f = (id >= 0 && id < tsi_desc_clone_count) ? tsi_desc_clone[id] : NULL;
    if (!f) {
      const TsElemOps *ops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
      if (ops == &ts_elem_nothing) {
        const TsElemOps *cops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
    int32_t ckind = TS_OBJ_DESC | ((cops && cops->child != TS_CHILD_NONE) ? TS_TRACED : 0);
    void *copy = ts_alloc_raw(16, ckind);
        memcpy(copy, &id, sizeof id);
        memcpy((char *)copy + 8, &inner, sizeof inner);
        ts_clone_add(memo, p, copy);
        return copy;
      }
      if (ops == &ts_elem_iface) {
        f = ts_clone_iface;
      } else {
        switch (ops ? ops->any : TSI_ANY_NONE) {
          case TSI_ANY_UNKNOWN: f = ts_clone_unknown; break;
          case TSI_ANY_STR: f = ts_clone_str; break;
          case TSI_ANY_ARR: f = clone_contained_array; break;
          case TSI_ANY_REC: f = clone_contained_record; break;
          case TSI_ANY_F64:
          case TSI_ANY_INT:
          case TSI_ANY_BOOL:
          case TSI_ANY_OPT_NUM: {
            const TsElemOps *cops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
    int32_t ckind = TS_OBJ_DESC | ((cops && cops->child != TS_CHILD_NONE) ? TS_TRACED : 0);
    void *copy = ts_alloc_raw(16, ckind);
            memcpy(copy, &id, sizeof id);
            memcpy((char *)copy + 8, &inner, sizeof inner);
            ts_clone_add(memo, p, copy);
            return copy;
          }
          default:
            ((TsCloneMemo *)memo)->refused = "a value of this type could not be cloned";
            return NULL;
        }
      }
    }
    const TsElemOps *cops = (id >= 0 && id < tsi_desc_count) ? tsi_desc_ops[id] : NULL;
    int32_t ckind = TS_OBJ_DESC | ((cops && cops->child != TS_CHILD_NONE) ? TS_TRACED : 0);
    void *copy = ts_alloc_raw(16, ckind);
    void *zero = NULL;
    memcpy(copy, &id, sizeof id);
    memcpy((char *)copy + 8, &zero, sizeof zero);
    ts_clone_add(memo, p, copy);
    void *data = f(inner, memo);
    memcpy((char *)copy + 8, &data, sizeof data);
    return copy;
  }
  void *hit = ts_clone_find(memo, p);
  if (hit) {
    ts_obj_dup(hit);
    return hit;
  }
  TsIface *w = p;
  const TsElemOps *ops = w->vt[0];
  void *data = NULL;
  switch (ops ? ops->any : TSI_ANY_NONE) {
    case TSI_ANY_UNKNOWN: data = ts_clone_unknown(w->data, memo); break;
    case TSI_ANY_STR: data = ts_clone_str(w->data, memo); break;
    case TSI_ANY_ARR:
    case TSI_ANY_REC: data = clone_contained(w->data, memo, ops->any); break;
    case TSI_ANY_DESC:
      if (ops->desc >= 0 && ops->desc < tsi_desc_clone_count
          && tsi_desc_clone[ops->desc]) {
        data = tsi_desc_clone[ops->desc](w->data, memo);
        break;
      }
      [[fallthrough]];
    default:
      ((TsCloneMemo *)memo)->refused = "a value of this type could not be cloned";
      return NULL;
  }
  if (((TsCloneMemo *)memo)->refused) return NULL;
  TsIface *copy = ts_alloc(sizeof(TsIface));
  copy->data = data;
  copy->vt = w->vt;
  // The header says which view, as the witness the copy stands for does,
  // and nothing the collector has written about that one: a copy is no
  // candidate of anybody's, and one marked buffered would never be freed.
  uint32_t kind;
  memcpy(&kind, (const char *)w - 4, 4);
  kind &= ~(TS_BUFFERED | TS_COLOUR_MASK);
  memcpy((char *)copy - 4, &kind, 4);
  ts_clone_add(memo, p, copy);
  return copy;
}

void *ts_clone_unknown(void *v, void *memo) {
  if (!v || v == tsi_null) return v;
  uintptr_t bits = (uintptr_t)v;
  void *bare = (void *)(bits & ~(uintptr_t)7);
  switch (tsi_unknown_slot[bits & 7]) {
    case TSI_UNK_STR: return tsi_unknown(ts_clone_str(bare, memo), TSI_UNK_STR);
    // One in the word is its own copy; one in a cell gets a cell of its own.
    case TSI_UNK_NUM:
      if (!tsi_num_is_cell(v)) return v;
      return tsi_num_put(tsi_num_get(v), tsi_unknown_tag[TSI_UNK_NUM]);
    // The two singletons are the module's and persistent, so either thread
    // may hold them as they are.
    case TSI_UNK_BOOL:
    case TSI_UNK_NULL: return v;
    case TSI_UNK_ARR: {
      void *copy = clone_contained(bare, memo, TSI_ANY_ARR);
      return copy ? tsi_unknown(copy, TSI_UNK_ARR) : NULL;
    }
    case TSI_UNK_REC: {
      void *copy = clone_contained(bare, memo, TSI_ANY_REC);
      return copy ? tsi_unknown(copy, TSI_UNK_REC) : NULL;
    }
    default: break;
  }
  int64_t id;
  void *inner;
  tsi_desc_unpack(bare, &id, &inner);
  TsCloneFn f = NULL;
  if (id >= 0 && id < tsi_desc_clone_count)
    f = tsi_desc_clone[id];
  if (!f) {
    ((TsCloneMemo *)memo)->refused = "a value of this type could not be cloned";
    return NULL;
  }
  return tsi_unknown_desc(f(inner, memo), id);
}

// ---------------------------------------------------------------- publish
//
// `ferrits:threads`' `publish`: every object a value reaches becomes immortal
// and immutable, and from then on it crosses a port as the pointer it is.
//
// Immortal is the count encoding's zero, so a dup or a release of a published
// object costs the one comparison every count already pays and never an
// atomic, however many threads read it. What says *published* rather than
// merely persistent is the colour bits of the `kind` word read white: a stack
// object and an emitted constant are persistent too, and both read black. The
// collector never leaves a live object white and its root loop frees only a
// black object at zero. A published object also loses `TS_TRACED`, and an
// array gains `TS_ARRAY_PUBLISHED`, which is what keeps the collector from
// walking into one from an object it is trying: a count of zero cannot,
// because its trial decrement takes live counts to zero and back. A store into a type the
// program publishes tests the same two words before it writes.
//
// The walks are the emitter's, one per type, for the reason the clone's are:
// only the compiler knows where an object's references are. These are the
// parts no layout decides.

// Each mark this walk made, so a walk that meets a value it may not publish
// leaves the graph as it found it: `publish` is all or nothing, and checking
// first would walk the graph twice with a memo to stop the first walk.
typedef struct {
  int32_t *rc;
  int32_t was_rc;
  int32_t was_kind;
} TsPublishUndo;

static _Thread_local TsPublishUndo *undo;
static _Thread_local size_t undo_len, undo_cap;
static _Thread_local TsString *publish_refused;

static void undo_push(int32_t *rc, int32_t was_rc, int32_t was_kind) {
  if (undo_len == undo_cap) {
    undo_cap = undo_cap ? undo_cap * 2 : 1024;
    undo = realloc(undo, undo_cap * sizeof *undo);
    if (!undo) abort();
  }
  undo[undo_len++] = (TsPublishUndo){rc, was_rc, was_kind};
}

static int32_t publish_word(int32_t *rc, int32_t *kind) {
  const int32_t was = tsi_rc_read(rc);
  if (was == TS_RC_PERSISTENT && ((uint32_t)*kind & TS_COLOUR_MASK) == TS_WHITE) return 1;
  // A count below zero is one other threads are already moving, atomically,
  // so it becomes persistent the same way and is not put back if the publish
  // is refused: an immortal value is safe where a restored stale count is not.
  if (was < 0) {
    __atomic_store_n(rc, TS_RC_PERSISTENT, __ATOMIC_RELEASE);
    *kind = (int32_t)(((uint32_t)*kind & ~(TS_COLOUR_MASK | TS_TRACED)) | TS_WHITE);
    return 0;
  }
  undo_push(rc, was, *kind);
  *rc = TS_RC_PERSISTENT;
  // Untraced from here: the collector's trial decrement takes a live count to
  // zero and back, so a count of zero cannot be what keeps it out.
  *kind = (int32_t)(((uint32_t)*kind & ~(TS_COLOUR_MASK | TS_TRACED)) | TS_WHITE);
  return 0;
}

static int32_t publish_counted(TsCounted *h) { return publish_word(&h->rc, &h->kind); }

int32_t ts_published(void *p) {
  if (!p) return 0;
  const TsHeader *h = ts_header(p);
  return h->rc == TS_RC_PERSISTENT && ((uint32_t)h->kind & TS_COLOUR_MASK) == TS_WHITE;
}

int32_t ts_published_head(void *p) {
  if (!p) return 0;
  const TsCounted *h = p;
  return h->rc == TS_RC_PERSISTENT && ((uint32_t)h->kind & TS_COLOUR_MASK) == TS_WHITE;
}

// A layout the compiler wrote: the header is the eight bytes before it.
// Answers whether it was published already, which is the mark that stops a
// walk on a graph that reaches itself.
int32_t ts_publish_mark(void *p) {
  if (!p) return 1;
  TsHeader *h = ts_header(p);
  return publish_word(&h->rc, &h->kind);
}

// A value the walk reached that the contract does not allow, named the way
// node's implementation names it. The walk goes on to its end and the first
// refusal is what `publish` throws once every mark is undone.
void ts_publish_refuse(TsString *message) {
  if (!publish_refused) publish_refused = message;
}

// A published graph is immortal, which is the promise: nothing frees it and
// another thread may hold it until the process ends. The leak sanitiser reads
// a graph nothing points at as lost, so under it the roots are kept where it
// can see them, and nowhere else: a long-running program publishing every
// message would otherwise grow the list without end.
#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define PUBLISH_KEEPS_ROOTS 1
#endif
#endif

#ifdef PUBLISH_KEEPS_ROOTS
static void **published_roots;
static size_t published_len, published_cap;
static pthread_mutex_t published_lock = PTHREAD_MUTEX_INITIALIZER;

static void published_root(void *p) {
  pthread_mutex_lock(&published_lock);
  if (published_len == published_cap) {
    size_t cap = published_cap ? published_cap * 2 : 64;
    void **grown = realloc(published_roots, cap * sizeof *grown);
    if (grown) {
      published_roots = grown;
      published_cap = cap;
    }
  }
  if (published_len < published_cap) published_roots[published_len++] = p;
  pthread_mutex_unlock(&published_lock);
}
#else
static void published_root(void *p) { (void)p; }
#endif

void ts_publish_value(void *p, void (*f)(void *)) {
  if (!p || !f) return;
  undo_len = 0;
  publish_refused = NULL;
  f(p);
  TsString *refused = publish_refused;
  if (refused) {
    while (undo_len > 0) {
      TsPublishUndo u = undo[--undo_len];
      u.rc[0] = u.was_rc;
      u.rc[1] = u.was_kind;
    }
    publish_refused = NULL;
    free(undo);
    undo = NULL;
    undo_cap = 0;
    tsi_throw_named("TypeError", tsi_cstr(refused));
  }
  // Given back each time rather than kept per thread: a worker that exits
  // has no hook here to free it at, and a publication is coarse enough that
  // the allocation is nothing beside the walk.
  undo_len = 0;
  free(undo);
  undo = NULL;
  undo_cap = 0;
  published_root(p);
}

// Immutable already, so only immortal: a rope is flattened first, because a
// flatten writes the node and two threads reading one would race on it.
void ts_publish_str(void *p) {
  TsString *s = p;
  if (!s) return;
  const int32_t was = tsi_rc_read(&s->rc);
  if (was == TS_RC_PERSISTENT) return;
  // Shared already, and counted atomically by the threads holding it: made
  // persistent the same way, and left so if the publish is refused.
  if (was < 0) {
    if (s->kind == TS_STR_VIEW && s->left) ts_publish_str(s->left);
    __atomic_store_n(&s->rc, TS_RC_PERSISTENT, __ATOMIC_RELEASE);
    return;
  }
  if (s->kind == TS_STR_ROPE) ts_str_flatten(s);
  // A view that does not end at a terminator is made flat here, for the
  // reason a rope is: `tsi_cstr` turns one into a flat string in place, a
  // field at a time, and on a string every thread can read another thread
  // saw it flat with the view's bytes and trapped on the missing terminator.
  if (s->kind == TS_STR_VIEW && s->data[s->len] != 0) (void)tsi_cstr(s);
  if (s->kind == TS_STR_VIEW && s->left) ts_publish_str(s->left);
  tsi_str_index_ahead(s);
  undo_push(&s->rc, s->rc, s->kind);
  s->rc = TS_RC_PERSISTENT;
}

void ts_publish_bigint(void *p) {
  TsBigInt *b = p;
  if (!b || ((uintptr_t)b & 1) || b->rc == TS_RC_PERSISTENT) return;
  undo_push(&b->rc, b->rc, b->kind);
  b->rc = TS_RC_PERSISTENT;
}

// An array is its own header, and its elements are walked by the element's
// walk; one with none holds numbers or booleans and nothing to mark.
void ts_publish_elems(void *p, void (*f)(void *)) {
  TsArray *a = p;
  if (!a || publish_counted((TsCounted *)a)) return;
  a->kind = (int32_t)(((uint32_t)a->kind | TS_ARRAY_PUBLISHED) & ~TS_TRACED);
  if (!f) return;
  for (int64_t i = 0; i < a->len; i++) {
    void *e = ts_load_ptr(a->data + i * a->elem_size);
    if (e) f(e);
  }
}

void ts_publish_map(void *p, void (*key)(void *), void (*val)(void *)) {
  TsMap *m = p;
  if (!m || publish_counted((TsCounted *)m)) return;
  for (int64_t i = 0, n = tsi_map_slots(m); i < n; i++) {
    double kn;
    void *ks;
    void *v;
    if (!tsi_map_entry(m, i, &kn, &ks, &v)) continue;
    if (key && ks) key(ks);
    if (val && v) val(v);
  }
}

void ts_publish_set(void *p, void (*key)(void *)) {
  ts_publish_map(p, key, NULL);
}

// A store into a type the program publishes: the object it lands in may be a
// published one, which is immutable on every thread, and node's frozen
// object refuses the write with these words. One test of the two header
// words; the store itself is the caller's, after it.
void ts_publish_guard(void *obj, TsString *message) {
  if (ts_published(obj)) tsi_throw_named("TypeError", tsi_cstr(message));
}

// The same for an object the runtime lays out, whose header is its first
// eight bytes: a table, a set, an array.
void ts_publish_guard_head(void *obj, TsString *message) {
  if (ts_published_head(obj)) tsi_throw_named("TypeError", tsi_cstr(message));
}

// `a[i] = v` into a published array, with the index in the message as node
// writes it.
void ts_publish_guard_index(void *arr, double index) {
  if (!ts_published_head(arr)) return;
  char buf[128];
  snprintf(buf, sizeof buf, "Cannot assign to read only property '%.17g' of object '[object Array]'", index);
  tsi_throw_named("TypeError", buf);
}

// `push` and `unshift`, which add an element where there is no room for one.
void ts_publish_guard_grow(void *arr) {
  if (!ts_published_head(arr)) return;
  char buf[128];
  snprintf(buf, sizeof buf, "Cannot add property %lld, object is not extensible", (long long)((TsArray *)arr)->len);
  tsi_throw_named("TypeError", buf);
}

// `pop`, which deletes the last element.
void ts_publish_guard_shrink(void *arr) {
  if (!ts_published_head(arr)) return;
  int64_t len = ((TsArray *)arr)->len;
  if (len == 0) tsi_throw_named("TypeError", "Cannot assign to read only property 'length' of object '[object Array]'");
  char buf[128];
  snprintf(buf, sizeof buf, "Cannot delete property '%lld' of [object Array]", (long long)(len - 1));
  tsi_throw_named("TypeError", buf);
}
