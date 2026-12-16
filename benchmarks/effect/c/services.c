#include <stdint.h>
#include <stdio.h>
#include <time.h>

static double now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

typedef struct { int64_t factor; } Scale;
__attribute__((noinline)) static const Scale *lookup(const Scale *ctx) { return ctx; }

int main(void) {
  const Scale svc = {7};
  const int64_t N = 1000000;
  double t0 = now_ms();
  int64_t acc = 0;
  for (int64_t i = 0; i < N; i++) {
    const Scale *s = lookup(&svc);
    acc += s->factor + (i & 15);
  }
  double dt = now_ms() - t0;
  printf("{\"bench\":\"services\",\"result\":%lld,\"ms\":%.2f}\n", (long long)acc, dt);
  return 0;
}
