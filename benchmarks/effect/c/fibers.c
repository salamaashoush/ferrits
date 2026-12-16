#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static double now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

typedef struct { int64_t input; int64_t result; } FiberTask;
__attribute__((noinline)) static void run_task(FiberTask *t) { t->result = t->input * 2 + 1; }

int main(void) {
  const int64_t N = 50000;
  double t0 = now_ms();
  FiberTask *tasks = malloc((size_t)N * sizeof(FiberTask));
  for (int64_t i = 0; i < N; i++) tasks[i].input = i + 1;
  for (int64_t i = 0; i < N; i++) run_task(&tasks[i]);
  int64_t sum = 0;
  for (int64_t i = 0; i < N; i++) sum += tasks[i].result;
  free(tasks);
  double dt = now_ms() - t0;
  printf("{\"bench\":\"fibers\",\"result\":%lld,\"ms\":%.2f}\n", (long long)sum, dt);
  return 0;
}
