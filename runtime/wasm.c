// WebAssembly's linear memory and its traps. `wasm.h` has the design.
#include "wasm.h"

#include "except.h"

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

[[noreturn]] void ts_wasm_trap(const char *message) {
  // `WebAssembly.RuntimeError`, by the name node gives it. A trap is an
  // ordinary exception: a `try` around the call takes it.
  tsi_throw_named("RuntimeError", message);
}
