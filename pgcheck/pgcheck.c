// A program's postgres checked while it compiles, by postgres's own parser.
//
// The compiler is Rust and forbids `unsafe`, so every pointer here stays here:
// what crosses into Rust is a length, a small integer, and bytes copied into a
// buffer the caller owns. That is the division `sqlcheck.c` already makes one
// file over, and for the same reason.
//
// What this answers is the parse tree as JSON and nothing more. `pg_query`
// resolves no name at all, `SELECT id FROM nosuch` parsing clean, so what
// decides whether a table exists and what a column holds is the binder in
// `src/infer/pgsql.rs` reading this tree against the schema the program's own
// source carries. Postgres's type system is large and the binder says nothing
// where it cannot say it, which is the same answer `src/infer/sql.rs` gives.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "pg_query.h"

typedef struct TsiPgCheck {
  // The last parse, held so the tree can be copied out in a second call
  // rather than parsed twice. Freed by the next parse and by the close.
  PgQueryParseResult last;
  int have;
  char msg[512];
  int cursor;
} TsiPgCheck;

// `pg_query_parse.c` also defines `pg_query_parse_protobuf`, which nothing
// here calls and which drags in `pg_query_outfuncs_protobuf.c`, the generated
// `pg_query.pb-c.c` and `protobuf-c`: fourteen megabytes of C for an entry
// point this does not have. The stub is what keeps the vendored tree to the
// parser and the JSON writer.
PgQueryProtobuf pg_query_nodes_to_protobuf(const void *obj) {
  (void)obj;
  PgQueryProtobuf empty = { 0, NULL };
  return empty;
}

void *tsi_pgcheck_open(void) { return calloc(1, sizeof(TsiPgCheck)); }

static void forget(TsiPgCheck *s) {
  if (!s->have) return;
  pg_query_free_parse_result(s->last);
  s->have = 0;
}

void tsi_pgcheck_close(void *p) {
  TsiPgCheck *s = p;
  if (!s) return;
  forget(s);
  free(s);
}

// One statement text parsed. Answers the length of the JSON tree, or -1 where
// postgres would not take it, in which case the message and the cursor are
// what the two calls below hand back.
//
// The text is copied so that it is NUL-terminated, which is what
// `pg_query_parse` takes and what a Rust `&str` is not.
long long tsi_pgcheck_parse(void *p, const char *sql, long long len) {
  TsiPgCheck *s = p;
  if (!s || len < 0) return -1;
  forget(s);
  s->msg[0] = 0;
  s->cursor = 0;
  char *z = malloc((size_t)len + 1);
  if (!z) {
    snprintf(s->msg, sizeof s->msg, "out of memory parsing a statement");
    return -1;
  }
  memcpy(z, sql, (size_t)len);
  z[len] = 0;
  s->last = pg_query_parse(z);
  free(z);
  s->have = 1;
  if (s->last.error) {
    const char *m = s->last.error->message;
    snprintf(s->msg, sizeof s->msg, "%s", m ? m : "postgres gave no message");
    s->cursor = s->last.error->cursorpos;
    forget(s);
    return -1;
  }
  if (!s->last.parse_tree) return 0;
  return (long long)strlen(s->last.parse_tree);
}

// The tree, into a buffer the caller owns. Answers how many bytes it wrote,
// which is short of the length above only where the buffer was.
long long tsi_pgcheck_tree(void *p, char *out, long long cap) {
  TsiPgCheck *s = p;
  if (!s || !s->have || !s->last.parse_tree || cap <= 0) return 0;
  long long n = (long long)strlen(s->last.parse_tree);
  if (n > cap) n = cap;
  memcpy(out, s->last.parse_tree, (size_t)n);
  return n;
}

int tsi_pgcheck_message(void *p, char *out, int cap) {
  TsiPgCheck *s = p;
  if (!s || cap <= 0) return 0;
  int n = (int)strlen(s->msg);
  if (n > cap) n = cap;
  memcpy(out, s->msg, (size_t)n);
  return n;
}

// Where postgres points, which is a one-based character position into the
// statement it was given, and zero for an error it cannot place.
int tsi_pgcheck_cursor(void *p) {
  TsiPgCheck *s = p;
  return s ? s->cursor : 0;
}
