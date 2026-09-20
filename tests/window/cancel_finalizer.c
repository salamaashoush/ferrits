#include "async.h"
#include "text.h"

#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

double ts_window_open(double width, double height, TsString *title, double options, double interval);
void ts_window_close(double id);
int32_t ts_window_is_open(double id);
TsPromise *ts_window_next_event(double id, TsSignal *signal, const TsElemOps *ops);
TsPromise *ts_window_next_frame(double id, TsSignal *signal, const TsElemOps *ops);

#define REQUIRE(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #condition); \
    exit(1); \
  } \
} while (0)

typedef struct {
  double window;
  double other_window;
  double replacement;
  TsSignal *other_signal;
  TsPromise *first;
  TsPromise *second;
  int calls;
} Finalizer;

static double open_window(void) {
  TsString *title = ts_str_new_lit("Salama cancellation finalizer");
  double window = ts_window_open(80, 60, title, 0, 8);
  ts_str_drop(title);
  return window;
}

static void release_view(void *context) {
  Finalizer *finalizer = context;
  finalizer->calls++;
  REQUIRE(!ts_window_is_open(finalizer->window));
  REQUIRE(tsi_promise_state(finalizer->first) == 1);
  REQUIRE(tsi_promise_state(finalizer->second) == 1);
  ts_signal_abort_default(finalizer->other_signal);
  ts_window_close(finalizer->window);
  ts_window_close(finalizer->other_window);
  finalizer->replacement = open_window();
}

static void close_before_finalizers(bool first_has_view, bool first_frame, bool second_frame) {
  Finalizer finalizer = {.window = open_window(), .other_window = open_window()};
  TsSignal *with_view = ts_signal_new();
  TsSignal *other = ts_signal_new();
  finalizer.other_signal = other;
  tsi_signal_set_view(with_view, &finalizer, release_view);
  finalizer.first = (first_frame ? ts_window_next_frame : ts_window_next_event)(
      finalizer.window, first_has_view ? with_view : other, NULL);
  finalizer.second = (second_frame ? ts_window_next_frame : ts_window_next_event)(
      finalizer.window, first_has_view ? other : with_view, NULL);
  ts_signal_drop(with_view);
  ts_window_close(finalizer.window);
  REQUIRE(finalizer.calls == 1);
  REQUIRE(ts_signal_aborted(other));
  REQUIRE(tsi_promise_state(finalizer.first) == 1);
  REQUIRE(tsi_promise_state(finalizer.second) == 1);
  REQUIRE(ts_promise_take_value(finalizer.first) == (uint64_t)(uintptr_t)tsi_null);
  REQUIRE(ts_promise_take_value(finalizer.second) == (uint64_t)(uintptr_t)tsi_null);
  REQUIRE(!ts_window_is_open(finalizer.other_window));
  REQUIRE(ts_window_is_open(finalizer.replacement));
  TsPromise *replacement_read = ts_window_next_event(finalizer.replacement, NULL, NULL);
  ts_window_close(finalizer.replacement);
  REQUIRE(tsi_promise_state(replacement_read) == 1);
  ts_promise_drop(replacement_read);
  ts_promise_drop(finalizer.first);
  ts_promise_drop(finalizer.second);
  ts_signal_drop(other);
  REQUIRE(!tsi_loop_alive());
}

int main(void) {
  alarm(30);
  tsi_loop_claim();
  close_before_finalizers(true, false, false);
  close_before_finalizers(false, false, false);
  close_before_finalizers(true, true, false);
  close_before_finalizers(false, false, true);
  close_before_finalizers(true, true, true);
  close_before_finalizers(false, true, true);
  alarm(0);
  puts("window cancellation finalizers verified");
  return 0;
}
