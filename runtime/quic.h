// node's QUIC binding: see `runtime/quic.c`.
#ifndef TS_QUIC_H
#define TS_QUIC_H

#include <stdint.h>

void ts_quic_endpoint_dup(void *p);
void ts_quic_endpoint_drop(void *p);
void tsi_quic_ready(void *tag, int32_t what);

#endif
