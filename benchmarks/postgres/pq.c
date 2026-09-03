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

// Everything the pipeline has sent, up to and including the sync point, and
// how many rows it changed. A pipeline whose errors are swallowed runs nothing
// and measures nothing: the first figure taken this way was 0.09 microseconds
// a row with an empty table behind it.
static long drain(PGconn *c) {
  long n = 0;
  if (PQpipelineSync(c) != 1) { fprintf(stderr, "sync: %s", PQerrorMessage(c)); exit(1); }
  for (;;) {
    PGresult *r = PQgetResult(c);
    if (!r) continue;
    ExecStatusType st = PQresultStatus(r);
    if (st == PGRES_FATAL_ERROR) fprintf(stderr, "pipeline: %s", PQresultErrorMessage(r));
    if (st == PGRES_COMMAND_OK) n += atol(PQcmdTuples(r));
    PQclear(r);
    if (st == PGRES_PIPELINE_SYNC) return n;
  }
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

  // The same inserts, one round trip at a time and then through libpq's own
  // pipeline mode, both inside one transaction.
  PQclear(PQexec(c, "DROP TABLE IF EXISTS w"));
  PQclear(PQexec(c, "CREATE TABLE w (id integer NOT NULL, name text NOT NULL, v double precision NOT NULL)"));
  PQclear(PQprepare(c, "ins", "INSERT INTO w (id, name, v) VALUES ($1, $2, $3)", 3, NULL));
  char (*ids)[16] = malloc((size_t)N * 16);
  char (*names)[32] = malloc((size_t)N * 32);
  char (*vs)[32] = malloc((size_t)N * 32);
  for (int i = 0; i < N; i++) {
    snprintf(ids[i], 16, "%d", i);
    snprintf(names[i], 32, "row-%d", i);
    snprintf(vs[i], 32, "%.1f", i * 1.5);
  }
  PQclear(PQexec(c, "BEGIN"));
  clock_gettime(CLOCK_MONOTONIC, &a);
  for (int i = 0; i < N; i++) {
    const char *vals[3] = { ids[i], names[i], vs[i] };
    PQclear(PQexecPrepared(c, "ins", 3, vals, NULL, NULL, 0));
  }
  clock_gettime(CLOCK_MONOTONIC, &b);
  PQclear(PQexec(c, "COMMIT"));
  printf("pg_insert:%.0f\n", ms(a, b));

  PQclear(PQexec(c, "TRUNCATE w"));
  PQclear(PQexec(c, "BEGIN"));
  long put = 0;
  clock_gettime(CLOCK_MONOTONIC, &a);
  PQenterPipelineMode(c);
  for (int i = 0; i < N; i++) {
    const char *vals[3] = { ids[i], names[i], vs[i] };
    PQsendQueryPrepared(c, "ins", 3, vals, NULL, NULL, 0);
    if (i % 1024 == 1023) put += drain(c);
  }
  put += drain(c);
  PQexitPipelineMode(c);
  clock_gettime(CLOCK_MONOTONIC, &b);
  PQclear(PQexec(c, "COMMIT"));
  printf("pg_pipe:%.0f\n", ms(a, b));
  // The same rows through `COPY`, which libpq drives with `PQputCopyData`.
  PQclear(PQexec(c, "TRUNCATE w"));
  long copied = 0;
  clock_gettime(CLOCK_MONOTONIC, &a);
  PQclear(PQexec(c, "COPY w (id, name, v) FROM STDIN"));
  for (int i = 0; i < N; i++) {
    char line[96];
    int n = snprintf(line, sizeof line, "%s\t%s\t%s\n", ids[i], names[i], vs[i]);
    PQputCopyData(c, line, n);
  }
  PQputCopyEnd(c, NULL);
  {
    PGresult *r;
    while ((r = PQgetResult(c)) != NULL) {
      if (PQresultStatus(r) == PGRES_COMMAND_OK) copied = atol(PQcmdTuples(r));
      PQclear(r);
    }
  }
  clock_gettime(CLOCK_MONOTONIC, &b);
  printf("pg_copy:%.0f\n", ms(a, b));
  PQclear(PQexec(c, "DROP TABLE w"));
  free(ids); free(names); free(vs);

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
  printf("pg_get:%.0f\ncheck:%.0f %d %ld %ld\n", ms(a, b), acc, rows, put, copied);
  (void)sum;
  PQfinish(c);
  return 0;
}
