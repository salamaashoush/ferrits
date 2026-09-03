// `parseSync` in a loop, against the same addon node measures.
#include "shim.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
napi_value napi_register_module_v1(napi_env, napi_value);
napi_value napi_host_call(napi_value fn, size_t argc, napi_value *argv);
void napi_arena_reset(size_t);
size_t napi_arena_used(void);
static double now(void) {
  struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1e9 + t.tv_nsec;
}
int main(int argc, char **argv) {
  const char *src = argc > 1 ? argv[1] : "let x = 1";
  napi_value exports;
  napi_create_object(NULL, &exports);
  double r0 = now();
  napi_register_module_v1(NULL, exports);
  double r1 = now();
  napi_value fn, name, code;
  napi_get_named_property(NULL, exports, "parseSync", &fn);
  size_t base = napi_arena_used();
  int N = 2000;
  double best = 1e18;
  for (int rep = 0; rep < 5; rep++) {
    double t0 = now();
    for (int i = 0; i < N; i++) {
      napi_create_string_utf8(NULL, "test.js", NAPI_AUTO_LENGTH, &name);
      napi_create_string_utf8(NULL, src, NAPI_AUTO_LENGTH, &code);
      napi_value args[2] = { name, code };
      napi_value res = napi_host_call(fn, 2, args);
      napi_value prog;
      napi_get_named_property(NULL, res, "program", &prog);
      // The scope closes here, which is what a call site emits: the handles a
      // call made go back in one move rather than one at a time.
      napi_arena_reset(base);
    }
    double t1 = now();
    if (t1 - t0 < best) best = t1 - t0;
  }
  fprintf(stderr, "registration %.0f ns\nparseSync+program %.0f ns/call (%d bytes of source)\n",
          r1 - r0, best / N, (int)strlen(src));
  return 0;
}
