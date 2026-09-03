// `node:ffi`, which is three calls and no marshalling.
//
// What is here is opening a library and resolving a symbol. What is
// deliberately not here is anything that runs at a call: a signature this
// compiler read is emitted as an LLVM `call` through the address below, with
// the argument types the signature named, which is the same instruction the C
// would have written. Node builds every call through libffi's generic path
// instead and measures 15.19 ns against a C `dlsym` loop's 1.28.
//
// A signature the compiler cannot read is a compile error naming it, which is
// what makes that safe. There is no cif here to fall back to.
#include "rt.h"
#include "bigint.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include <dlfcn.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

// `dlerror` into a buffer, because the next `dl` call may replace it and the
// throw allocates.
[[noreturn]] static void fail_dl(const char *what, const char *name) {
  const char *why = dlerror();
  char msg[512];
  snprintf(msg, sizeof msg, "%s `%s`: %s", what, name, why ? why : "unknown error");
  tsi_throw_message(msg);
}

// The open library, counted, so that the last reference to it is what closes
// it and a symbol resolved out of it cannot outlive the image it points into.
typedef struct TsLibrary {
  int32_t rc;
  int32_t kind;
  void *handle;
} TsLibrary;

void ts_ffi_dup(void *p) {
  TsLibrary *l = p;
  if (!l || l->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (l->rc < 0) rc_fail("dup of a library whose count is already negative", l);
  if (l->kind != TS_OBJ_LIBRARY)
    rc_fail("dup of a library with a corrupt kind, probably already freed", l);
#endif
  l->rc++;
}

void ts_ffi_drop(void *p) {
  TsLibrary *l = p;
  if (!l || l->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (l->rc < 0) rc_fail("drop of a library whose count is already negative", l);
  if (l->kind != TS_OBJ_LIBRARY)
    rc_fail("drop of a library with a corrupt kind, probably already freed", l);
#endif
  if (--l->rc > 0) return;
  // The wrapper goes and the library stays. Every address `dlsym` handed over
  // is a bare pointer into the image, held in a record that knows nothing
  // about this object, so a `dlclose` here unmaps memory a later call jumps
  // into: `const { functions } = dlopen(...)` drops the handle at the
  // destructure and the first call then faulted. Node keeps a library loaded
  // for as long as the process holds it too; `close` is the program saying it
  // is done, and node's own documentation makes that the caller's risk.
  ts_free(l, (int64_t)sizeof *l);
}

TS_ELEM_OPS(ts_elem_library, void, ts_ffi_dup, ts_ffi_drop);

// `dlopen(path)`. A null path is the running image, which is what node's
// `dlopen(null)` means and what a program reaching for a symbol libc already
// exports wants.
void *ts_ffi_open(TsString *path) {
  const char *p = path ? ts_str_flatten(path) : NULL;
  // `RTLD_NOW` rather than lazy, because a symbol that is not there should say
  // so at the open rather than at the first call, where the caller has no way
  // to catch it: the call is an instruction and not a runtime helper.
  void *h = dlopen(p, RTLD_NOW | RTLD_LOCAL);
  if (!h) fail_dl("cannot open", p ? p : "(the running image)");
  TsLibrary *l = ts_alloc((int64_t)sizeof(TsLibrary));
  l->rc = 1;
  l->kind = TS_OBJ_LIBRARY;
  l->handle = h;
  return l;
}

// `lib.close()`, which node has and which is not the counting pair: a program
// may close a library it still holds a reference to, and every symbol out of
// it is then an address into an unmapped page. That is node's semantics and
// this does not improve on it.
void ts_ffi_close(void *p) {
  TsLibrary *l = p;
  if (l && l->handle) {
    dlclose(l->handle);
    l->handle = NULL;
  }
}

// One symbol. The address is what the call is emitted through, so a name the
// library does not have stops the program here rather than jumping to zero.
void *ts_ffi_sym(void *p, TsString *name) {
  TsLibrary *l = p;
  if (!l || !l->handle) tsi_throw_message("the library is closed");
  const char *n = ts_str_flatten(name);
  // `dlerror` is cleared first, because a symbol whose address is genuinely
  // null is not an error and the message is the only way to tell.
  dlerror();
  void *sym = dlsym(l->handle, n);
  // A null address is refused whether or not `dlerror` says anything. The
  // alternative is a call that jumps to zero, which is a segmentation fault
  // several statements after the mistake and with nothing naming it; there is
  // no symbol at address zero for this to be wrong about.
  if (!sym) fail_dl("no symbol", n);
  return sym;
}

// The same address as a number rather than as something to call, which is
// what `getSymbol` and `dlsym` answer: a `pointer` crosses as a `bigint` here
// and this is the integer that goes into one. A separate entry point rather
// than a cast at the call, so the type the table declares is the type the C
// returns and `abi-check` can hold the two together.
int64_t ts_ffi_addr(void *p, TsString *name) {
  return (int64_t)(intptr_t)ts_ffi_sym(p, name);
}

// Reading and writing through an address, which is what node's `get*`/`set*`
// are. A `pointer` crosses as a `bigint` and this is what it points at.
//
// There is nothing here to check and node checks nothing either: the address
// came from C and only the program knows what is behind it. What this runtime
// does guarantee is the width and the endianness, which are the machine's.
#define TS_FFI_GET(name, type, ret)                                    \
  ret ts_ffi_get_##name(int64_t at, double off) {                      \
    type v;                                                            \
    memcpy(&v, (const char *)(intptr_t)at + (ptrdiff_t)off, sizeof v); \
    return (ret)v;                                                     \
  }

#define TS_FFI_SET(name, type, arg)                                    \
  void ts_ffi_set_##name(int64_t at, double off, arg v) {              \
    type t = (type)v;                                                  \
    memcpy((char *)(intptr_t)at + (ptrdiff_t)off, &t, sizeof t);       \
  }

TS_FFI_GET(i8, int8_t, double)
TS_FFI_GET(u8, uint8_t, double)
TS_FFI_GET(i16, int16_t, double)
TS_FFI_GET(u16, uint16_t, double)
TS_FFI_GET(i32, int32_t, double)
TS_FFI_GET(u32, uint32_t, double)
TS_FFI_GET(i64, int64_t, int64_t)
TS_FFI_GET(u64, uint64_t, int64_t)
TS_FFI_GET(f32, float, double)
TS_FFI_GET(f64, double, double)

TS_FFI_SET(i8, int8_t, double)
TS_FFI_SET(u8, uint8_t, double)
TS_FFI_SET(i16, int16_t, double)
TS_FFI_SET(u16, uint16_t, double)
TS_FFI_SET(i32, int32_t, double)
TS_FFI_SET(u32, uint32_t, double)
TS_FFI_SET(i64, int64_t, int64_t)
TS_FFI_SET(u64, uint64_t, int64_t)
TS_FFI_SET(f32, float, double)
TS_FFI_SET(f64, double, double)

// C's memory as this runtime's, which is a copy. A view over it would be a
// `TsArray` whose payload the allocator never issued, and every count, every
// resize and every `--stats` figure is written against memory this runtime
// owns.
TsArray *ts_ffi_to_bytes(int64_t at, double len) {
  int64_t n = (int64_t)len;
  TsArray *out = ts_array_new(1, n, NULL);
  if (n > 0) memcpy(out->data, (const void *)(intptr_t)at, (size_t)n);
  return out;
}

// A NUL-terminated string at an address.
//
// `null` for a null address, which is what node answers rather than throwing:
// a C function that has nothing to say returns zero and a program compares
// against it. Everything else is the caller's risk and node's own
// documentation says so.
void *ts_ffi_to_string(int64_t at) {
  if (!at) return tsi_null;
  const char *p = (const char *)(intptr_t)at;
  size_t n = strlen(p);
  char *bytes = NULL;
  TsString *out = tsi_str_grow((int64_t)n, &bytes);
  memcpy(bytes, p, n);
  out->len = (int64_t)n;
  out->u16len = u16_len_of(bytes, (int64_t)n);
  return out;
}

// The other direction: this runtime's bytes into memory C owns. The caller
// supplies the address and the room, which is node's own shape and the only
// one that can be safe: nothing here may hand out the address of its own
// memory, the allocator being free to move or free it.
void ts_ffi_export_bytes(TsArray *a, int64_t at, double len) {
  size_t room = (size_t)(int64_t)len;
  size_t n = (size_t)a->len;
  if (n > room) tsi_throw_message("the destination is smaller than the value");
  memcpy((void *)(intptr_t)at, a->data, n);
}

void ts_ffi_export_string(TsString *s, int64_t at, double len) {
  size_t room = (size_t)(int64_t)len;
  size_t n = (size_t)s->len;
  // The terminator is node's: `exportString` writes one where there is room,
  // which is what makes the result something C's own string functions read.
  if (n + 1 > room) tsi_throw_message("the destination is smaller than the string");
  memcpy((void *)(intptr_t)at, ts_str_flatten(s), n);
  ((char *)(intptr_t)at)[n] = 0;
}

// A pool of thunks for one C signature, written into the module by the
// emitter. The descriptor is what the compiler hands over: where the closures
// go, the thunk that reads each slot, and how many there are.
typedef struct TsFfiPool {
  void **slots;
  void *const *thunks;
  int64_t count;
} TsFfiPool;

// `lib.registerCallback(fn, signature)`.
//
// A C callback is one word and a closure here is two, so the second has to be
// carried somewhere. `node:sqlite` puts it in the `void *` its own API takes;
// there is no such slot here, so the thunk's identity is what carries it: each
// one knows its index and reads the closure out of that slot. libffi writes a
// trampoline at run time instead and needs memory that is both writable and
// executable to do it.
int64_t ts_ffi_register(void *p, void *closure) {
  TsFfiPool *pool = p;
  for (int64_t i = 0; i < pool->count; i++) {
    if (pool->slots[i]) continue;
    pool->slots[i] = closure;
    return (int64_t)(intptr_t)pool->thunks[i];
  }
  ts_closure_drop(closure);
  char msg[160];
  snprintf(msg, sizeof msg,
           "%lld callbacks of this signature are already registered, which is all "
           "this compiler emitted thunks for",
           (long long)pool->count);
  tsi_throw_message(msg);
}

// The other half, which frees the slot and lets go of the closure. A pointer
// already handed to C stays valid until then, and node's own documentation
// says calling one after this is undefined.
void ts_ffi_unregister(void *p, int64_t address) {
  TsFfiPool *pool = p;
  for (int64_t i = 0; i < pool->count; i++) {
    if ((int64_t)(intptr_t)pool->thunks[i] != address) continue;
    if (pool->slots[i]) ts_closure_drop(pool->slots[i]);
    pool->slots[i] = NULL;
    return;
  }
}

// An address as a value a program can hold: a `bigint`, or `null` where it is
// zero. Node's own declaration says `bigint | null` for a `pointer` answer and
// it is right to: `malloc` can fail, and a program that must check gets a
// type that makes it.
void *ts_ffi_ptr_value(int64_t at) {
  if (!at) return tsi_null;
  return ts_bigint_from_i64(at);
}

// `ffi.suffix`, which is what a program building a portable path reads.
TsString *ts_ffi_suffix(void) {
#if defined(__APPLE__)
  return ts_str_new_lit("dylib");
#elif defined(_WIN32)
  return ts_str_new_lit("dll");
#else
  return ts_str_new_lit("so");
#endif
}
