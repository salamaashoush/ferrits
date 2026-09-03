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
#include "except.h"
#include "text.h"

#include <dlfcn.h>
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
