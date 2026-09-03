#ifndef SHIM_H
#define SHIM_H
#include <node_api.h>
#include <stdlib.h>
extern int napi_hits[];
extern const char *const *napi_names;
extern int napi_count;
void napi_report(const char *what);
extern int napi_trace;
napi_value napi_registered_module(napi_env, napi_value);
#endif
