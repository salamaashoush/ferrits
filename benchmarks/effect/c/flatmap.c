#include <stdint.h>
#include <stdio.h>
#include <time.h>

static double now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

__attribute__((noinline)) static int64_t step_map(int64_t n) { return n * 3 + 1; }
__attribute__((noinline)) static int64_t step_flatmap(int64_t n) { return n - (n >> 2); }

int main(void) {
  const int64_t N = 200000;
  double t0 = now_ms();
  int64_t acc = 0;
  for (int64_t i = 0; i < N; i++) {
    int64_t v = step_map(i);
    acc += step_flatmap(v);
  }
  double dt = now_ms() - t0;
  printf("{\"bench\":\"flatmap\",\"result\":%lld,\"ms\":%.2f}\n", (long long)acc, dt);
  return 0;
}
