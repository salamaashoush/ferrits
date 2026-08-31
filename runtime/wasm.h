// A wasm module's linear memory, as the object node hands out for one.
//
// The bytes are an `ArrayBuffer`, which is what a program reaches into with
// the views it already has. What is here on top of that is the one thing an
// ArrayBuffer cannot be: `memory.grow` answers a *different* buffer and
// detaches the one that was there, so `memory.buffer` has to be a question
// asked rather than a value held. That is node's own shape and the reason it
// is: a view a program took before a grow is invalid after it, and detaching
// is how the specification says so.
#ifndef TS_WASM_H
#define TS_WASM_H

#include "arraybuffer.h"
#include "rt.h"

typedef struct TsWasmMemory {
  int32_t rc;
  int32_t kind;
  // The bytes as they are now. Never NULL while the memory is live.
  TsBuffer *buf;
  // What the module's own limits allow, in pages. `grow` past it answers -1,
  // which is the answer the specification gives an implementation that cannot.
  int64_t max_pages;
} TsWasmMemory;

TsWasmMemory *ts_wasm_mem_new(int64_t pages, int64_t max_pages);
void ts_wasm_mem_dup(TsWasmMemory *m);
void ts_wasm_mem_drop(TsWasmMemory *m);
TsBuffer *ts_wasm_mem_buffer(TsWasmMemory *m);
int64_t ts_wasm_mem_size(TsWasmMemory *m);
int64_t ts_wasm_mem_grow(TsWasmMemory *m, int64_t delta);

[[noreturn]] void ts_wasm_trap(const char *message);

#endif
