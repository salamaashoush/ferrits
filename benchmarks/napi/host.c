// Registration, then a call with string arguments, then the stub report: what
// a real workload asks for beyond what registration did.
#include "shim.h"
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <stdlib.h>
#include <stdio.h>
napi_value napi_register_module_v1(napi_env, napi_value) __attribute__((weak));
napi_value napi_host_call(napi_value fn, size_t argc, napi_value *argv);
void napi_dump_exports(napi_value);
size_t napi_arena_used(void);
static double now(void) {
  struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1e9 + t.tv_nsec;
}
int main(int argc, char **argv) {
  extern int napi_trace; napi_trace = getenv("NAPI_TRACE") != NULL;
  napi_value exports;
  napi_create_object(NULL, &exports);
  // Either entry: the v1 symbol the linker resolved, or the module a
  // constructor already handed over before `main`.
  if (napi_register_module_v1) napi_register_module_v1(NULL, exports);
  else if (!napi_registered_module(NULL, exports)) { fprintf(stderr, "NOENTRY\n"); return 3; }
  if (argc < 2) { napi_dump_exports(exports); napi_report("registration"); return 0; }
  napi_value fn;
  napi_get_named_property(NULL, exports, argv[1], &fn);
  napi_valuetype t; napi_typeof(NULL, fn, &t);
  if (t != napi_function) { fprintf(stderr, "NOTAFUNCTION %s\n", argv[1]); return 4; }
  // An argument that is entirely a number crosses as one, so `add 2 3` is the
  // call it looks like and `parseSync a.js 'let x = 1'` is still two strings.
  napi_value args[8];
  int n = 0;
  for (int i = 2; i < argc && n < 8; i++, n++) {
    char *end;
    double d = strtod(argv[i], &end);
    if (*argv[i] && !*end) napi_create_double(NULL, d, &args[n]);
    else napi_create_string_utf8(NULL, argv[i], NAPI_AUTO_LENGTH, &args[n]);
  }
  fprintf(stderr, "calling %s with %d arg(s)\n", argv[1], n);
  extern int napi_trace; napi_trace = getenv("NAPI_TRACE") != NULL;
  double t0 = now();
  napi_value r = napi_host_call(fn, n, args);
  double t1 = now();
  napi_valuetype rt; napi_typeof(NULL, r, &rt);
  fprintf(stderr, "RESULT type %d in %.0f ns, %zu handles\n", rt, t1 - t0, napi_arena_used());
  if (rt == napi_object && argc > 1) napi_dump_exports(r);
  if (rt == napi_number) {
    double d = 0; napi_get_value_double(NULL, r, &d);
    printf("%g\n", d);
  }
  if (rt == napi_string) {
    size_t n = 0; napi_get_value_string_utf8(NULL, r, NULL, 0, &n);
    char *buf = malloc(n + 1);
    napi_get_value_string_utf8(NULL, r, buf, n + 1, &n);
    printf("%s\n", buf);
  }
  if (getenv("NAPI_GET")) {
    napi_value f; napi_get_named_property(NULL, r, getenv("NAPI_GET"), &f);
    napi_valuetype ft; napi_typeof(NULL, f, &ft);
    fprintf(stderr, "GET %s -> type %d\n", getenv("NAPI_GET"), ft);
    if (ft == napi_string) {
      size_t n = 0; napi_get_value_string_utf8(NULL, f, NULL, 0, &n);
      char *buf = malloc(n + 1);
      napi_get_value_string_utf8(NULL, f, buf, n + 1, &n);
      printf("%s\n", buf);
    }
  }
  napi_report(argv[1]);
  return 0;
}
