#ifndef TS_FRAME_H
#define TS_FRAME_H

#include "async.h"

typedef struct TsiFrameRequest TsiFrameRequest;

// A successful request owns ctx until delivery or cancellation. Failure leaves
// ctx with the caller and returns an owned Error. Delivery consumes the handle
// before ready runs; ready follows the loop-source callback restrictions.
TsiFrameRequest *tsi_frame_request(double delay_ms, int32_t browser_owner, bool refed,
    void (*ready)(void *, double), void (*drop)(void *), void *ctx, void **error);
void tsi_frame_ref(TsiFrameRequest *request, bool refed);
// Consumes the handle even if the browser's physical cancellation fails.
// Any returned Error is owned by the caller; logical delivery is already stopped.
void *tsi_frame_cancel(TsiFrameRequest *request);

#endif
