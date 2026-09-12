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
// A shared memory, which threads read and write at once: the bytes never
// move, so a grow is a length that goes up in place rather than a new
// buffer, and the space is reserved at the start.
TsWasmMemory *ts_wasm_mem_new_shared(int64_t pages, int64_t max_pages);
// A memory the program made, handed to a module that imports one: held to
// the limits the module declared, as node's instantiation holds it, and
// counted for the module.
void ts_wasm_mem_bind(TsWasmMemory *m, int64_t min_pages, int64_t max_pages);
void ts_wasm_mem_dup(TsWasmMemory *m);
void ts_wasm_mem_drop(TsWasmMemory *m);
TsBuffer *ts_wasm_mem_buffer(TsWasmMemory *m);
int64_t ts_wasm_mem_size(TsWasmMemory *m);
int64_t ts_wasm_mem_grow(TsWasmMemory *m, int64_t delta);

// A table: per entry the function's index, one past its canonical type and
// its address, three arrays because `call_indirect` reads the type and the
// address and a `table.get` reads the index. The module's own storage holds
// the initial size, laid out while compiling so instantiation costs nothing;
// a grow past it moves the three to the heap.
typedef struct TsWasmTable {
  int32_t *idx;
  int32_t *ty;
  void **fp;
  int64_t n;
  int64_t cap;
  int32_t owned;
} TsWasmTable;

// Room for `cap` entries with the first `n` kept. 1 where the machine had
// it, 0 where it had not, which `table.grow` answers as -1.
int32_t ts_wasm_table_reserve(TsWasmTable *t, int64_t cap);

[[noreturn]] void ts_wasm_trap(const char *message);

// `memory.atomic.wait32` and `wait64` over an address in linear memory, and
// the `notify` that wakes them: the runtime's own parking lot.
int32_t ts_wasm_atomic_wait(void *p, int64_t expected, int64_t timeout_ns, int32_t bits);
int32_t ts_wasm_atomic_notify(void *p, int32_t count);

// `wasi.thread-spawn`: a thread running a second instance of the module
// over the same memory, which is the module's own thread entry handed the
// thread's id and its argument. Answers the id, or a negative errno.
typedef void (*TsWasmThreadEntry)(int32_t tid, int32_t arg);
int32_t ts_wasi_thread_spawn(TsWasmMemory *m, TsWasmThreadEntry entry, int32_t arg);

// A wasm exception: the tag it was thrown with and the values it carries.
//
// The tag is global across the program rather than a module's own index, so
// two modules that each declare a tag zero are two tags. `emit.rs` hands them
// out, which is the only place that sees every module at once.
//
// It travels through the unwinder a TypeScript `throw` uses, so a `try` around
// a wasm call takes one and a wasm `try_table` can let a TypeScript exception
// pass through. What tells them apart is the kind word, which is why the
// handler asks rather than assumes.
typedef struct TsWasmExn {
  int32_t rc;
  int32_t kind;
  int32_t tag;
  int32_t n;
  int64_t *vals;
} TsWasmExn;

TsWasmExn *ts_wasm_exn_new(int32_t tag, int32_t n);
void ts_wasm_exn_dup(TsWasmExn *e);
void ts_wasm_exn_drop(TsWasmExn *e);
// Where the payload lives, for the throw site to fill and a handler to read.
int64_t *ts_wasm_exn_vals(TsWasmExn *e);
// The tag of the value being handled, or -1 where it is not a wasm exception
// at all: a trap, or something TypeScript threw. `catch_all` takes neither,
// which is what the proposal says.
int32_t ts_wasm_exn_tag(void *v);
[[noreturn]] void ts_wasm_throw(TsWasmExn *e);
TsWasmExn *ts_wasm_exn_take(void);
[[noreturn]] void ts_wasm_resume(void);

// A wasm exception nothing in the module caught, at the boundary where it
// would otherwise cross into TypeScript as itself.
//
// Node hands out a `WebAssembly.Exception`, whose `name` and `message` are
// both `undefined` and whose payload is read with `getArg`. There is one error
// class here, so what crosses is an `Error` named for it. Letting the object
// through as it is would be worse than either: a `catch (e)` reads `e.name`
// at an `Error`'s offset, and a `TsWasmExn` has something else there.
[[noreturn]] void ts_wasm_exn_escape(void);

#endif
