// WebAssembly's linear memory and its traps. `wasm.h` has the design.
#include "wasm.h"

#include "except.h"
#include "collections.h"
#include "pool.h"

#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define TS_WASM_PAGE 65536

TsWasmMemory *ts_wasm_mem_new(int64_t pages, int64_t max_pages) {
  TsWasmMemory *m = tsi_xalloc_uninit_k(sizeof(TsWasmMemory), TS_K_OBJECT);
  m->rc = 1;
  m->kind = TS_OBJ_WASM_MEMORY;
  m->max_pages = max_pages;
  // Fixed length rather than resizable, because that is what node hands out
  // and both are observable: `resizable` is false and `maxByteLength` answers
  // the length. Growing makes a new one, which is the same thing node does.
  m->buf = ts_buffer_new((double)(pages * TS_WASM_PAGE), 0, 0);
  return m;
}

// What is reserved for a shared memory, in pages, where the module's own
// maximum is larger: wasi-sdk's threaded link declares the whole of the
// 32-bit space, and reserving that with an allocation `--rc-check` poisons
// on release is four gigabytes touched at exit. A grow past the reservation
// answers -1, which is what a host out of memory answers.
#define TS_WASM_SHARED_RESERVE (16384)

TsWasmMemory *ts_wasm_mem_new_shared(int64_t pages, int64_t max_pages) {
  TsWasmMemory *m = tsi_xalloc_uninit_k(sizeof(TsWasmMemory), TS_K_OBJECT);
  m->rc = 1;
  m->kind = TS_OBJ_WASM_MEMORY;
  int64_t reserve = max_pages < TS_WASM_SHARED_RESERVE ? max_pages : TS_WASM_SHARED_RESERVE;
  if (reserve < pages) reserve = pages;
  m->max_pages = reserve;
  // Allocated at the reservation and never moved: a buffer another thread
  // holds a pointer into cannot be replaced, so a grow only raises the
  // length. `calloc` hands the pages out lazily, so the reservation costs
  // address space rather than memory until the module reaches it.
  m->buf = ts_buffer_new((double)(pages * TS_WASM_PAGE), (double)(reserve * TS_WASM_PAGE), 1);
  m->buf->shared = 1;
  return m;
}

void ts_wasm_mem_bind(TsWasmMemory *m, int64_t min_pages, int64_t max_pages) {
  int64_t pages = ts_buffer_byte_length(m->buf) / TS_WASM_PAGE;
  char msg[128];
  if (pages < min_pages) {
    snprintf(msg, sizeof msg, "memory import is smaller than initial %lld, got %lld", (long long)min_pages, (long long)pages);
    tsi_throw_named("LinkError", msg);
  }
  if (m->max_pages > max_pages) {
    snprintf(msg, sizeof msg, "memory import has a larger maximum size %lld than the module's declared maximum %lld", (long long)m->max_pages, (long long)max_pages);
    tsi_throw_named("LinkError", msg);
  }
  ts_wasm_mem_dup(m);
}

void ts_wasm_mem_dup(TsWasmMemory *m) {
  if (!m || m->rc == TS_RC_PERSISTENT) return;
  m->rc++;
}

void ts_wasm_mem_drop(TsWasmMemory *m) {
  if (!m || m->rc == TS_RC_PERSISTENT) return;
  if (--m->rc > 0) return;
  ts_buffer_drop(m->buf);
  tsi_stat_release(sizeof(TsWasmMemory));
#ifdef TS_RC_CHECK
  memset(m, TS_POISON, sizeof(TsWasmMemory));
#endif
  free(m);
}

TsBuffer *ts_wasm_mem_buffer(TsWasmMemory *m) {
  ts_buffer_dup(m->buf);
  return m->buf;
}

int64_t ts_wasm_mem_size(TsWasmMemory *m) {
  return ts_buffer_byte_length(m->buf) / TS_WASM_PAGE;
}

int64_t ts_wasm_mem_grow(TsWasmMemory *m, int64_t delta) {
  if (delta < 0) return -1;
  if (m->buf->shared) {
    // The length goes up in place, and two threads growing at once each
    // see the other's: a compare-and-swap on the byte length, so neither
    // hands out pages the other already did.
    for (;;) {
      int64_t have_bytes = __atomic_load_n(&m->buf->len, __ATOMIC_SEQ_CST);
      int64_t have = have_bytes / TS_WASM_PAGE;
      int64_t want = have + delta;
      if (want > m->max_pages) return -1;
      if (__atomic_compare_exchange_n(&m->buf->len, &have_bytes, want * TS_WASM_PAGE, 0,
                                      __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST)) {
        return have;
      }
    }
  }
  int64_t have = ts_buffer_byte_length(m->buf) / TS_WASM_PAGE;
  int64_t want = have + delta;
  if (want > m->max_pages) return -1;
  if (m->buf->resizable) {
    // Resizable WebAssembly memory buffers grow in place without detaching.
    ts_buffer_resize(m->buf, (double)(want * TS_WASM_PAGE));
    return have;
  }
  // `transfer` is what detaches the old buffer, which is the observable half
  // of a grow: every view a program took before it reads `undefined`
  // afterwards, and every store through one is dropped. The bytes are copied
  // and the tail is zero, which `ts_buffer_new` gives through `calloc`.
  TsBuffer *next = ts_buffer_transfer(m->buf, (double)(want * TS_WASM_PAGE), 1, 1);
  ts_buffer_drop(m->buf);
  m->buf = next;
  return have;
}

TsBuffer *ts_wasm_mem_to_fixed_length_buffer(TsWasmMemory *m);
TsBuffer *ts_wasm_mem_to_fixed_length_buffer(TsWasmMemory *m) {
  if (m->buf->shared) {
    m->buf->resizable = 0;
    ts_buffer_dup(m->buf);
    return m->buf;
  }
  if (!m->buf->resizable) {
    ts_buffer_dup(m->buf);
    return m->buf;
  }
  int64_t have_bytes = ts_buffer_byte_length(m->buf);
  TsBuffer *next = ts_buffer_transfer(m->buf, (double)have_bytes, 1, 1);
  ts_buffer_drop(m->buf);
  m->buf = next;
  ts_buffer_dup(m->buf);
  return m->buf;
}

TsBuffer *ts_wasm_mem_to_resizable_buffer(TsWasmMemory *m);
TsBuffer *ts_wasm_mem_to_resizable_buffer(TsWasmMemory *m) {
  if (m->buf->shared) {
    m->buf->resizable = 1;
    ts_buffer_dup(m->buf);
    return m->buf;
  }
  if (m->buf->resizable) {
    ts_buffer_dup(m->buf);
    return m->buf;
  }
  // `new WebAssembly.Memory({ initial })` without a maximum defaults to 65536
  // pages (4 GiB) in `build/new.rs`; WebAssembly spec requires an explicit
  // maximum for resizable buffers.
  if (m->max_pages >= 65536) {
    tsi_throw_named("TypeError", "WebAssembly.Memory.toResizableBuffer(): Memory must have a maximum");
  }
  int64_t have_bytes = ts_buffer_byte_length(m->buf);
  int64_t max_bytes = m->max_pages * TS_WASM_PAGE;
  TsBuffer *next = ts_buffer_new((double)have_bytes, (double)max_bytes, 1);
  if (have_bytes > 0) memcpy(next->data, m->buf->data, (size_t)have_bytes);
  tsi_buffer_detach(m->buf, NULL);
  ts_buffer_drop(m->buf);
  m->buf = next;
  ts_buffer_dup(m->buf);
  return m->buf;
}

int32_t ts_wasm_table_reserve(TsWasmTable *t, int64_t cap) {
  if (cap <= t->cap) return 1;
  if (cap > (int64_t)(SIZE_MAX / sizeof(void *))) return 0;
  size_t room = (size_t)cap;
  int32_t *idx = calloc(room, sizeof *idx);
  int32_t *ty = calloc(room, sizeof *ty);
  void **fp = calloc(room, sizeof *fp);
  if (!idx || !ty || !fp) {
    free(idx);
    free(ty);
    free(fp);
    return 0;
  }
  size_t live = (size_t)t->n;
  memcpy(idx, t->idx, live * sizeof *idx);
  memcpy(ty, t->ty, live * sizeof *ty);
  memcpy(fp, t->fp, live * sizeof *fp);
  if (t->owned) {
    free(t->idx);
    free(t->ty);
    free(t->fp);
  }
  t->idx = idx;
  t->ty = ty;
  t->fp = fp;
  t->cap = cap;
  t->owned = 1;
  return 1;
}

TsWasmExn *ts_wasm_exn_new(int32_t tag, int32_t n) {
  TsWasmExn *e = tsi_xalloc_uninit_k(sizeof(TsWasmExn), TS_K_OBJECT);
  e->rc = 1;
  e->kind = TS_OBJ_WASM_EXN;
  e->tag = tag;
  e->n = n;
  e->vals = n > 0 ? tsi_xalloc_k((size_t)n * sizeof(int64_t), TS_K_MISC) : NULL;
  return e;
}

void ts_wasm_exn_dup(TsWasmExn *e) {
  if (!e || e->rc == TS_RC_PERSISTENT) return;
  e->rc++;
}

void ts_wasm_exn_drop(TsWasmExn *e) {
  if (!e || e->rc == TS_RC_PERSISTENT) return;
  if (--e->rc > 0) return;
  if (e->vals) {
    tsi_stat_release((size_t)e->n * sizeof(int64_t));
    free(e->vals);
  }
  tsi_stat_release(sizeof(TsWasmExn));
#ifdef TS_RC_CHECK
  memset(e, TS_POISON, sizeof(TsWasmExn));
#endif
  free(e);
}

int64_t *ts_wasm_exn_vals(TsWasmExn *e) { return e->vals; }

TS_ELEM_OPS(ts_elem_wasm_exn, TsWasmExn, ts_wasm_exn_dup, ts_wasm_exn_drop);

// What the unwinder is carrying, as a tag, or -1 where it is not a wasm
// exception. A trap is an `Error` and a TypeScript `throw` is whatever the
// program threw; `try_table` catches neither, which is what the proposal says.
//
// The test is the counting pair the throw site handed over and not a field of
// the object. A value the compiler laid out keeps its count in the eight bytes
// *before* the pointer, so reading a kind word at offset four reads the
// Error's own first field: that answered whatever happened to be there, and a
// `catch_all` caught traps.
int32_t ts_wasm_exn_tag(void *v) {
  if (!v || tsi_exc_ops != &ts_elem_wasm_exn) return -1;
  return ((const TsWasmExn *)v)->tag;
}

[[noreturn]] void ts_wasm_throw(TsWasmExn *e) { ts_throw(e, &ts_elem_wasm_exn); }

// What `catch_ref` binds, with the runtime's own claim on it given up.
//
// This is what gives an `exnref` an owner. wasm has no way to release one, so
// the frame that catches by reference holds it in a slot of its own and drops
// it on the way out unless a `throw_ref` took it back. Leaving the runtime's
// slot pointing at it instead would mean the next throw freeing a value the
// handler is still reading.
// What a `try_table` does with an exception its clause list does not name.
//
// `resume` would be the LLVM instruction for it, and the personality routine
// this runtime uses treats a `catch` clause as a handler in the search phase,
// so resuming out of one leaves the two phases disagreeing about where the
// handler is. Raising it again is the shape the rest of this runtime already
// has for `catch (e) { throw e }`, and it is one allocation on a path a
// program takes when something has already gone wrong.
[[noreturn]] void ts_wasm_resume(void) {
  void *e = tsi_exc;
  const TsElemOps *ops = tsi_exc_ops;
  ts_throw(e, ops);
}

TsWasmExn *ts_wasm_exn_take(void) {
  void *e = tsi_exc;
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  return e;
}

[[noreturn]] void ts_wasm_exn_escape(void) {
  int32_t tag = ts_wasm_exn_tag(tsi_exc);
  ts_discard_exc();
  char msg[64];
  snprintf(msg, sizeof msg, "uncaught exception from a wasm module, tag %d", tag);
  tsi_throw_named("WebAssembly.Exception", msg);
}

int32_t ts_wasm_atomic_wait(void *p, int64_t expected, int64_t timeout_ns, int32_t bits) {
  return tsi_atomic_wait_at(p, expected, bits, timeout_ns);
}

int32_t ts_wasm_atomic_notify(void *p, int32_t count) {
  int64_t woke = tsi_atomic_notify_at(p, count < 0 ? 0 : count);
  return woke > INT32_MAX ? INT32_MAX : (int32_t)woke;
}

typedef struct {
  TsWasmThreadEntry entry;
  int32_t tid;
  int32_t arg;
} WasmThread;

// A thread of the module: its own arena for whatever the host helpers
// allocate on its behalf, then the module's entry, which wasi-libc's
// threaded build runs the new instance's start function and
// `wasi_thread_start` through.
static void *wasm_thread(void *p) {
  WasmThread t = *(WasmThread *)p;
  free(p);
  tsi_arena_adopt();
  t.entry(t.tid, t.arg);
  tsi_arena_retire();
  return NULL;
}

int32_t ts_wasi_thread_spawn(TsWasmMemory *m, TsWasmThreadEntry entry, int32_t arg) {
  (void)m;
  static int32_t next_tid = 1;
  WasmThread *t = malloc(sizeof *t);
  if (!t) return -ENOMEM;
  t->entry = entry;
  // Ids from one, below 2^29, as `wasi:thread-spawn` says a host hands out.
  int32_t tid = (__atomic_fetch_add(&next_tid, 1, __ATOMIC_RELAXED) & 0x1fffffff);
  if (tid == 0) tid = 1;
  t->tid = tid;
  t->arg = arg;
  pthread_t thread;
  // The thread owns `t` from the moment it exists and frees it as its
  // first act, so nothing here reads through it once `pthread_create` has
  // answered: under load the child ran first and the id answered was
  // whatever the allocator had written over the freed block, which
  // wasi-libc read as a failed spawn.
  int e = tsi_program_thread(&thread, 0, wasm_thread, t);
  if (e != 0) {
    free(t);
    return -e;
  }
  pthread_detach(thread);
  return tid;
}

[[noreturn]] void ts_wasm_trap(const char *message) {
  // `WebAssembly.RuntimeError`, by the name node gives it. A trap is an
  // ordinary exception: a `try` around the call takes it.
  tsi_throw_named("RuntimeError", message);
}
