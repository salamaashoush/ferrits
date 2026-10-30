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

// Puts the handle under the record layer `tls.c` made over its descriptor,
// which the handle owns from here; `onhandshake` hears 0 or a negative errno
// once the handshake is over, `oncert` that a server's handshake has paused
// for a certificate, and `onsession` that a client has a session to keep.
// `resume` carries a paused handshake on once it has its answer.
typedef struct TsTlsOps TsTlsOps;
void tsi_stream_wrap_set_tls(TsStreamWrap *h, void *tls, const TsTlsOps *ops, void *onhandshake,
                             void *oncert, void *onsession);
void tsi_stream_wrap_tls_resume(TsStreamWrap *h);
void *tsi_stream_wrap_tls(const TsStreamWrap *h);
int tsi_stream_wrap_hand_over(TsStreamWrap *h, int *fd, void **tls, const TsTlsOps **ops);
int tsi_stream_wrap_fd(const TsStreamWrap *h);

int32_t tsi_stream_wrap_traced(const void *p);
void tsi_stream_wrap_trace(void *p, TsTrace *t);
void tsi_stream_wrap_release(void *p);
void tsi_stream_wrap_free(void *p);

#endif
