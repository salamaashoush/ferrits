// SQL checked while a program compiles, against the sqlite that program will
// link.
//
// The compiler is Rust and forbids `unsafe`, so every pointer here stays here:
// what crosses into Rust is a length, a small integer, and bytes copied into a
// buffer the caller owns. That is the same division `runtime/` already makes,
// where C can be held to the pointers by the warning set rather than hiding
// them behind a Rust block.
//
// One connection per database the program opens, so two connections that both
// declare a `t` are two schemas rather than one conflated one.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "sqlite3.h"

// What a column is guaranteed to hold, which is what `STRICT` is.
// A non-`STRICT` table's declared type is a hint sqlite will contradict on
// request, measured: `UPDATE t SET score = 'not a number'` into a `REAL`
// column succeeds there and the read answers `SQLITE_TEXT`.
enum {
  KIND_NONE = 0,
  KIND_INT = 1,
  KIND_REAL = 2,
  KIND_TEXT = 3,
  KIND_BLOB = 4,
  KIND_ANY = 5,
  KIND_NOT_NULL = 0x100,
};

// Whether a table is `STRICT` is a query, and a statement asks it once per
// column. Preparing that query per column cost 6.9 microseconds for a `SELECT`
// of two columns against 1.3 with it prepared once and its answers kept, and
// that is paid per statement in every program that carries a schema. A program
// has few tables and asks about them constantly, so they are memoised.
enum { STRICT_MEMO = 32 };

typedef struct TsiSqlDb {
  sqlite3 *db;
  sqlite3_stmt *stmt;
  sqlite3_stmt *table_list;
  char msg[512];
  int offset;
  int memo_n;
  char memo_key[STRICT_MEMO][192];
  int memo_strict[STRICT_MEMO];
} TsiSqlDb;

static void record(TsiSqlDb *s) {
  const char *m = sqlite3_errmsg(s->db);
  snprintf(s->msg, sizeof s->msg, "%s", m ? m : "sqlite gave no message");
  s->offset = sqlite3_error_offset(s->db);
}

void *tsi_sqlcheck_open(void) {
  TsiSqlDb *s = calloc(1, sizeof *s);
  if (!s) return NULL;
  // A private temporary database rather than a named one: nothing here reads
  // or writes a file, and two compilations in one process must not meet.
  if (sqlite3_open(":memory:", &s->db) != SQLITE_OK) {
    sqlite3_close(s->db);
    free(s);
    return NULL;
  }
  return s;
}

void tsi_sqlcheck_close(void *p) {
  TsiSqlDb *s = p;
  if (!s) return;
  sqlite3_finalize(s->stmt);
  sqlite3_finalize(s->table_list);
  sqlite3_close(s->db);
  free(s);
}

// Past whitespace and both comment forms, which is what stands between the
// start of a statement and the keyword that says what it is.
static const char *skip_blank(const char *p) {
  for (;;) {
    while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r' || *p == '\f') p++;
    if (p[0] == '-' && p[1] == '-') {
      while (*p && *p != '\n') p++;
      continue;
    }
    if (p[0] == '/' && p[1] == '*') {
      p += 2;
      while (*p && !(p[0] == '*' && p[1] == '/')) p++;
      if (*p) p += 2;
      continue;
    }
    return p;
  }
}

static int leading_word(const char *p, const char *word) {
  size_t n = strlen(word);
  if (sqlite3_strnicmp(p, word, (int)n) != 0) return 0;
  char c = p[n];
  int more = c == '_' || c == '$' || (c >= '0' && c <= '9')
             || ((c | 32) >= 'a' && (c | 32) <= 'z');
  return !more;
}

// Which statements out of a program's own `exec` build the schema.
//
// `DROP` is deliberately not one of them. Applying it in graph order would
// make `create, prepare, drop` report a table that the program has and this
// does not, which is a compile error about a program that runs; skipping it
// makes the schema the union of everything created, and a create that then
// collides with itself is what catches a table dropped and remade differently.
static int builds_schema(const char *p) {
  return leading_word(p, "create") || leading_word(p, "alter");
}

int tsi_sqlcheck_apply(void *pv, const char *sql, int len) {
  TsiSqlDb *s = pv;
  char *text = malloc((size_t)len + 1);
  if (!text) return 1;
  memcpy(text, sql, (size_t)len);
  text[len] = 0;

  int failed = 0;
  const char *at = text;
  while (*at) {
    at = skip_blank(at);
    if (!*at) break;
    int schema = builds_schema(at);
    sqlite3_stmt *st = NULL;
    const char *tail = NULL;
    int rc = sqlite3_prepare_v2(s->db, at, -1, &st, &tail);
    if (rc != SQLITE_OK) {
      // A statement this is not applying anyway is not this pass's to judge:
      // an `INSERT` naming a table a later `exec` creates fails to prepare
      // here and is a perfectly good program. A `CREATE` that will not
      // prepare is the program's own error and is reported as one.
      if (schema) {
        record(s);
        failed = 1;
      }
      sqlite3_finalize(st);
      break;
    }
    if (!st) {
      // A trailing comment or a lone semicolon, which prepares to nothing.
      if (!tail || tail == at) break;
      at = tail;
      continue;
    }
    if (schema) {
      rc = sqlite3_step(st);
      if (rc != SQLITE_DONE && rc != SQLITE_ROW) {
        record(s);
        failed = 1;
        sqlite3_finalize(st);
        break;
      }
    }
    sqlite3_finalize(st);
    if (!tail || tail == at) break;
    at = tail;
  }
  free(text);
  return failed;
}

static void stub_scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
  (void)argc;
  (void)argv;
  sqlite3_result_null(ctx);
}

static void stub_step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
  (void)ctx;
  (void)argc;
  (void)argv;
}

static void stub_final(sqlite3_context *ctx) { sqlite3_result_null(ctx); }

// A function the program registers exists for the statement that calls it, so
// one with the same name and any arity is registered here. What it computes is
// never asked: nothing is stepped but the schema.
int tsi_sqlcheck_stub_function(void *pv, const char *name, int len, int aggregate) {
  TsiSqlDb *s = pv;
  char *n = malloc((size_t)len + 1);
  if (!n) return 1;
  memcpy(n, name, (size_t)len);
  n[len] = 0;
  int rc = aggregate ? sqlite3_create_function_v2(s->db, n, -1, SQLITE_UTF8, NULL, NULL,
                                                  stub_step, stub_final, NULL)
                     : sqlite3_create_function_v2(s->db, n, -1, SQLITE_UTF8, NULL,
                                                  stub_scalar, NULL, NULL, NULL);
  free(n);
  return rc == SQLITE_OK ? 0 : 1;
}

// Prepare one statement and hold it, so the column questions below can be
// asked of it. Answers the column count, or -1 with the message and the offset
// sqlite gave.
int tsi_sqlcheck_prepare(void *pv, const char *sql, int len) {
  TsiSqlDb *s = pv;
  sqlite3_finalize(s->stmt);
  s->stmt = NULL;
  s->msg[0] = 0;
  s->offset = -1;
  if (sqlite3_prepare_v2(s->db, sql, len, &s->stmt, NULL) != SQLITE_OK) {
    record(s);
    sqlite3_finalize(s->stmt);
    s->stmt = NULL;
    return -1;
  }
  // A text holding nothing but a comment prepares to no statement at all.
  if (!s->stmt) return 0;
  return sqlite3_column_count(s->stmt);
}

void tsi_sqlcheck_done(void *pv) {
  TsiSqlDb *s = pv;
  sqlite3_finalize(s->stmt);
  s->stmt = NULL;
}

// The full length, with as much of it as fits copied out. A caller that gets
// more than it offered asks again with room for it.
static int copy_out(const char *from, char *buf, int cap) {
  if (!from) return -1;
  int n = (int)strlen(from);
  if (n > 0) memcpy(buf, from, (size_t)(n < cap ? n : cap));
  return n;
}

int tsi_sqlcheck_message(void *pv, char *buf, int cap) {
  TsiSqlDb *s = pv;
  return copy_out(s->msg, buf, cap);
}

int tsi_sqlcheck_offset(void *pv) {
  TsiSqlDb *s = pv;
  return s->offset;
}

int tsi_sqlcheck_column_name(void *pv, int i, char *buf, int cap) {
  TsiSqlDb *s = pv;
  if (!s->stmt) return -1;
  return copy_out(sqlite3_column_name(s->stmt, i), buf, cap);
}

static int strict_table(TsiSqlDb *s, const char *schema, const char *table) {
  char key[192];
  snprintf(key, sizeof key, "%s.%s", schema, table);
  for (int i = 0; i < s->memo_n; i++) {
    if (strcmp(s->memo_key[i], key) == 0) return s->memo_strict[i];
  }
  if (!s->table_list) {
    const char *sql = "SELECT \"strict\" FROM pragma_table_list"
                      " WHERE \"schema\" = ?1 AND name = ?2";
    if (sqlite3_prepare_v2(s->db, sql, -1, &s->table_list, NULL) != SQLITE_OK) {
      sqlite3_finalize(s->table_list);
      s->table_list = NULL;
      return 0;
    }
  }
  sqlite3_reset(s->table_list);
  sqlite3_bind_text(s->table_list, 1, schema, -1, SQLITE_TRANSIENT);
  sqlite3_bind_text(s->table_list, 2, table, -1, SQLITE_TRANSIENT);
  int strict = sqlite3_step(s->table_list) == SQLITE_ROW
               && sqlite3_column_int(s->table_list, 0) != 0;
  sqlite3_reset(s->table_list);
  if (s->memo_n < STRICT_MEMO) {
    snprintf(s->memo_key[s->memo_n], sizeof s->memo_key[0], "%s", key);
    s->memo_strict[s->memo_n] = strict;
    s->memo_n++;
  }
  return strict;
}

static int kind_of(const char *decl) {
  if (!decl) return KIND_NONE;
  // The five `STRICT` allows, and nothing else can appear in one.
  if (sqlite3_stricmp(decl, "int") == 0 || sqlite3_stricmp(decl, "integer") == 0)
    return KIND_INT;
  if (sqlite3_stricmp(decl, "real") == 0) return KIND_REAL;
  if (sqlite3_stricmp(decl, "text") == 0) return KIND_TEXT;
  if (sqlite3_stricmp(decl, "blob") == 0) return KIND_BLOB;
  if (sqlite3_stricmp(decl, "any") == 0) return KIND_ANY;
  return KIND_NONE;
}

// What column `i` is guaranteed to hold, which is a question only a `STRICT`
// table answers.
//
// `sqlite3_column_decltype` answers for a column that comes from a table
// through a view, a join and a subquery alike, and `NULL` for an expression or
// an aggregate. The declared type is a guarantee where the table is `STRICT`,
// because every write to one is checked against it, and a comment anywhere
// else.
int tsi_sqlcheck_column_kind(void *pv, int i) {
  TsiSqlDb *s = pv;
  if (!s->stmt) return -1;
  const char *decl = sqlite3_column_decltype(s->stmt, i);
  if (!decl) return KIND_NONE;
  const char *schema = sqlite3_column_database_name(s->stmt, i);
  const char *table = sqlite3_column_table_name(s->stmt, i);
  const char *origin = sqlite3_column_origin_name(s->stmt, i);
  if (!schema || !table || !origin) return KIND_NONE;
  if (!strict_table(s, schema, table)) return KIND_NONE;
  int kind = kind_of(decl);
  if (kind == KIND_NONE) return KIND_NONE;

  int not_null = 0;
  const char *ignore_decl = NULL;
  const char *ignore_coll = NULL;
  int pk = 0;
  int autoinc = 0;
  if (sqlite3_table_column_metadata(s->db, schema, table, origin, &ignore_decl, &ignore_coll,
                                    &not_null, &pk, &autoinc)
      != SQLITE_OK) {
    not_null = 0;
  }
  return kind | (not_null ? KIND_NOT_NULL : 0);
}
