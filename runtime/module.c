// `node:module`, the part that answers as the program runs.
//
// The compile cache is a cache of compiled JavaScript, and what it would hold
// is already in the binary. Node has a status for a cache that is switched
// off, which is what `NODE_DISABLE_COMPILE_CACHE` answers, and that is the
// one given here: nothing is written and no directory is named.

#include "rt.h"
#include "text.h"

// In the layout's order, which is alphabetical, with the word that says which
// members are there: one bit a member, in that order. `directory` is never
// set, as node's is not where the cache is off, so it is not a key either.
typedef struct {
  TsString *directory;
  TsString *message;
  double status;
  int32_t present;
} TsRecCompileCache;

enum {
  TS_COMPILE_CACHE_DISABLED = 3,
  TS_COMPILE_CACHE_HAS_MESSAGE = 1 << 1,
  TS_COMPILE_CACHE_HAS_STATUS = 1 << 2,
};

TsRecCompileCache *ts_module_enable_compile_cache(const TsElemOps *ops) {
  (void)ops;
  TsRecCompileCache *r = ts_alloc((int64_t)sizeof *r);
  r->status = TS_COMPILE_CACHE_DISABLED;
  r->directory = NULL;
  r->present = TS_COMPILE_CACHE_HAS_MESSAGE | TS_COMPILE_CACHE_HAS_STATUS;
  r->message = ts_str_new_lit("Disabled: a compiled program has no compile cache");
  return r;
}

void ts_module_flush_compile_cache(void) {}

TsString *ts_module_compile_cache_dir(void) { return NULL; }
