#include "../async.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

void ts_signal_abort(TsSignal *signal, void *reason, const TsElemOps *ops);

#define REQUIRE(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #condition); \
    exit(1); \
  } \
} while (0)

typedef struct {
  char order[65];
  size_t count;
} Trace;

typedef struct Watch Watch;
struct Watch {
  TsSignal *signal;
  Trace *trace;
  Watch *remove;
  char name;
  int calls;
  bool remove_self;
  bool abort_again;
};

static void record(void *context) {
  Watch *watch = context;
  REQUIRE(ts_signal_aborted(watch->signal));
  REQUIRE(watch->calls == 0);
  watch->calls++;
  REQUIRE(watch->trace->count < sizeof(watch->trace->order) - 1);
  watch->trace->order[watch->trace->count++] = watch->name;
  if (watch->remove) tsi_signal_unwatch(watch->signal, watch->remove);
  if (watch->remove_self) {
    tsi_signal_unwatch(watch->signal, watch);
    tsi_signal_unwatch(watch->signal, watch);
  }
  if (watch->abort_again) ts_signal_abort(watch->signal, NULL, NULL);
}

static void removing_a_later_watcher_during_abort(void) {
  TsSignal *signal = ts_signal_new();
  REQUIRE(signal);
  Trace trace = {0};
  Watch first = {.signal = signal, .trace = &trace, .name = 'A'};
  Watch removed = {.signal = signal, .trace = &trace, .name = 'B'};
  Watch last = {.signal = signal, .trace = &trace, .name = 'C'};
  first.remove = &removed;
  REQUIRE(tsi_signal_watch(signal, record, &first) == 0);
  REQUIRE(tsi_signal_watch(signal, record, &removed) == 0);
  REQUIRE(tsi_signal_watch(signal, record, &last) == 0);
  ts_signal_abort(signal, NULL, NULL);
  REQUIRE(first.calls == 1);
  REQUIRE(removed.calls == 0);
  REQUIRE(last.calls == 1);
  REQUIRE(strcmp(trace.order, "AC") == 0);
  ts_signal_abort(signal, NULL, NULL);
  REQUIRE(strcmp(trace.order, "AC") == 0);
  ts_signal_drop(signal);
  puts("ok    an abort callback can remove a later watcher before it runs");
}

static void self_removal_and_nested_abort(void) {
  TsSignal *signal = ts_signal_new();
  REQUIRE(signal);
  Trace trace = {0};
  Watch first = {.signal = signal, .trace = &trace, .name = 'A', .remove_self = true, .abort_again = true};
  Watch second = {.signal = signal, .trace = &trace, .name = 'B', .remove_self = true};
  Watch third = {.signal = signal, .trace = &trace, .name = 'C'};
  REQUIRE(tsi_signal_watch(signal, record, &first) == 0);
  REQUIRE(tsi_signal_watch(signal, record, &second) == 0);
  REQUIRE(tsi_signal_watch(signal, record, &third) == 0);
  ts_signal_abort(signal, NULL, NULL);
  REQUIRE(strcmp(trace.order, "ABC") == 0);
  REQUIRE(first.calls == 1 && second.calls == 1 && third.calls == 1);
  Watch late = {.signal = signal, .trace = &trace, .name = 'D'};
  REQUIRE(tsi_signal_watch(signal, record, &late) == 1);
  REQUIRE(late.calls == 0);
  tsi_signal_unwatch(signal, &late);
  ts_signal_abort(signal, NULL, NULL);
  REQUIRE(strcmp(trace.order, "ABC") == 0);
  ts_signal_drop(signal);
  puts("ok    self-removal and repeated abort neither skip nor repeat watchers");
}

static void removal_preserves_registration_order(void) {
  const char *expected[] = {"BCDEF", "ACDEF", "ABDEF", "ABCEF", "ABCDF"};
  for (size_t removed = 0; removed < 5; removed++) {
    TsSignal *signal = ts_signal_new();
    REQUIRE(signal);
    Trace trace = {0};
    Watch watchers[6] = {0};
    for (size_t i = 0; i < 6; i++) {
      watchers[i] = (Watch){.signal = signal, .trace = &trace, .name = "ABCDEF"[i]};
      if (i < 5) REQUIRE(tsi_signal_watch(signal, record, &watchers[i]) == 0);
    }
    tsi_signal_unwatch(signal, &watchers[removed]);
    tsi_signal_unwatch(signal, &watchers[removed]);
    REQUIRE(tsi_signal_watch(signal, record, &watchers[5]) == 0);
    ts_signal_abort(signal, NULL, NULL);
    REQUIRE(strcmp(trace.order, expected[removed]) == 0);
    for (size_t i = 0; i < 6; i++) REQUIRE(watchers[i].calls == (i == removed ? 0 : 1));
    ts_signal_drop(signal);
  }
  puts("ok    removal before abort preserves the order of surviving registrations");
}

static void registration_churn(void) {
  enum { COUNT = 32, ROUNDS = 1024 };
  uint64_t before = ts_stats_live();
  TsSignal *signal = ts_signal_new();
  REQUIRE(signal);
  Trace trace = {0};
  Watch watchers[COUNT] = {0};
  for (int i = 0; i < COUNT; i++) {
    watchers[i] = (Watch){.signal = signal, .trace = &trace, .name = 'A'};
    REQUIRE(tsi_signal_watch(signal, record, &watchers[i]) == 0);
  }
  for (int i = 0; i < COUNT; i++) tsi_signal_unwatch(signal, &watchers[i]);
  uint64_t warmed = ts_stats_live();
  for (int round = 0; round < ROUNDS; round++) {
    for (int i = 0; i < COUNT; i++) REQUIRE(tsi_signal_watch(signal, record, &watchers[i]) == 0);
    for (int i = 0; i < COUNT; i += 2) tsi_signal_unwatch(signal, &watchers[i]);
    for (int i = 1; i < COUNT; i += 2) tsi_signal_unwatch(signal, &watchers[i]);
    REQUIRE(ts_stats_live() == warmed);
  }
  REQUIRE(trace.count == 0);
  for (int i = 0; i < COUNT; i++) REQUIRE(watchers[i].calls == 0);
  Watch last = {.signal = signal, .trace = &trace, .name = 'Z'};
  REQUIRE(tsi_signal_watch(signal, record, &last) == 0);
  ts_signal_abort(signal, NULL, NULL);
  REQUIRE(strcmp(trace.order, "Z") == 0 && last.calls == 1);
  for (int i = 0; i < COUNT; i++) REQUIRE(watchers[i].calls == 0);
  ts_signal_drop(signal);
  REQUIRE(ts_stats_live() == before);
  puts("ok    register/unwatch churn leaves no callbacks or counted storage behind");
}

int main(void) {
  alarm(30);
  tsi_loop_claim();
  removing_a_later_watcher_during_abort();
  self_removal_and_nested_abort();
  removal_preserves_registration_order();
  registration_churn();
  alarm(0);
  puts("signal watch tests pass");
  return 0;
}
