#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

typedef struct { const char *name; const char *age; const double *scores; size_t len; } RawPerson;
typedef struct { const char *name; double age; const double *scores; size_t len; } Person;

__attribute__((noinline)) static int decode_person(const RawPerson *in, Person *out) {
  if (!in->name || !in->age) return 0;
  char *end = NULL;
  double age = strtod(in->age, &end);
  if (end == in->age || *end != '\0' || !isfinite(age)) return 0;
  out->name = in->name;
  out->age = age;
  out->scores = in->scores;
  out->len = in->len;
  return 1;
}

int main(void) {
  static const double s0[] = {3, 5, 8};
  static const double s1[] = {10, 20, 30};
  static const double s2[] = {1, 1, 2, 3, 5};
  static const double s3[] = {7, 11};
  const RawPerson inputs[4] = {
    {"Ada", "37", s0, 3}, {"Grace", "85", s1, 3}, {"Alan", "41", s2, 5}, {"Edsger", "72", s3, 2}
  };
  const int64_t N = 200000;
  double t0 = now_ms();
  int64_t total = 0;
  for (int64_t i = 0; i < N; i++) {
    Person p;
    if (decode_person(&inputs[i & 3], &p)) total += (int64_t)p.age + (int64_t)p.len;
  }
  double dt = now_ms() - t0;
  printf("{\"bench\":\"schema\",\"result\":%lld,\"ms\":%.2f}\n", (long long)total, dt);
  return 0;
}
