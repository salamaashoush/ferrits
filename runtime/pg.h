// What the loop needs from the postgres client.
//
// One connection out of a pool is dedicated to `LISTEN` and watched by the
// loop, so its readiness is routed here the way every other watched descriptor
// in this runtime is: by the `kind` in the first eight bytes, in
// `runtime/async.c`. `runtime/pg.c` says why a listening connection cannot
// also run queries.
#ifndef TS_PG_H
#define TS_PG_H

#include <stdint.h>

void tsi_pg_event(void *tag, int32_t what, int32_t err);
void ts_pg_dup(void *p);
void ts_pg_drop(void *p);

#endif
