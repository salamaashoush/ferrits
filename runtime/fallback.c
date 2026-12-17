// What the emitter writes when a program needs it, for a program that does
// not, and for the runtime's own tests, which have no emitted module at all.
//
// Weak definitions, so a program's own wins at the link. They used to be weak
// references left undefined, which ELF resolves to null and Mach-O's linker
// refuses. They are a unit of their own because a table defined beside the
// code that indexes it is a one-element array there: `tsi_trace_table[id]`
// is then an access past its end, which UBSan reports and LLVM may assume
// never happens. Hidden, so dyld has no weak symbol to coalesce at launch.

#include "rt.h"

typedef void *(*TsCloneFn)(void *, void *);

extern const TsTraceEntry tsi_trace_table[1];
extern const int32_t tsi_trace_count;
extern const TsElemOps *const tsi_desc_ops[1];
extern const int32_t tsi_desc_count;
extern const TsCloneFn tsi_desc_clone[1];
extern const int32_t tsi_desc_clone_count;
extern const int64_t tsi_layout_to_desc[1];
extern const int32_t tsi_layout_to_desc_count;

__attribute__((weak, visibility("hidden"))) const TsTraceEntry tsi_trace_table[1];
__attribute__((weak, visibility("hidden"))) const int32_t tsi_trace_count = 0;
__attribute__((weak, visibility("hidden"))) const TsElemOps *const tsi_desc_ops[1];
__attribute__((weak, visibility("hidden"))) const int32_t tsi_desc_count = 0;
__attribute__((weak, visibility("hidden"))) const TsCloneFn tsi_desc_clone[1];
__attribute__((weak, visibility("hidden"))) const int32_t tsi_desc_clone_count = 0;
__attribute__((weak, visibility("hidden"))) const int64_t tsi_layout_to_desc[1] = { -1 };
__attribute__((weak, visibility("hidden"))) const int32_t tsi_layout_to_desc_count = 0;

int32_t tsi_guard(void (*)(void *), void *);
void tsi_protect(void (*)(void *), void (*)(void *), void *);
int32_t tsi_ops_is_error(const TsElemOps *);
int32_t tsi_desc_is_error(int64_t);
int64_t tsi_desc_resolve(void *, int64_t);

__attribute__((weak, visibility("hidden"))) int32_t tsi_guard(void (*fn)(void *), void *arg) {
  fn(arg);
  return 0;
}

__attribute__((weak, visibility("hidden"))) void tsi_protect(void (*body)(void *), void (*cleanup)(void *), void *arg) {
  body(arg);
  cleanup(arg);
}

__attribute__((weak, visibility("hidden"))) int32_t tsi_ops_is_error(const TsElemOps *ops) {
  (void)ops;
  return 0;
}

__attribute__((weak, visibility("hidden"))) int32_t tsi_desc_is_error(int64_t id) {
  (void)id;
  return 0;
}

__attribute__((weak, visibility("hidden"))) int64_t tsi_desc_resolve(void *v, int64_t id) {
  (void)v;
  return id;
}

__attribute__((weak, visibility("hidden"))) void *tsi_desc_identity(void *v, int64_t id) {
  (void)id;
  return v;
}

__attribute__((weak, visibility("hidden"))) int32_t tsi_desc_assignable(int64_t got, int64_t want) {
  return got == want;
}

__attribute__((weak, visibility("hidden"))) void tsi_plain_drop(void *p) {
  (void)p;
}

__attribute__((weak, visibility("hidden"))) void *tsi_plain_clone(void *p, void *memo) {
  (void)p;
  (void)memo;
  return NULL;
}

__attribute__((weak, visibility("hidden"))) void tsi_desc_drop(void *p) {
  (void)p;
}

__attribute__((weak, visibility("hidden"))) void tsi_desc_boxed_drop(void *p) {
  (void)p;
}

__attribute__((weak, visibility("hidden"))) void *tsi_iface_desc_to_unknown(void *p) {
  (void)p;
  return NULL;
}

__attribute__((weak, visibility("hidden"))) int32_t tsi_iface_desc_is_wrapped(void *p) {
  (void)p;
  return 0;
}

__attribute__((weak, visibility("hidden"))) int32_t tsi_iface_desc_unwrap(void *p, void **out) {
  (void)p;
  *out = NULL;
  return 0;
}
