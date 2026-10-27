#include "../async.h"
#include "../stream_wrap.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

void ts_loop_pump(double ms);
uint64_t ts_await(TsPromise *promise);
void ts_stream_wrap_on_read(TsStreamWrap *h, void *cb);
double ts_stream_wrap_read_start(TsStreamWrap *h);
double ts_stream_wrap_read_stop(TsStreamWrap *h);

#define REQUIRE(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #condition); \
    exit(1); \
  } \
} while (0)

typedef struct Source Source;
struct Source {
  TsiLoopSource *handle;
  Source *other;
  Source *spawn_poll;
  Source *spawn_drop;
  double (*action)(Source *);
  TsPromise *promise;
  int polls;
  int drops;
  int inside;
};

static void register_source(Source *source);

static void drop_source(void *context) {
  Source *source = context;
  REQUIRE(!source->inside);
  REQUIRE(source->drops == 0);
  source->drops++;
  if (source->spawn_drop) register_source(source->spawn_drop);
}

static double poll_source(void *context) {
  Source *source = context;
  REQUIRE(!source->inside && source->drops == 0);
  source->inside = 1;
  source->polls++;
  REQUIRE(source->polls < 16);
  double delay = source->action ? source->action(source) : -1;
  source->inside = 0;
  return delay;
}

static void register_source(Source *source) {
  REQUIRE(!source->handle && source->polls == 0 && source->drops == 0);
  source->handle = tsi_loop_source_new(poll_source, drop_source, source);
  REQUIRE(source->handle);
}

static void remove_source(Source *source) {
  TsiLoopSource *handle = source->handle;
  REQUIRE(handle);
  source->handle = NULL;
  tsi_loop_source_remove(handle);
}

static double self_remove(Source *source) {
  remove_source(source);
  REQUIRE(source->inside && source->drops == 0);
  return 0;
}

static void self_removal(void) {
  Source source = {.action = self_remove};
  REQUIRE(!tsi_loop_alive());
  register_source(&source);
  REQUIRE(tsi_loop_alive());
  tsi_loop_turn();
  REQUIRE(source.polls == 1 && source.drops == 1);
  REQUIRE(!tsi_loop_alive());
  ts_loop_pump(0);
  REQUIRE(source.polls == 1 && source.drops == 1);
  puts("ok    source self-removal defers one drop until poll returns");
}

static double mutate_sources(Source *source) {
  if (source->other) {
    REQUIRE(source->other->polls == 0);
    remove_source(source->other);
    REQUIRE(source->other->drops == 1);
  }
  if (source->spawn_poll) register_source(source->spawn_poll);
  return self_remove(source);
}

static void registration_and_removal(void) {
  Source from_poll = {.action = self_remove};
  Source from_drop = {.action = self_remove};
  Source other = {0};
  Source actor = {.other = &other, .spawn_poll = &from_poll,
    .spawn_drop = &from_drop, .action = mutate_sources};
  register_source(&actor);
  register_source(&other);
  tsi_loop_turn();
  REQUIRE(actor.polls == 1 && actor.drops == 1);
  REQUIRE(other.polls == 0 && other.drops == 1);
  REQUIRE(from_poll.handle && from_drop.handle);
  REQUIRE(from_poll.polls == 0 && from_drop.polls == 0);
  tsi_loop_turn();
  REQUIRE(from_poll.polls == 1 && from_poll.drops == 1);
  REQUIRE(from_drop.polls == 0);
  tsi_loop_turn();
  REQUIRE(from_drop.polls == 1 && from_drop.drops == 1);
  REQUIRE(!tsi_loop_alive());
  puts("ok    source callbacks remove peers and register from poll and drop");
}

static double override_schedule(Source *source) {
  if (source->polls == 1) {
    tsi_loop_source_schedule(source->handle, 0);
    tsi_loop_source_schedule(source->handle, -1);
    return 0;
  }
  if (source->polls == 2) {
    tsi_loop_source_schedule(source->handle, 0);
    return -1;
  }
  return self_remove(source);
}

static void schedule_precedence(void) {
  Source source = {.action = override_schedule};
  register_source(&source);
  ts_loop_pump(0);
  REQUIRE(source.polls == 1 && source.drops == 0);
  for (int i = 0; i < 4; i++) ts_loop_pump(0);
  REQUIRE(source.polls == 1);
  tsi_loop_source_schedule(source.handle, 0);
  ts_loop_pump(0);
  REQUIRE(source.polls == 2 && source.drops == 0);
  ts_loop_pump(0);
  REQUIRE(source.polls == 3 && source.drops == 1);
  REQUIRE(!tsi_loop_alive());
  puts("ok    explicit source scheduling overrides poll results in both directions");
}

static void reference_liveness(void) {
  Source source = {0};
  register_source(&source);
  tsi_loop_source_ref(source.handle, 0);
  tsi_loop_source_ref(source.handle, 0);
  REQUIRE(!tsi_loop_alive());
  ts_loop_pump(0);
  REQUIRE(source.polls == 1 && source.drops == 0);
  tsi_loop_source_ref(source.handle, 1);
  tsi_loop_source_ref(source.handle, 1);
  REQUIRE(tsi_loop_alive());
  tsi_loop_source_schedule(source.handle, 0);
  tsi_loop_turn();
  REQUIRE(source.polls == 2);
  tsi_loop_source_ref(source.handle, 0);
  REQUIRE(!tsi_loop_alive());
  remove_source(&source);
  REQUIRE(source.drops == 1 && !tsi_loop_alive());

  Source unreferenced = {.action = self_remove};
  Source keeper = {0};
  register_source(&unreferenced);
  tsi_loop_source_ref(unreferenced.handle, 0);
  register_source(&keeper);
  tsi_loop_source_schedule(keeper.handle, -1);
  tsi_loop_turn();
  REQUIRE(unreferenced.polls == 1 && unreferenced.drops == 1);
  REQUIRE(keeper.polls == 0 && tsi_loop_alive());
  remove_source(&keeper);
  REQUIRE(keeper.drops == 1 && !tsi_loop_alive());
  puts("ok    source references control liveness without disabling explicit delivery");
}

typedef struct {
  Source source;
  void *timer;
  int fires;
  int drops;
} TimerCase;

static void timer_drop(void *context) {
  TimerCase *test = context;
  REQUIRE(test->drops == 0);
  test->drops++;
}

static void timer_fire(void *context) {
  TimerCase *test = context;
  test->fires++;
  REQUIRE(test->fires == 1 && test->source.polls == 1);
  remove_source(&test->source);
  tsi_repeat_cancel(test->timer);
  test->timer = NULL;
}

static double start_unreferenced_timer(Source *source) {
  TimerCase *test = (TimerCase *)source;
  test->timer = tsi_repeat_new(1, timer_fire, timer_drop, test);
  REQUIRE(test->timer);
  tsi_repeat_ref(test->timer, 0);
  return -1;
}

static void unreferenced_timer_with_source(void) {
  TimerCase test = {.source = {.action = start_unreferenced_timer}};
  register_source(&test.source);
  tsi_loop_turn();
  REQUIRE(test.source.polls == 1 && test.fires == 0 && tsi_loop_alive());
  // A single blocking turn must wait for the unreferenced timer, not spin
  // because only the disarmed source contributes to liveness.
  tsi_loop_turn();
  REQUIRE(test.fires == 1 && test.drops == 1);
  REQUIRE(test.source.polls == 1 && test.source.drops == 1);
  REQUIRE(!tsi_loop_alive());
  ts_loop_pump(0);
  REQUIRE(test.fires == 1 && test.drops == 1);
  puts("ok    a referenced source lets an unreferenced timer wake a blocking turn");
}

static double settle_promise(Source *source) {
  REQUIRE(!ts_promise_settled(source->promise));
  tsi_promise_settle_num(source->promise, 42.5);
  return -1;
}

static void promise_without_waiter(void) {
  Source source = {.action = settle_promise, .promise = tsi_promise_for_num()};
  REQUIRE(source.promise);
  register_source(&source);
  uint64_t bits = ts_await(source.promise);
  double result;
  memcpy(&result, &bits, sizeof(result));
  REQUIRE(result == 42.5 && tsi_promise_state(source.promise) == 1);
  REQUIRE(source.polls == 1 && source.drops == 0 && tsi_loop_alive());
  remove_source(&source);
  ts_promise_drop(source.promise);
  ts_loop_pump(0);
  REQUIRE(source.drops == 1 && !tsi_loop_alive());
  puts("ok    a source-settled promise returns without waiting again on its live source");
}

typedef struct {
  Source source;
  char *trace;
  int *length;
  char label;
  int deferred_drops;
} Ordered;

static void append(Ordered *source, char label) {
  REQUIRE(*source->length < 4);
  source->trace[(*source->length)++] = label;
}

static void deferred_drop(void *context) {
  Ordered *source = context;
  REQUIRE(source->deferred_drops == 0);
  source->deferred_drops++;
}

static void deferred_run(void *context) {
  Ordered *source = context;
  REQUIRE(source->source.drops == 1);
  append(source, (char)(source->label + ('a' - 'A')));
}

static double queue_deferred(Source *source) {
  Ordered *ordered = (Ordered *)source;
  append(ordered, ordered->label);
  tsi_defer(deferred_run, ordered, deferred_drop);
  return self_remove(source);
}

static void microtask_order(void) {
  char trace[5] = {0};
  int length = 0;
  Ordered a = {.source = {.action = queue_deferred}, .trace = trace, .length = &length, .label = 'A'};
  Ordered b = {.source = {.action = queue_deferred}, .trace = trace, .length = &length, .label = 'B'};
  register_source(&a.source);
  register_source(&b.source);
  for (int i = 0; i < 8 && tsi_loop_alive(); i++) tsi_loop_turn();
  REQUIRE(!tsi_loop_alive());
  REQUIRE(strcmp(trace, "AaBb") == 0);
  REQUIRE(a.source.drops == 1 && b.source.drops == 1);
  REQUIRE(a.deferred_drops == 1 && b.deferred_drops == 1);
  puts("ok    microtasks drain between source callbacks");
}

typedef struct {
  TsiLoopSource *source;
  void *timer;
  int polls;
  int microtasks;
  int drops;
  int fires;
} Fairness;

static void fairness_microtask(void *context) {
  Fairness *test = context;
  test->microtasks++;
  REQUIRE(test->microtasks == test->polls);
}

static double busy_source(void *context) {
  Fairness *test = context;
  REQUIRE(test->microtasks == test->polls);
  test->polls++;
  tsi_defer(fairness_microtask, test, NULL);
  return 0;
}

static void fairness_drop(void *context) {
  Fairness *test = context;
  REQUIRE(test->drops++ == 0);
}

static void fairness_timer(void *context) {
  Fairness *test = context;
  REQUIRE(test->microtasks == test->polls);
  REQUIRE(test->polls > 0 && test->fires++ == 0);
  tsi_loop_source_remove(test->source);
  test->source = NULL;
  tsi_repeat_cancel(test->timer);
  test->timer = NULL;
}

static void zero_delay_timer_fairness(void) {
  Fairness test = {0};
  test.source = tsi_loop_source_new(busy_source, fairness_drop, &test);
  REQUIRE(test.source);
  test.timer = tsi_repeat_new(1, fairness_timer, NULL, &test);
  REQUIRE(test.timer);
  alarm(3);
  while (!test.fires) tsi_loop_turn();
  alarm(30);
  ts_loop_pump(0);
  REQUIRE(test.drops == 1 && test.microtasks == test.polls);
  REQUIRE(!tsi_loop_alive());
  puts("ok    a zero-delay source yields to timers after its microtasks");
}

static void fairness_immediate(void *context, int64_t unused) {
  (void)unused;
  fairness_timer(context);
}

static void zero_delay_immediate_fairness(int frame) {
  Fairness test = {0};
  test.source = tsi_loop_source_new(busy_source, fairness_drop, &test);
  REQUIRE(test.source);
  void *closure = ts_closure_new((void *)fairness_immediate, &test);
  void *immediate = ts_set_immediate(closure);
  ts_closure_drop(closure);
  alarm(3);
  while (!test.fires) {
    if (frame) ts_loop_pump(0);
    else tsi_loop_turn();
  }
  alarm(30);
  ts_immediate_drop(immediate);
  ts_loop_pump(0);
  REQUIRE(test.drops == 1 && test.microtasks == test.polls);
  REQUIRE(!tsi_loop_alive());
  puts(frame ? "ok    a zero-delay source yields to immediates in frame pumps"
             : "ok    a zero-delay source yields to immediates in native turns");
}

static void pipe_read(void *context, double nread, void *buffer, int64_t count) {
  (void)buffer;
  (void)count;
  Fairness *test = context;
  if (nread > 0) test->fires++;
}

static void zero_delay_pipe_fairness(int frame) {
  Fairness test = {0};
  int descriptors[2];
  REQUIRE(pipe(descriptors) == 0);
  TsStreamWrap *pipe_handle = tsi_stream_wrap_new(descriptors[0]);
  REQUIRE(pipe_handle);
  void *closure = ts_closure_new((void *)pipe_read, &test);
  ts_stream_wrap_on_read(pipe_handle, closure);
  ts_closure_drop(closure);
  REQUIRE(ts_stream_wrap_read_start(pipe_handle) == 0);
  REQUIRE(write(descriptors[1], "x", 1) == 1);
  test.source = tsi_loop_source_new(busy_source, fairness_drop, &test);
  REQUIRE(test.source);
  alarm(3);
  while (!test.fires) {
    if (frame) ts_loop_pump(0);
    else tsi_loop_turn();
  }
  alarm(30);
  REQUIRE(test.polls > 0 && test.microtasks == test.polls);
  tsi_loop_source_remove(test.source);
  ts_stream_wrap_read_stop(pipe_handle);
  ts_stream_wrap_drop(pipe_handle);
  REQUIRE(close(descriptors[1]) == 0);
  ts_loop_pump(0);
  REQUIRE(test.drops == 1 && !tsi_loop_alive());
  puts(frame ? "ok    a zero-delay source yields to readable pipes in frame pumps"
             : "ok    a zero-delay source yields to readable pipes in native turns");
}

int main(void) {
  alarm(30);
  tsi_loop_claim();
  self_removal();
  registration_and_removal();
  schedule_precedence();
  reference_liveness();
  unreferenced_timer_with_source();
  promise_without_waiter();
  microtask_order();
  fflush(stdout);
  zero_delay_timer_fairness();
  zero_delay_immediate_fairness(0);
  zero_delay_immediate_fairness(1);
  zero_delay_pipe_fairness(0);
  zero_delay_pipe_fairness(1);
  alarm(0);
  puts("loop source tests pass");
  return 0;
}
