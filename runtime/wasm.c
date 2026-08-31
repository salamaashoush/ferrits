// WebAssembly's linear memory and its traps. `wasm.h` has the design.
#include "wasm.h"

#include "except.h"
#include "collections.h"

#include <stdio.h>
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
  int64_t have = ts_buffer_byte_length(m->buf) / TS_WASM_PAGE;
  if (delta < 0) return -1;
  int64_t want = have + delta;
  if (want > m->max_pages) return -1;
  // `transfer` is what detaches the old buffer, which is the observable half
  // of a grow: every view a program took before it reads `undefined`
  // afterwards, and every store through one is dropped. The bytes are copied
  // and the tail is zero, which `ts_buffer_new` gives through `calloc`.
  TsBuffer *next = ts_buffer_transfer(m->buf, (double)(want * TS_WASM_PAGE), 1, 1);
  ts_buffer_drop(m->buf);
  m->buf = next;
  return have;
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

[[noreturn]] void ts_wasm_trap(const char *message) {
  // `WebAssembly.RuntimeError`, by the name node gives it. A trap is an
  // ordinary exception: a `try` around the call takes it.
  tsi_throw_named("RuntimeError", message);
}
