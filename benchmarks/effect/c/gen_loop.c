#include <stdint.h>
#include <stdio.h>
#include <time.h>

static double now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

__attribute__((noinline)) static int64_t yield_succeed(int64_t x) { return x; }

int main(void) {
  const int64_t N = 1000000;
  double t0 = now_ms();
  int64_t total = 0;
  for (int64_t i = 1; i <= N; i++) {
    total += yield_succeed(i);
  }
  double dt = now_ms() - t0;
  printf("{\"bench\":\"gen_loop\",\"result\":%lld,\"ms\":%.2f}\n", (long long)total, dt);
  return 0;
}
