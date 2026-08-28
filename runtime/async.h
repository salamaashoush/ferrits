// What the rest of the runtime needs from the loop.
#ifndef TS_ASYNC_H
#define TS_ASYNC_H

#include "pool.h"
#include "rt.h"

// Hands work to the threadpool on behalf of the current loop, opening its
// poller first so the completion has something to wake. Answers zero when the
// work could not be started, in which case the caller still owns it.
int tsi_loop_submit(TsWork *w);

typedef struct TsPromise TsPromise;

// A pending promise that will hold a string, and the two ways to settle one
// from outside the loop's own file. Both take the reference the caller holds
// rather than lending it, which is what a completion has to hand over.
TsPromise *tsi_promise_for_str(void);
void tsi_promise_settle_str(TsPromise *p, TsString *s);
void tsi_promise_settle_error(TsPromise *p, const char *message);
void ts_promise_dup(TsPromise *p);
void ts_promise_drop(TsPromise *p);

#endif
