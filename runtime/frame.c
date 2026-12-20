#include "frame.h"
#include "except.h"

#include <math.h>

#ifdef TS_BROWSER
#include "dom.h"
#endif

double ts_perf_now(void);

struct TsiFrameRequest {
  TsiLoopSource *source;
  void (*ready)(void *, double);
  void (*drop)(void *);
  void *ctx;
#ifdef TS_BROWSER
  struct TsiFrameRequest *next;
  uint64_t id;
  double time_stamp;
#endif
};

#ifdef TS_BROWSER
static TsiFrameRequest *requests;
static uint64_t next_id = 1;

static void unlink_request(TsiFrameRequest *request) {
  for (TsiFrameRequest **at = &requests; *at; at = &(*at)->next) {
    if (*at == request) { *at = request->next; break; }
  }
}

TS_WEB_EXPORT("ferrits_frame") void tsi_web_frame(double id, double delta_ms) {
  for (TsiFrameRequest *request = requests; request; request = request->next) {
    if ((double)request->id != id || !request->source) continue;
    request->time_stamp = ts_perf_now() + delta_ms;
    tsi_loop_source_schedule(request->source, 0);
    return;
  }
}
#endif

static void release_request(void *context) {
  TsiFrameRequest *request = context;
#ifdef TS_BROWSER
  unlink_request(request);
#endif
  if (request->drop) request->drop(request->ctx);
  tsi_bump_free(request, sizeof(*request));
}

static double deliver_frame(void *context) {
  TsiFrameRequest *request = context;
  TsiLoopSource *source = request->source;
  request->source = NULL;
  tsi_loop_source_remove(source);
#ifdef TS_BROWSER
  double time_stamp = request->time_stamp;
#else
  double time_stamp = ts_perf_now();
#endif
  request->ready(request->ctx, time_stamp);
  return -1;
}

TsiFrameRequest *tsi_frame_request(double delay_ms, int32_t browser_owner, bool refed,
    void (*ready)(void *, double), void (*drop)(void *), void *ctx, void **error) {
  *error = NULL;
  if (!ready || !isfinite(delay_ms) || delay_ms < 0) {
    *error = tsi_error_named("RangeError", "frame delay must be finite and nonnegative");
    return NULL;
  }
#ifdef TS_BROWSER
  if (next_id > UINT64_C(9007199254740991)) {
    *error = tsi_error_named("RangeError", "frame request identifiers exhausted");
    return NULL;
  }
#else
  (void)browser_owner;
#endif
  TsiFrameRequest *request = tsi_bump_k(sizeof(*request), TS_K_MISC);
  *request = (TsiFrameRequest){.ready = ready, .drop = drop, .ctx = ctx};
  request->source = tsi_loop_source_new(deliver_frame, release_request, request);
  if (!request->source) {
    tsi_bump_free(request, sizeof(*request));
    *error = tsi_error_named("Error", "the frame source could not be registered");
    return NULL;
  }
  tsi_loop_source_ref(request->source, refed);
#ifdef TS_BROWSER
  request->id = next_id++;
  request->next = requests;
  requests = request;
  tsi_loop_source_schedule(request->source, -1);
  int32_t failure = 0;
  tsi_web_request_frame((double)request->id, browser_owner, &failure);
  if (failure) {
    *error = tsi_js_error(failure);
    request->drop = NULL;
    tsi_loop_source_remove(request->source);
    return NULL;
  }
#else
  tsi_loop_source_schedule(request->source, delay_ms);
#endif
  return request;
}

void tsi_frame_ref(TsiFrameRequest *request, bool refed) {
  if (request) tsi_loop_source_ref(request->source, refed);
}

void *tsi_frame_cancel(TsiFrameRequest *request) {
  if (!request) return NULL;
  void *error = NULL;
#ifdef TS_BROWSER
  unlink_request(request);
  int32_t failure = 0;
  tsi_web_cancel_frame((double)request->id, &failure);
  if (failure) error = tsi_js_error(failure);
#endif
  tsi_loop_source_remove(request->source);
  return error;
}

static void settle_gap(void *context, double time_stamp) {
  (void)time_stamp;
  tsi_promise_settle_void(context);
}

static void release_gap(void *context) { ts_promise_drop(context); }

TsPromise *ts_loop_frame_gap(double ms) {
  TsPromise *promise = tsi_promise_for_void();
  void *error = NULL;
  if (tsi_frame_request(ms, 0, true, settle_gap, release_gap, promise, &error))
    ts_promise_dup(promise);
  else tsi_promise_reject_owned(promise, error);
  return promise;
}
