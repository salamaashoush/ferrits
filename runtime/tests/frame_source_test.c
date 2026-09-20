#include "../frame.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

void ts_loop_pump(double ms);
uint64_t ts_await(TsPromise *promise);
TsPromise *ts_loop_frame_gap(double ms);

#define REQUIRE(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #condition); \
    exit(1); \
  } \
} while (0)

typedef struct Frame Frame;
struct Frame {
  TsiFrameRequest *handle;
  Frame *cancel_peer;
  Frame *next;
  Frame *previous;
  int ready;
  int dropped;
  bool creating;
  bool inside;
  bool alive_when_ready;
};

static void request_frame(Frame *frame, double delay, bool refed);

static void drop_frame(void *context) {
  Frame *frame = context;
  REQUIRE(!frame->inside && !frame->creating);
  REQUIRE(frame->handle == NULL);
  REQUIRE(frame->dropped == 0);
  frame->dropped++;
}

static void cancel_frame(Frame *frame) {
  TsiFrameRequest *handle = frame->handle;
  REQUIRE(handle);
  frame->handle = NULL;
  REQUIRE(tsi_frame_cancel(handle) == NULL);
}

static void ready_frame(void *context, double time_stamp) {
  Frame *frame = context;
  REQUIRE(!frame->creating && !frame->inside);
  REQUIRE(frame->handle && frame->ready == 0 && frame->dropped == 0);
  frame->handle = NULL;
  frame->inside = true;
  frame->ready++;
  REQUIRE(isfinite(time_stamp) && time_stamp >= 0);
  REQUIRE((tsi_loop_alive() != 0) == frame->alive_when_ready);
  if (frame->previous) REQUIRE(frame->previous->dropped == 1);
  if (frame->cancel_peer) {
    REQUIRE(frame->cancel_peer->ready == 0);
    cancel_frame(frame->cancel_peer);
    REQUIRE(frame->cancel_peer->dropped == 1);
  }
  if (frame->next) {
    request_frame(frame->next, 0, true);
    REQUIRE(frame->next->ready == 0 && frame->next->dropped == 0);
  }
  REQUIRE(frame->dropped == 0);
  frame->inside = false;
}

static void request_frame(Frame *frame, double delay, bool refed) {
  REQUIRE(!frame->handle && frame->ready == 0 && frame->dropped == 0);
  frame->creating = true;
  void *error = NULL;
  frame->handle = tsi_frame_request(delay, 0, refed, ready_frame, drop_frame, frame, &error);
  frame->creating = false;
  REQUIRE(frame->handle && error == NULL);
  REQUIRE(frame->ready == 0 && frame->dropped == 0);
}

static void drain_loop(void) {
  for (int turns = 0; tsi_loop_alive(); turns++) {
    REQUIRE(turns < 32);
    tsi_loop_turn();
  }
}

static void deferred_delivery_and_fractional_delays(void) {
  const double delays[] = {0, 0.125, 0.5, 1.25};
  for (size_t i = 0; i < sizeof(delays) / sizeof(delays[0]); i++) {
    Frame frame = {0};
    request_frame(&frame, delays[i], true);
    REQUIRE(tsi_loop_alive());
    drain_loop();
    REQUIRE(frame.ready == 1 && frame.dropped == 1 && frame.handle == NULL);
    ts_loop_pump(0);
    REQUIRE(frame.ready == 1 && frame.dropped == 1);
  }
  puts("ok    zero and fractional frames defer delivery and drop after the consumed callback");
}

static void callback_mutations(void) {
  Frame peer = {0};
  Frame child = {0};
  Frame first = {.cancel_peer = &peer, .next = &child, .alive_when_ready = true};
  child.previous = &first;
  request_frame(&first, 0, true);
  request_frame(&peer, 0, true);
  drain_loop();
  REQUIRE(first.ready == 1 && first.dropped == 1);
  REQUIRE(peer.ready == 0 && peer.dropped == 1);
  REQUIRE(child.ready == 1 && child.dropped == 1);
  REQUIRE(!tsi_loop_alive());
  puts("ok    a frame can cancel its peer and register its successor without recursive delivery");
}

static void references_control_liveness(void) {
  Frame unreferenced = {0};
  request_frame(&unreferenced, 0, false);
  REQUIRE(!tsi_loop_alive());
  REQUIRE(unreferenced.ready == 0);
  ts_loop_pump(0);
  REQUIRE(unreferenced.ready == 1 && unreferenced.dropped == 1);

  Frame cancelled = {0};
  request_frame(&cancelled, 60000, true);
  REQUIRE(tsi_loop_alive());
  tsi_frame_ref(cancelled.handle, false);
  tsi_frame_ref(cancelled.handle, false);
  REQUIRE(!tsi_loop_alive());
  tsi_frame_ref(cancelled.handle, true);
  tsi_frame_ref(cancelled.handle, true);
  REQUIRE(tsi_loop_alive());
  cancel_frame(&cancelled);
  REQUIRE(cancelled.ready == 0 && cancelled.dropped == 1);
  REQUIRE(!tsi_loop_alive());

  Frame alongside = {.alive_when_ready = true};
  tsi_loop_ref();
  request_frame(&alongside, 0, false);
  tsi_loop_turn();
  REQUIRE(alongside.ready == 1 && alongside.dropped == 1);
  REQUIRE(tsi_loop_alive());
  tsi_loop_unref();
  REQUIRE(!tsi_loop_alive());
  puts("ok    frame references affect liveness without preventing driven delivery");
}

static void cancellation_releases_storage(void) {
  uint64_t before = ts_stats_live();
  for (int i = 0; i < 128; i++) {
    Frame frame = {0};
    request_frame(&frame, 0.5, true);
    REQUIRE(ts_stats_live() > before);
    cancel_frame(&frame);
    REQUIRE(frame.ready == 0 && frame.dropped == 1);
    REQUIRE(ts_stats_live() == before);
  }
  REQUIRE(!tsi_loop_alive());
  ts_loop_pump(0);
  REQUIRE(ts_stats_live() == before);
  puts("ok    cancelling frames releases their counted request and source storage");
}

typedef struct {
  void *handle;
  int fires;
  int dropped;
} Timer;

static void timer_drop(void *context) {
  Timer *timer = context;
  REQUIRE(timer->dropped == 0);
  timer->dropped++;
}

static void timer_ready(void *context) {
  Timer *timer = context;
  REQUIRE(timer->fires == 0);
  timer->fires++;
  tsi_repeat_cancel(timer->handle);
  timer->handle = NULL;
}

static void frame_gap_shares_the_loop(void) {
  Timer timer = {0};
  timer.handle = tsi_repeat_new(1, timer_ready, timer_drop, &timer);
  REQUIRE(timer.handle);
  TsPromise *gap = ts_loop_frame_gap(0.5);
  REQUIRE(gap && !ts_promise_settled(gap));
  REQUIRE(timer.fires == 0);
  REQUIRE(tsi_loop_alive());
  REQUIRE(ts_await(gap) == 0);
  REQUIRE(tsi_promise_state(gap) == 1);
  ts_promise_drop(gap);
  drain_loop();
  REQUIRE(timer.fires == 1 && timer.dropped == 1 && timer.handle == NULL);
  REQUIRE(!tsi_loop_alive());
  gap = ts_loop_frame_gap(0);
  REQUIRE(gap && !ts_promise_settled(gap));
  REQUIRE(ts_await(gap) == 0);
  REQUIRE(tsi_promise_state(gap) == 1);
  ts_promise_drop(gap);
  REQUIRE(!tsi_loop_alive());
  puts("ok    frame gaps start pending and coexist with the loop's timers");
}

int main(void) {
  alarm(30);
  tsi_loop_claim();
  REQUIRE(!tsi_loop_alive());
  deferred_delivery_and_fractional_delays();
  callback_mutations();
  references_control_liveness();
  cancellation_releases_storage();
  frame_gap_shares_the_loop();
  alarm(0);
  puts("frame source tests pass");
  return 0;
}
