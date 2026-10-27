// A descriptor read and written by callbacks, which `stream_wrap.c` is. The
// loop routes a poller wake to one by the `kind` in its first eight bytes, and
// the cycle collector traces the functions it holds.
#ifndef TS_STREAM_WRAP_H
#define TS_STREAM_WRAP_H

#include "rt.h"

typedef struct TsStreamWrap TsStreamWrap;

void ts_stream_wrap_dup(void *p);
void ts_stream_wrap_drop(void *p);

// The handle owns `fd` from here, and makes it non-blocking.
TsStreamWrap *tsi_stream_wrap_new(int fd);

void tsi_stream_wrap_ready(void *tag, int32_t what);

int32_t tsi_stream_wrap_traced(const void *p);
void tsi_stream_wrap_trace(void *p, TsTrace *t);
void tsi_stream_wrap_release(void *p);
void tsi_stream_wrap_free(void *p);

#endif
