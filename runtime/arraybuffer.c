// `ArrayBuffer`, and the views that read it. `arraybuffer.h` has the design.
#include "arraybuffer.h"

#include "bigint.h"
#include "collections.h"
#include "except.h"
#include "rt.h"

#include <stdlib.h>
#include <string.h>

// Where a detached view's `data` points.
//
// Not NULL, because `emit.rs` loads the payload pointer with `!nonnull`: a
// null there is undefined behaviour rather than a bounds failure. Nothing
// reads it, the length being zero, so one byte is enough and one is shared.
static char detached_at[1];

// The length node refuses past, which is what its own `kMaxLength` is on a
// 64-bit build. A larger one is a `RangeError` rather than an allocation that
// fails somewhere further in.
#define TS_BUF_MAX 9007199254740991.0

static int64_t buffer_length_arg(double v, const char *what) {
  if (!(v >= 0) || v > TS_BUF_MAX || v != (double)(int64_t)v) {
    tsi_throw_named("RangeError", what);
  }
  return (int64_t)v;
}

TsBuffer *ts_buffer_new(double len, double max_len, int32_t resizable) {
  int64_t n = buffer_length_arg(len, "Invalid array buffer length");
  int64_t cap = n;
  if (resizable) {
    cap = buffer_length_arg(max_len, "Invalid array buffer max length");
    if (cap < n) tsi_throw_named("RangeError", "Invalid array buffer max length");
  }
  TsBuffer *b = tsi_xalloc_uninit_k(sizeof(TsBuffer), TS_K_OBJECT);
  b->rc = 1;
  b->kind = TS_OBJ_BUFFER;
  b->len = n;
  b->max_len = cap;
  // A resizable buffer is allocated at its maximum once, so `resize` never
  // moves the bytes and the views it patches keep the pointers they had. The
  // patching still happens, because a view's *length* changes either way, and
  // because a `transfer` does move them.
  b->data = tsi_xalloc_k((size_t)(cap > 0 ? cap : 1), TS_K_ARRAY_DATA);
  b->views = NULL;
  b->nviews = 0;
  b->vcap = 0;
  b->detached = 0;
  b->resizable = resizable != 0;
  b->shared = 0;
  b->external = 0;
  b->detach_key = NULL;
  b->external_drop = NULL;
  b->external_context = NULL;
  return b;
}

// A `SharedArrayBuffer`. Fixed length, because every way a buffer's bytes move
// is refused for a shared one and `growable` is the only one left: a growing
// buffer with views on two threads is a list two threads walk while a third
// appends, which is a lock this file does not have. `grow` and `growable` are
// declared and not built, so a program asking for one is told which.
TsBuffer *ts_buffer_new_shared(double len, double max_len, int32_t growable) {
  TsBuffer *b = ts_buffer_new(len, growable ? max_len : len, growable);
  b->shared = 1;
  return b;
}

TsBuffer *tsi_buffer_of(const void *p, int64_t n) {
  TsBuffer *b = ts_buffer_new((double)n, (double)n, 0);
  if (n) memcpy(b->data, p, (size_t)n);
  return b;
}

TsBuffer *tsi_buffer_external(void *data, int64_t size, void (*drop)(void *),
                              void *context, const void *detach_key) {
  if (size < 0 || (uint64_t)size > UINT64_C(9007199254740991) || (uint64_t)size > SIZE_MAX)
    tsi_throw_named("RangeError", "Invalid array buffer length");
  if (!data && size) tsi_throw_named("TypeError", "External ArrayBuffer requires storage");
  TsBuffer *b = tsi_xalloc_uninit_k(sizeof(TsBuffer), TS_K_OBJECT);
  *b = (TsBuffer){
    .rc = 1, .kind = TS_OBJ_BUFFER, .len = size, .max_len = size,
    .data = data ? data : detached_at, .external = 1, .detach_key = detach_key,
    .external_drop = drop, .external_context = context,
  };
  return b;
}

static void views_refresh(TsBuffer *b);

static void buffer_release_storage(TsBuffer *b) {
  char *data = b->data;
#if defined(TS_STATS) || defined(TS_RC_CHECK)
  size_t size = (size_t)(b->max_len > 0 ? b->max_len : 1);
#endif
  bool external = b->external != 0;
  void (*drop)(void *) = b->external_drop;
  void *context = b->external_context;
  b->data = detached_at;
  b->len = 0;
  b->max_len = 0;
  b->detached = 1;
  b->external = 0;
  b->external_drop = NULL;
  b->external_context = NULL;
  views_refresh(b);
  if (!external) {
    tsi_stat_release(size);
#ifdef TS_RC_CHECK
    memset(data, TS_POISON, size);
#endif
    free(data);
  }
  if (drop) drop(context);
}

static void buffer_free(TsBuffer *b) {
  // Every view held a reference, so reaching zero means the list is empty.
#ifdef TS_RC_CHECK
  if (b->nviews != 0) rc_fail("a buffer was freed with views still on it", b);
#endif
  if (!b->detached) buffer_release_storage(b);
  free(b->views);
  tsi_stat_release(sizeof(TsBuffer));
#ifdef TS_RC_CHECK
  memset(b, TS_POISON, sizeof(TsBuffer));
#endif
  free(b);
}

// The count of a shared buffer is atomic and every other count in this runtime
// is not.
//
// The encoding's negative half is what `rt.h` reserves for this, and it is
// still reserved: a type with its own dup and drop pair never reaches the
// generic path, so a flag says the same thing here and costs the same branch.
// What the flag keeps that the sign would take away is `--rc-check`'s
// invariant, which is that a negative count is a bug. With the sign carrying
// two meanings an over-drop of a plain buffer would read as a shared one.
//
// Relaxed on the way up and acquire-release on the way down: whoever runs the
// free has to see every write the other thread made through the buffer before
// it let go.
void ts_buffer_dup(TsBuffer *b) {
  if (!b) return;
  // The shared test comes before the persistent one, which `--tsan` is what
  // decided. `shared` is written once, before the buffer can reach a second
  // thread, so reading it plainly is safe; `rc` is not, and a plain read of it
  // beside the atomic writes below is a data race even though the answer is
  // always the same. Asking which kind of buffer this is first is what lets
  // the count be read the way it is written.
  if (b->shared) {
    if (__atomic_load_n(&b->rc, __ATOMIC_RELAXED) == TS_RC_PERSISTENT) return;
    __atomic_fetch_add(&b->rc, 1, __ATOMIC_RELAXED);
    return;
  }
  if (b->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (b->rc < 0) rc_fail("dup of a buffer whose count is already negative", b);
  if (b->kind != TS_OBJ_BUFFER)
    rc_fail("dup of a buffer with a corrupt kind, probably already freed", b);
#endif
  b->rc++;
}

void ts_buffer_drop(TsBuffer *b) {
  if (!b) return;
  if (b->shared) {
    if (__atomic_load_n(&b->rc, __ATOMIC_RELAXED) == TS_RC_PERSISTENT) return;
    if (__atomic_fetch_sub(&b->rc, 1, __ATOMIC_ACQ_REL) != 1) return;
    buffer_free(b);
    return;
  }
  if (b->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (b->rc < 0) rc_fail("drop of a buffer whose count is already negative", b);
  if (b->kind != TS_OBJ_BUFFER)
    rc_fail("drop of a buffer with a corrupt kind, probably already freed", b);
#endif
  if (--b->rc > 0) return;
  buffer_free(b);
}

// The list exists so `resize`, `grow` and `transfer` can rewrite what every
// view cached. A fixed-length shared buffer never changes length, so it keeps
// no list; a growable shared buffer synchronises view registration and grow
// with a lightweight spinlock so cross-thread views stay consistent.
static volatile int shared_views_lock = 0;

static void shared_views_acquire(void) {
  while (__atomic_test_and_set(&shared_views_lock, __ATOMIC_ACQUIRE)) {}
}

static void shared_views_release(void) {
  __atomic_clear(&shared_views_lock, __ATOMIC_RELEASE);
}

static void views_add(TsBuffer *b, TsArray *a) {
  if (b->shared && !b->resizable) return;
  if (b->shared) shared_views_acquire();
  if (b->nviews == b->vcap) {
    int64_t cap = b->vcap ? b->vcap * 2 : 4;
    struct TsArray **next = realloc(b->views, (size_t)cap * sizeof(TsArray *));
    if (!next) {
      if (b->shared) shared_views_release();
      trap("out of memory registering a view");
    }
    b->views = next;
    b->vcap = cap;
  }
  b->views[b->nviews++] = a;
  if (b->shared) shared_views_release();
}

static void views_remove(TsBuffer *b, TsArray *a) {
  if (b->shared && !b->resizable) return;
  if (b->shared) shared_views_acquire();
  for (int64_t i = 0; i < b->nviews; i++) {
    if (b->views[i] == a) {
      // Order does not matter, so the last one fills the hole and the removal
      // is constant time rather than a shift.
      b->views[i] = b->views[--b->nviews];
      if (b->shared) shared_views_release();
      return;
    }
  }
  if (b->shared) shared_views_release();
}

// What one view answers now that the buffer's bytes or length have changed.
//
// A tracking view follows the buffer down to its offset and no further; a
// fixed-length one keeps its length while it still fits and goes to zero when
// it does not, which is the specification's "out of bounds" and reads exactly
// as a detached view does.
static void view_refresh(TsArray *a) {
  TsView *v = a->owner;
  TsBuffer *b = v->buf;
  int64_t blen = b->shared ? __atomic_load_n(&b->len, __ATOMIC_SEQ_CST) : b->len;
  if (b->detached || v->byte_offset > blen) {
    a->data = detached_at;
    a->len = 0;
    a->cap = 0;
    return;
  }
  int64_t room = (blen - v->byte_offset) / a->elem_size;
  if (v->tracking) {
    a->len = room;
  } else if (a->cap > room) {
    a->len = 0;
  } else {
    a->len = a->cap;
  }
  a->data = b->data + v->byte_offset;
}

static void views_refresh(TsBuffer *b) {
  for (int64_t i = 0; i < b->nviews; i++) view_refresh(b->views[i]);
}

void tsi_view_validate(TsArray *array) {
  if (!array->owner) return;
  TsView *view = array->owner;
  TsBuffer *buffer = view->buf;
  if (buffer->detached || view->byte_offset > buffer->len ||
      (!view->tracking && array->cap > (buffer->len - view->byte_offset) / array->elem_size))
    tsi_throw_named("TypeError", "ArrayBuffer view is detached or out of bounds");
}

void tsi_buffer_detach(TsBuffer *b, const void *key) {
  if (b->shared) tsi_throw_named("TypeError", "SharedArrayBuffer cannot be detached");
  if (b->detach_key != key) tsi_throw_named("TypeError", "ArrayBuffer detach key does not match");
  if (b->detached) return;
  // A finalizer may release the owner's last reference or its views.
  ts_buffer_dup(b);
  buffer_release_storage(b);
  ts_buffer_drop(b);
}

int64_t ts_buffer_byte_length(TsBuffer *b) {
  if (b->detached) return 0;
  return b->shared ? __atomic_load_n(&b->len, __ATOMIC_SEQ_CST) : b->len;
}

// Zero rather than `undefined` for a fixed-length buffer, which is what node
// answers: the property is a number in both cases and `resizable` is what
// tells them apart.
int64_t ts_buffer_max_byte_length(TsBuffer *b) {
  if (b->detached) return 0;
  return b->resizable ? b->max_len : ts_buffer_byte_length(b);
}

int32_t ts_buffer_resizable(TsBuffer *b) { return b->resizable; }
int32_t ts_buffer_growable(TsBuffer *b) { return (b->shared && b->resizable) ? 1 : 0; }
int32_t ts_buffer_detached(TsBuffer *b) { return b->detached; }

void ts_buffer_grow(TsBuffer *b, double len) {
  if (!b->shared || !b->resizable)
    tsi_throw_named("TypeError", "SharedArrayBuffer is not growable");
  int64_t n = buffer_length_arg(len, "Invalid array buffer length");
  shared_views_acquire();
  int64_t cur = __atomic_load_n(&b->len, __ATOMIC_SEQ_CST);
  if (n < cur || n > b->max_len) {
    shared_views_release();
    tsi_throw_named("RangeError", "Invalid array buffer length");
  }
  __atomic_store_n(&b->len, n, __ATOMIC_SEQ_CST);
  views_refresh(b);
  shared_views_release();
}

static int64_t byte_bound(double v, int64_t len) {
  if (!(v == v)) return 0;
  double at = v < 0 ? (double)len + v : v;
  if (at < 0) return 0;
  if (at > (double)len) return len;
  return (int64_t)at;
}

// `SharedArrayBuffer.prototype.slice`, which answers a shared buffer: node's
// does, so the copy is shareable even though nothing else holds it yet.
TsBuffer *ts_buffer_slice_shared(TsBuffer *b, double from, double to) {
  TsBuffer *out = ts_buffer_slice(b, from, to);
  out->shared = 1;
  return out;
}

TsBuffer *ts_buffer_slice(TsBuffer *b, double from, double to) {
  int64_t len = ts_buffer_byte_length(b);
  int64_t s = byte_bound(from, len);
  int64_t e = byte_bound(to, len);
  int64_t n = e > s ? e - s : 0;
  TsBuffer *out = ts_buffer_new((double)n, 0, 0);
  if (n > 0) memcpy(out->data, b->data + s, (size_t)n);
  return out;
}

void ts_buffer_resize(TsBuffer *b, double len) {
  if (b->shared) tsi_throw_named("TypeError", "SharedArrayBuffer is not resizable");
  if (b->detached) tsi_throw_named("TypeError", "ArrayBuffer is detached");
  if (!b->resizable) tsi_throw_named("TypeError", "ArrayBuffer is not resizable");
  int64_t n = buffer_length_arg(len, "Invalid array buffer length");
  if (n > b->max_len) tsi_throw_named("RangeError", "Invalid array buffer length");
  // Growing has to hand back zeroes, and the bytes past `len` are whatever the
  // last shrink left there.
  if (n > b->len) memset(b->data + b->len, 0, (size_t)(n - b->len));
  b->len = n;
  views_refresh(b);
}

TsBuffer *ts_buffer_transfer(TsBuffer *b, double len, int32_t fixed, int32_t given) {
  // Not a member of `SharedArrayBuffer` at all, so nothing a program writes
  // reaches this. `node:buffer`'s own callers do, and a shared buffer is not
  // something any of them may take away.
  if (b->shared) tsi_throw_named("TypeError", "SharedArrayBuffer cannot be transferred");
  if (b->detached) tsi_throw_named("TypeError", "ArrayBuffer is detached");
  if (b->detach_key) tsi_throw_named("TypeError", "ArrayBuffer cannot be transferred");
  int64_t n = given ? buffer_length_arg(len, "Invalid array buffer length") : b->len;
  int32_t resizable = fixed ? 0 : b->resizable;
  // A transfer to the same length and shape takes the block as it is, the
  // way V8 does, so a frame built over a transferred buffer costs no copy;
  // external storage goes with its finalizer.
  if (n == b->len && resizable == b->resizable) {
    TsBuffer *moved = tsi_xalloc_uninit_k(sizeof(TsBuffer), TS_K_OBJECT);
    *moved = (TsBuffer){
      .rc = 1, .kind = TS_OBJ_BUFFER, .len = b->len, .max_len = b->max_len, .data = b->data,
      .resizable = b->resizable, .external = b->external, .external_drop = b->external_drop,
      .external_context = b->external_context,
    };
    b->external = 0;
    b->external_drop = NULL;
    b->external_context = NULL;
    b->data = detached_at;
    b->len = 0;
    b->max_len = 0;
    b->detached = 1;
    views_refresh(b);
    return moved;
  }
  // Otherwise the bytes move to a buffer of their own, because the old one
  // may have been allocated at a larger maximum and the new one takes its
  // resizability from `fixed` rather than from the old.
  TsBuffer *out = ts_buffer_new((double)n, (double)(resizable ? b->max_len : n), resizable);
  int64_t copy = n < b->len ? n : b->len;
  if (copy > 0) memcpy(out->data, b->data, (size_t)copy);
  // Detaching frees the bytes and points every view at somewhere it will never
  // read: the length is zero, so the subscript answers `undefined` and the
  // store is dropped, which is what a detached view does in node without a
  // test of its own anywhere on the element path.
  tsi_buffer_detach(b, NULL);
  return out;
}

// The bytes handed over rather than copied, which is what a `transferList` is
// for.
//
// `ts_buffer_transfer` above copies, and it has to: `ArrayBuffer.prototype.
// transfer` takes a new length and a new resizability, so the old block is the
// wrong shape for the answer. A transfer across a port takes neither, so the
// block moves whole and what the sender is left with is the detached buffer a
// transfer always leaves.
//
// The views are not carried over. They belong to the thread that had them and
// are detached along with it, which is node's answer too: a `Uint8Array` over
// a transferred buffer reads zero length afterwards.
TsBuffer *tsi_buffer_hand_over(TsBuffer *b) {
  if (b->shared) tsi_throw_named("TypeError", "SharedArrayBuffer cannot be transferred");
  if (b->detached) tsi_throw_named("TypeError", "ArrayBuffer is detached");
  if (b->detach_key) tsi_throw_named("TypeError", "ArrayBuffer cannot be transferred");
  // External storage belongs to its owner's thread, and its finalizer may not
  // run on another, so the bytes cross as a copy and the owner is told now.
  if (b->external) {
    TsBuffer *copy = ts_buffer_new((double)b->len, (double)b->len, 0);
    if (b->len > 0) memcpy(copy->data, b->data, (size_t)b->len);
    tsi_buffer_detach(b, NULL);
    return copy;
  }
  TsBuffer *out = tsi_xalloc_uninit_k(sizeof(TsBuffer), TS_K_OBJECT);
  out->rc = 1;
  out->kind = TS_OBJ_BUFFER;
  out->len = b->len;
  out->max_len = b->max_len;
  out->data = b->data;
  out->views = NULL;
  out->nviews = 0;
  out->vcap = 0;
  out->detached = 0;
  out->resizable = b->resizable;
  out->shared = 0;
  out->external = 0;
  out->detach_key = NULL;
  out->external_drop = NULL;
  out->external_context = NULL;
  b->data = detached_at;
  b->len = 0;
  b->max_len = 0;
  b->detached = 1;
  views_refresh(b);
  return out;
}

TsArray *ts_buffer_view(TsBuffer *b, int64_t elem_size, double offset, double len,
                        int32_t given) {
  if (b->detached) tsi_throw_named("TypeError", "ArrayBuffer is detached");
  if (!(offset >= 0) || offset != (double)(int64_t)offset) {
    tsi_throw_named("RangeError", "Invalid typed array offset");
  }
  int64_t off = (int64_t)offset;
  if (off % elem_size != 0 || off > b->len) {
    tsi_throw_named("RangeError", "Invalid typed array offset");
  }
  int64_t room = (b->len - off) / elem_size;
  int64_t n = room;
  if (given) {
    if (!(len >= 0) || len != (double)(int64_t)len || (int64_t)len > room) {
      tsi_throw_named("RangeError", "Invalid typed array length");
    }
    n = (int64_t)len;
  }

  return tsi_buffer_view_at(b, elem_size, off, n, !given);
}

// The same view with nothing to check, for a caller holding a view that was
// already made: `ts_clone_view` copies a buffer and puts the source's own
// offset and length over the copy, both of which the source validated when it
// was built. Separate so that the clone walk stays `nounwind`, which every
// function the emitter writes one into is.
TsArray *tsi_buffer_view_at(TsBuffer *b, int64_t elem_size, int64_t off, int64_t n,
                            int32_t tracking) {
  TsArray *a = tsi_bump_k(sizeof(TsArray), TS_K_ARRAY_HDR);
  a->rc = 1;
  a->kind = TS_OBJ_ARRAY;
  a->len = n;
  // `cap` is what a fixed-length view goes back to when the buffer grows past
  // it again, which is the one thing a view needs remembering that its current
  // length cannot say.
  a->cap = n;
  a->elem_size = elem_size;
  a->data = b->data + off;
  a->eops = NULL;

  TsView *v = tsi_xalloc_uninit_k(sizeof(TsView), TS_K_MISC);
  v->buf = b;
  v->byte_offset = off;
  v->tracking = tracking;
  a->owner = v;
  ts_buffer_dup(b);
  views_add(b, a);
  return a;
}

void tsi_view_release(TsView *v, TsArray *a) {
  views_remove(v->buf, a);
  ts_buffer_drop(v->buf);
  tsi_stat_release(sizeof(TsView));
  free(v);
}

TsBuffer *ts_bytes_buffer(TsArray *a) {
  if (a->owner) {
    ts_buffer_dup(a->owner->buf);
    return a->owner->buf;
  }
  // The array owned its payload and now the buffer does. Adopting rather than
  // copying is what makes `b.buffer` the same bytes `b` reads, which is the
  // whole of what a program asking for it wants. An empty array's payload is
  // `tsi_no_payload`, which no buffer may free, so that one gets a block, and
  // a small one is in the size classes, which a buffer does not free into.
  if (a->data == tsi_no_payload) {
    a->data = tsi_xalloc_k(1, TS_K_ARRAY_DATA);
  } else if ((size_t)(a->cap * a->elem_size) <= TS_PAYLOAD_SMALL) {
    const size_t n = (size_t)(a->len * a->elem_size);
    char *own = n > 0 ? tsi_xalloc_uninit_k(n, TS_K_ARRAY_DATA) : tsi_xalloc_k(1, TS_K_ARRAY_DATA);
    if (n > 0) memcpy(own, a->data, n);
    tsi_array_payload_free(a);
    a->data = own;
    a->cap = a->len;
  }
  TsBuffer *b = tsi_xalloc_uninit_k(sizeof(TsBuffer), TS_K_OBJECT);
  b->rc = 1;
  b->kind = TS_OBJ_BUFFER;
  b->len = a->len * a->elem_size;
  b->max_len = a->cap * a->elem_size;
  b->data = a->data;
  b->views = NULL;
  b->nviews = 0;
  b->vcap = 0;
  b->detached = 0;
  b->resizable = 0;
  b->shared = 0;
  b->external = 0;
  b->detach_key = NULL;
  b->external_drop = NULL;
  b->external_context = NULL;

  TsView *v = tsi_xalloc_uninit_k(sizeof(TsView), TS_K_MISC);
  v->buf = b;
  v->byte_offset = 0;
  v->tracking = 0;
  a->owner = v;
  // Two references: the one this answers with, and the one the array now
  // holds as a view of what it used to own.
  ts_buffer_dup(b);
  views_add(b, a);
  return b;
}

int64_t ts_bytes_byte_offset(TsArray *a) { return a->owner ? a->owner->byte_offset : 0; }

int64_t ts_bytes_byte_length(TsArray *a) { return a->len * a->elem_size; }

// A constant per width, and a call because a property has to be one: the
// table's `Rt` lowering is the only shape a read can take. Under `-flto` it
// folds to the constant it always was.
int64_t ts_bytes_per_element(TsArray *a) { return a->elem_size; }

TsArray *ts_bytes_subarray(TsArray *a, double from, double to) {
  int64_t s = byte_bound(from, a->len);
  int64_t e = byte_bound(to, a->len);
  int64_t n = e > s ? e - s : 0;
  // A view over the same bytes, which is the whole difference from `slice`.
  // The receiver may not have a buffer yet, so asking for one is what makes
  // the two share rather than copy.
  TsBuffer *b = ts_bytes_buffer(a);
  int64_t off = ts_bytes_byte_offset(a) + s * a->elem_size;
  TsArray *out = ts_buffer_view(b, a->elem_size, (double)off, (double)n, 1);
  ts_buffer_drop(b);
  return out;
}

// What an array of buffers needs, which is the same pair under the shape a
// container holds.
TS_ELEM_OPS(ts_elem_buffer, TsBuffer, ts_buffer_dup, ts_buffer_drop);

// --------------------------------------------------------------- DataView
//
// A `DataView` is the same object a typed array is: a `TsArray` with a
// one-byte element and an owner, so the counting, the view list and the
// refresh on a resize are all the ones that already exist. Only the surface
// differs, which is the same split `Socket` and `Listener` are.
//
// What it does not share is the access. The offset is in bytes and need not be
// aligned, and the byte order is the caller's to name and defaults to
// big-endian, which is the one place in this whole surface where the default
// is not the machine's. So the bytes are assembled a byte at a time rather
// than loaded at the type: that is endian-independent by construction, and
// under `-flto` a constant width and a constant flag fold it back to a load
// and a possible byte swap.

static int64_t prim_size(TsPrim p) {
  switch (p) {
    case TS_P_I8:
    case TS_P_U8:
    case TS_P_U8C:
    case TS_P_U8B:
      return 1;
    case TS_P_I16:
    case TS_P_U16:
    case TS_P_F16:
      return 2;
    case TS_P_I32:
    case TS_P_U32:
    case TS_P_F32:
      return 4;
    case TS_P_F64:
    case TS_P_I64:
    case TS_P_U64:
      return 8;
  }
  return 1;
}

// Where the access lands, refusing rather than clamping. Every method that
// takes an offset here throws for one outside the view, which is what node
// does and is not what an indexed read of a typed array does.
static int64_t view_at(TsArray *a, double offset, int64_t n) {
  // Two comparisons make the conversion safe, and everything after them is
  // integer. Testing the end in doubles instead meant converting the view's
  // length on every access, which is a `cvtsi2sd` per element around a move
  // that is one instruction: `benchmarks/micro/dataview.ts` had ten floating
  // point instructions of bounds check in its loop body.
  if (!(offset >= 0) || !(offset <= 9007199254740991.0)) {
    tsi_throw_named("RangeError", "Offset is outside the bounds of the DataView");
  }
  int64_t at = (int64_t)offset;
  if ((double)at != offset || at > a->len - n) {
    tsi_throw_named("RangeError", "Offset is outside the bounds of the DataView");
  }
  return at;
}

// Whether the machine's own order is the one the caller asked for.
//
// This was a byte-at-a-time assembly, chosen so that nothing here had to know
// which order the machine uses, and the comment above claimed a constant width
// and a constant flag would fold it back to a load and a swap. They did not:
// `benchmarks/micro/dataview.ts` measured 16 ms against a typed array's 2 for
// the same work, and the loop was still indexing a byte at a time in the
// emitted code. An exact-width load and one `bswap` is what that claim was
// worth, and it is no less portable: each case names the type it moves, so the
// compiler places the bytes rather than this code.
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
#define TS_HOST_LITTLE 0
#else
#define TS_HOST_LITTLE 1
#endif

static uint64_t read_bytes(const char *at, int64_t n, int32_t little) {
  int same = (little != 0) == TS_HOST_LITTLE;
  switch (n) {
    case 1: {
      uint8_t x;
      memcpy(&x, at, sizeof x);
      return x;
    }
    case 2: {
      uint16_t x;
      memcpy(&x, at, sizeof x);
      return same ? x : __builtin_bswap16(x);
    }
    case 4: {
      uint32_t x;
      memcpy(&x, at, sizeof x);
      return same ? x : __builtin_bswap32(x);
    }
    default: {
      uint64_t x;
      memcpy(&x, at, sizeof x);
      return same ? x : __builtin_bswap64(x);
    }
  }
}

static void write_bytes(char *at, int64_t n, int32_t little, uint64_t v) {
  int same = (little != 0) == TS_HOST_LITTLE;
  switch (n) {
    case 1: {
      uint8_t x = (uint8_t)v;
      memcpy(at, &x, sizeof x);
      return;
    }
    case 2: {
      uint16_t x = (uint16_t)v;
      if (!same) x = __builtin_bswap16(x);
      memcpy(at, &x, sizeof x);
      return;
    }
    case 4: {
      uint32_t x = (uint32_t)v;
      if (!same) x = __builtin_bswap32(x);
      memcpy(at, &x, sizeof x);
      return;
    }
    default: {
      uint64_t x = v;
      if (!same) x = __builtin_bswap64(x);
      memcpy(at, &x, sizeof x);
      return;
    }
  }
}

double ts_view_get(TsArray *a, double offset, int64_t width, int32_t little) {
  TsPrim p = (TsPrim)width;
  int64_t n = prim_size(p);
  uint64_t bits = read_bytes(a->data + view_at(a, offset, n), n, little);
  switch (p) {
    case TS_P_I8:
      return (int8_t)bits;
    case TS_P_I16:
      return (int16_t)bits;
    case TS_P_I32:
      return (int32_t)bits;
    case TS_P_F16:
      return tsi_f16_load((uint16_t)bits);
    case TS_P_F32: {
      uint32_t u = (uint32_t)bits;
      float f;
      memcpy(&f, &u, sizeof f);
      return (double)f;
    }
    case TS_P_F64: {
      double d;
      memcpy(&d, &bits, sizeof d);
      return d;
    }
    // The unsigned widths, and the two that need a `bigint` and cannot be
    // reached: `Ty::BigInt` has no values yet, so those members are declared
    // and refused by name.
    default:
      return (double)bits;
  }
}

// The same read for the eight integer widths, answering an `i64`.
//
// Every value one of them holds fits exactly, so this loses nothing and saves
// the pair of conversions a `double` return forces on the caller: reading a
// `Uint32Array` through a `DataView` and adding it to an integer was two
// `cvtsi2sd` and a `cvttsd2si` per element around a load that is one
// instruction. The float widths keep the other one, a double being what they
// hold.
int64_t ts_view_get_int(TsArray *a, double offset, int64_t width, int32_t little) {
  TsPrim p = (TsPrim)width;
  int64_t n = prim_size(p);
  uint64_t bits = read_bytes(a->data + view_at(a, offset, n), n, little);
  switch (p) {
    case TS_P_I8:
      return (int8_t)bits;
    case TS_P_I16:
      return (int16_t)bits;
    case TS_P_I32:
      return (int32_t)bits;
    default:
      return (int64_t)bits;
  }
}

void ts_view_set(TsArray *a, double offset, double value, int64_t width, int32_t little) {
  TsPrim p = (TsPrim)width;
  int64_t n = prim_size(p);
  int64_t at = view_at(a, offset, n);
  uint64_t bits;
  switch (p) {
    case TS_P_F16:
      bits = tsi_f16_store(value);
      break;
    case TS_P_F32: {
      float f = (float)value;
      uint32_t u;
      memcpy(&u, &f, sizeof u);
      bits = u;
      break;
    }
    case TS_P_F64: {
      double d = value;
      memcpy(&bits, &d, sizeof bits);
      break;
    }
    // Every integer width is `ToIntN`, which is the wrapping conversion and
    // then the low bytes of it.
    default:
      bits = (uint64_t)ts_f64_wrap_i64(value);
      break;
  }
  write_bytes(a->data + at, n, little, bits);
}

// The four accessors whose value is a `bigint` rather than a `number`. Eight
// bytes do not fit a double exactly, so these are not the same call with a
// wider width: the value is a counted object on the way in and on the way out.
TsBigInt *ts_view_get_big(TsArray *a, double offset, int64_t width, int32_t little) {
  TsPrim p = (TsPrim)width;
  uint64_t bits = read_bytes(a->data + view_at(a, offset, 8), 8, little);
  return p == TS_P_I64 ? ts_bigint_from_i64((int64_t)bits)
                       : ts_bigint_from_u64((int64_t)bits);
}

void ts_view_set_big(TsArray *a, double offset, TsBigInt *v, int64_t width, int32_t little) {
  (void)width;
  // The low sixty-four bits, two's complement, which is what a
  // `BigInt64Array` store writes too and is `BigInt.asIntN(64, v)` by another
  // name: a value that does not fit wraps rather than being refused.
  int64_t at = view_at(a, offset, 8);
  write_bytes(a->data + at, 8, little, (uint64_t)ts_bigint_to_i64_wrap(v));
}
