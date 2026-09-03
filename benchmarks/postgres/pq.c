// The same two measurements through libpq, which is the reference client.
//
// Binary result format, which is what libpq is fastest at: its text path is
// 147 nanoseconds a row against 98.5 here. The gap between this and `floor.c`
// is what a `PGresult` costs, which is the whole result buffered before the
// first row and a `char *` per field.
//
// Built only where `libpq-fe.h` is on the machine; `run.sh` leaves the column
// out otherwise.
#include <libpq-fe.h>
#include <arpa/inet.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double ms(struct timespec a, struct timespec b) {
  return (b.tv_sec - a.tv_sec) * 1e3 + (b.tv_nsec - a.tv_nsec) / 1e6;
}

static double be_double(const char *p) {
  uint64_t v = 0;
  for (int i = 0; i < 8; i++) v = (v << 8) | (unsigned char)p[i];
  double d;
  memcpy(&d, &v, 8);
  return d;
}

int main(void) {
  const char *url = getenv("PGURL");
  PGconn *c = PQconnectdb(url ? url : "postgres://postgres@127.0.0.1:55433/probe");
  if (PQstatus(c) != CONNECTION_OK) { fprintf(stderr, "%s", PQerrorMessage(c)); return 1; }
  const int N = 100000, R = 20;
  struct timespec a, b;

  PQclear(PQprepare(c, "all", "SELECT id, name, v FROM t", 0, NULL));
  int rows = 0;
  double sum = 0;
  PQclear(PQexecPrepared(c, "all", 0, NULL, NULL, NULL, 1));
  clock_gettime(CLOCK_MONOTONIC, &a);
  for (int r = 0; r < R; r++) {
    PGresult *res = PQexecPrepared(c, "all", 0, NULL, NULL, NULL, 1);
    rows = PQntuples(res);
    for (int i = 0; i < rows; i++) {
      int32_t id;
      memcpy(&id, PQgetvalue(res, i, 0), 4);
      sum += (int32_t)ntohl((uint32_t)id) + be_double(PQgetvalue(res, i, 2))
             + PQgetlength(res, i, 1);
    }
    PQclear(res);
  }
  clock_gettime(CLOCK_MONOTONIC, &b);
  printf("pg_all:%.0f\n", ms(a, b));

  PQclear(PQprepare(c, "get", "SELECT name, v FROM t WHERE id = $1", 1, NULL));
  double acc = 0;
  for (int w = 0; w < 20000; w++) {
    char id[16];
    snprintf(id, sizeof id, "%d", w % N);
    const char *vals[1] = { id };
    PQclear(PQexecPrepared(c, "get", 1, vals, NULL, NULL, 0));
  }
  clock_gettime(CLOCK_MONOTONIC, &a);
  for (int i = 0; i < N; i++) {
    char id[16];
    snprintf(id, sizeof id, "%d", i);
    const char *vals[1] = { id };
    PGresult *res = PQexecPrepared(c, "get", 1, vals, NULL, NULL, 0);
    if (PQntuples(res) == 1) acc += atof(PQgetvalue(res, 0, 1));
    PQclear(res);
  }
  clock_gettime(CLOCK_MONOTONIC, &b);
  printf("pg_get:%.0f\ncheck:%.0f %d\n", ms(a, b), acc, rows);
  (void)sum;
  PQfinish(c);
  return 0;
}
