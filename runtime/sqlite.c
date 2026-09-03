// `node:sqlite`, over the amalgamation in `vendor/sqlite/`.
//
// What is here is the part that has to be C: opening a connection, stepping a
// statement, and turning one column of one row into a value this runtime owns.
// What is deliberately *not* here is any loop over a result row. A `SELECT`
// whose column list is written in the source has a known arity before the
// program runs, so `src/build/lower/sqlite.rs` emits the column reads in a
// straight line and this file never sees a row as a row. That is the whole
// reason `node:sqlite` is 424 ns a row there and the C underneath it is 28.
//
// The connection is one thread's. `SQLITE_THREADSAFE=2` is what says so, and
// the surface cannot express anything else: every member is synchronous and
// runs on its caller.
#include "rt.h"
#include "bigint.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include "sqlite3.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// The library initialises itself on the first `sqlite3_open`, `AUTOINIT` being
// left on: it was measured against an explicit initialise and moved nothing,
// and leaving it on is one trap fewer.

// What node's `Error` carries, less the two properties this runtime's `Error`
// has nowhere to put. The message is sqlite's own, which is what a program
// matching on `e.message` reads.
[[noreturn]] static void fail_db(sqlite3 *db) {
  tsi_throw_message(sqlite3_errmsg(db));
}

[[noreturn]] static void fail_code(int rc) {
  tsi_throw_message(sqlite3_errstr(rc));
}

typedef struct TsDatabase {
  int32_t rc;
  int32_t kind;
  sqlite3 *db;
  // Node lets a connection be closed and reopened, and every member on a
  // closed one throws by name rather than reaching a null handle.
  int32_t open;
  // What `location()` answers for the main database and what a reopen uses.
  TsString *path;
  int32_t read_bigints;
  int32_t allow_ext;
} TsDatabase;

typedef struct TsStatement {
  int32_t rc;
  int32_t kind;
  sqlite3_stmt *stmt;
  // The connection, held: a statement outliving its database is a use after
  // free inside sqlite rather than anything this runtime would catch.
  TsDatabase *db;
  int32_t read_bigints;
  int32_t return_arrays;
  int32_t allow_bare;
  int32_t allow_unknown;
  // Whether a walk is part way through the result, which is what an iterator
  // abandoned before its end has to reset.
  int32_t stepping;
  // How many parameters the text has, read once at `prepare`. What it decides
  // is whether a call has to clear the bindings at all: one that writes every
  // parameter overwrites all of them, and `sqlite3_clear_bindings` on a
  // statement about to be fully rebound is a walk over the whole vector for
  // nothing.
  int32_t params;
} TsStatement;

void ts_sqlite_db_dup(void *p) {
  TsDatabase *d = p;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("dup of a database whose count is already negative", d);
  if (d->kind != TS_OBJ_SQLITE_DB)
    rc_fail("dup of a database with a corrupt kind, probably already freed", d);
#endif
  d->rc++;
}

void ts_sqlite_db_drop(void *p) {
  TsDatabase *d = p;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("drop of a database whose count is already negative", d);
  if (d->kind != TS_OBJ_SQLITE_DB)
    rc_fail("drop of a database with a corrupt kind, probably already freed", d);
#endif
  if (--d->rc > 0) return;
  // `close_v2` and not `close`: a statement this runtime has already released
  // is finalised, but one still held by a program that dropped the database
  // first is not, and `close` would answer SQLITE_BUSY and leak the whole
  // connection rather than closing it when the last statement goes.
  if (d->db) sqlite3_close_v2(d->db);
  if (d->path) ts_str_drop(d->path);
  ts_free(d, (int64_t)sizeof *d);
}

TS_ELEM_OPS(ts_elem_sqlite_db, void, ts_sqlite_db_dup, ts_sqlite_db_drop);

void ts_sqlite_stmt_dup(void *p) {
  TsStatement *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a statement whose count is already negative", s);
  if (s->kind != TS_OBJ_SQLITE_STMT)
    rc_fail("dup of a statement with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_sqlite_stmt_drop(void *p) {
  TsStatement *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a statement whose count is already negative", s);
  if (s->kind != TS_OBJ_SQLITE_STMT)
    rc_fail("drop of a statement with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  if (s->stmt) sqlite3_finalize(s->stmt);
  ts_sqlite_db_drop(s->db);
  ts_free(s, (int64_t)sizeof *s);
}

TS_ELEM_OPS(ts_elem_sqlite_stmt, void, ts_sqlite_stmt_dup, ts_sqlite_stmt_drop);

static sqlite3 *live(TsDatabase *d) {
  if (!d->open || !d->db)
    tsi_throw_message("database is not open");
  return d->db;
}

static sqlite3_stmt *live_stmt(TsStatement *s) {
  if (!s->stmt) tsi_throw_message("statement has been finalized");
  return s->stmt;
}

// `new DatabaseSync(path, options)`.
//
// The two flags a program writes at the constructor and nothing else: `open`
// decides whether the connection is made now, and `readOnly` which of the two
// modes it is made in. The rest of node's options bag is read by the lowering,
// which has the literal in front of it.
void *ts_sqlite_open(TsString *path, int32_t open_now, int32_t read_only,
                     int32_t create, int32_t foreign_keys, int32_t dqs) {
  TsDatabase *d = ts_alloc((int64_t)sizeof(TsDatabase));
  memset(d, 0, sizeof *d);
  d->rc = 1;
  d->kind = TS_OBJ_SQLITE_DB;
  d->path = path;
  if (path) ts_str_dup(path);
  if (!open_now) return d;
  int flags = read_only ? SQLITE_OPEN_READONLY
                        : (SQLITE_OPEN_READWRITE | (create ? SQLITE_OPEN_CREATE : 0));
  const char *p = path ? ts_str_flatten(path) : ":memory:";
  sqlite3 *db = NULL;
  int rc = sqlite3_open_v2(p, &db, flags, NULL);
  if (rc != SQLITE_OK) {
    // The handle exists even where the open failed, and it is the only thing
    // that knows why; closing it before reading the message loses the message.
    const char *msg = db ? sqlite3_errmsg(db) : sqlite3_errstr(rc);
    char keep[256];
    size_t n = strlen(msg);
    if (n >= sizeof keep) n = sizeof keep - 1;
    memcpy(keep, msg, n);
    keep[n] = 0;
    if (db) sqlite3_close_v2(db);
    if (d->path) ts_str_drop(d->path);
    ts_free(d, (int64_t)sizeof *d);
    tsi_throw_message(keep);
  }
  d->db = db;
  d->open = 1;
  // Node's default and not sqlite's. Double-quoted string literals are
  // rejected in DML and accepted in DDL, which is a per-connection setting in
  // both engines rather than a compile-time define; `runtime/vendor/NOTICE`
  // is where that was measured.
  sqlite3_db_config(db, SQLITE_DBCONFIG_DQS_DML, dqs, NULL);
  sqlite3_db_config(db, SQLITE_DBCONFIG_DQS_DDL, 1, NULL);
  if (foreign_keys) sqlite3_exec(db, "PRAGMA foreign_keys = ON", NULL, NULL, NULL);
  return d;
}

void ts_sqlite_db_open(void *p) {
  TsDatabase *d = p;
  if (d->open) tsi_throw_message("database is already open");
  const char *path = d->path ? ts_str_flatten(d->path) : ":memory:";
  sqlite3 *db = NULL;
  int rc = sqlite3_open_v2(path, &db,
                           SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, NULL);
  if (rc != SQLITE_OK) {
    if (db) sqlite3_close_v2(db);
    fail_code(rc);
  }
  sqlite3_db_config(db, SQLITE_DBCONFIG_DQS_DML, 0, NULL);
  sqlite3_db_config(db, SQLITE_DBCONFIG_DQS_DDL, 1, NULL);
  d->db = db;
  d->open = 1;
}

void ts_sqlite_db_close(void *p) {
  TsDatabase *d = p;
  if (!d->open) tsi_throw_message("database is not open");
  // `close` rather than `close_v2`, because node reports the statements a
  // program forgot rather than deferring the close past them.
  int rc = sqlite3_close(d->db);
  if (rc != SQLITE_OK) fail_db(d->db);
  d->db = NULL;
  d->open = 0;
}


// `db.location(name)`, which answers null for a database with no file: the
// in-memory one and a temporary one both.
//
// `tsi_null` and not the null pointer, which is `undefined` here: node answers
// `null`, and a program can tell the two apart.
void *ts_sqlite_db_location(void *p, TsString *name) {
  TsDatabase *d = p;
  const char *file = sqlite3_db_filename(live(d), name ? ts_str_flatten(name) : "main");
  if (!file || !*file) return tsi_null;
  return ts_str_new_lit(file);
}

void ts_sqlite_exec(void *p, TsString *sql) {
  TsDatabase *d = p;
  char *err = NULL;
  int rc = sqlite3_exec(live(d), ts_str_flatten(sql), NULL, NULL, &err);
  if (rc != SQLITE_OK) {
    char keep[512];
    const char *msg = err ? err : sqlite3_errstr(rc);
    size_t n = strlen(msg);
    if (n >= sizeof keep) n = sizeof keep - 1;
    memcpy(keep, msg, n);
    keep[n] = 0;
    if (err) sqlite3_free(err);
    tsi_throw_message(keep);
  }
}

void *ts_sqlite_prepare(void *p, TsString *sql) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  sqlite3_stmt *st = NULL;
  const char *text = ts_str_flatten(sql);
  // `PREPARE_PERSISTENT`, because every statement here is one a program held
  // on to: `prepare` hands the object back and nothing else finalises it.
  int rc = sqlite3_prepare_v3(db, text, (int)sql->len + 1,
                              SQLITE_PREPARE_PERSISTENT, &st, NULL);
  if (rc != SQLITE_OK) {
    if (st) sqlite3_finalize(st);
    fail_db(db);
  }
  TsStatement *s = ts_alloc((int64_t)sizeof(TsStatement));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_SQLITE_STMT;
  s->stmt = st;
  s->db = d;
  s->read_bigints = d->read_bigints;
  s->params = sqlite3_bind_parameter_count(st);
  ts_sqlite_db_dup(d);
  return s;
}

// What the compiler predicted the result columns are, checked once here rather
// than read per row.
//
// The lowering reads a `SELECT`'s column list out of the source and lays the
// row out from it, so every read after this is a store at a known offset with
// no `sqlite3_column_name` anywhere near it. That is only sound while sqlite
// agrees, and a prediction that is wrong would otherwise put one column's
// value under another column's name. Paid once per `prepare`.
void ts_sqlite_pin_columns(void *p, TsArray *names) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  int n = sqlite3_column_count(st);
  if ((int64_t)n != names->len) {
    tsi_throw_message(
        "the statement answers a different number of columns than its text said");
  }
  TsString **want = (TsString **)(void *)names->data;
  for (int i = 0; i < n; i++) {
    const char *got = sqlite3_column_name(st, i);
    const char *ours = ts_str_flatten(want[i]);
    if (!got || strcmp(got, ours) != 0) {
      tsi_throw_message("the statement names a column its text did not");
    }
  }
}



// `stmt.columns()`, one record per result column.
//
// Built here rather than emitted, unlike everything else on this boundary,
// because it is the one member whose answer is not on any path a row takes: it
// is metadata, read once, and a loop in C is smaller than five emitted calls a
// column. The fields are in the layout's own order, which is alphabetical, and
// `abi-check` is what holds this struct against the table that declares it.
typedef struct {
  void *column;
  void *database;
  TsString *name;
  void *table;
  void *type;
} TsRecStatementColumn;

// `null` and not `undefined` for the four that can be absent, which is what
// node answers for a column that is an expression rather than a table's. The
// null pointer is `undefined` here, so the singleton is what says the other.
static void *named(const char *n) {
  return n ? (void *)ts_str_new_lit(n) : tsi_null;
}

TsArray *ts_sqlite_columns(void *p, const TsElemOps *ops) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  int n = sqlite3_column_count(st);
  TsArray *out = ts_array_new(8, 0, ops);
  for (int i = 0; i < n; i++) {
    TsRecStatementColumn *c = ts_alloc((int64_t)sizeof *c);
    c->column = named(sqlite3_column_origin_name(st, i));
    c->database = named(sqlite3_column_database_name(st, i));
    const char *name = sqlite3_column_name(st, i);
    c->name = ts_str_new_lit(name ? name : "");
    c->table = named(sqlite3_column_table_name(st, i));
    c->type = named(sqlite3_column_decltype(st, i));
    memcpy(ts_array_push_slot(out), &c, 8);
  }
  return out;
}





// The binds. One per type the compiler already knows, which is what makes a
// bound argument a call and not a marshalling pass: `stmt.run(i, name, v)`
// with those three types in hand is three of these and nothing between them.
void ts_sqlite_bind_null(void *p, double i) {
  TsStatement *s = p;
  sqlite3_bind_null(live_stmt(s), (int)i);
}

void ts_sqlite_bind_int(void *p, double i, double v) {
  TsStatement *s = p;
  sqlite3_bind_int64(live_stmt(s), (int)i, (sqlite3_int64)v);
}

void ts_sqlite_bind_double(void *p, double i, double v) {
  TsStatement *s = p;
  sqlite3_bind_double(live_stmt(s), (int)i, v);
}

// `SQLITE_TRANSIENT`, which copies. Static would hand sqlite a pointer into a
// `TsString` it reads until the statement resets, and the string is released
// at the end of the statement that bound it: the count is the caller's and
// nothing here can hold it past the call. That is the use after free
// `just rc` and `just sanitize` are the gates for.
void ts_sqlite_bind_text(void *p, double i, TsString *v) {
  TsStatement *s = p;
  sqlite3_bind_text64(live_stmt(s), (int)i, ts_str_flatten(v),
                      (sqlite3_uint64)v->len, SQLITE_TRANSIENT, SQLITE_UTF8);
}

void ts_sqlite_bind_blob(void *p, double i, TsArray *v) {
  TsStatement *s = p;
  sqlite3_bind_blob64(live_stmt(s), (int)i, v->data, (sqlite3_uint64)v->len,
                      SQLITE_TRANSIENT);
}

void ts_sqlite_bind_bigint(void *p, double i, void *v) {
  TsStatement *s = p;
  sqlite3_bind_int64(live_stmt(s), (int)i, ts_bigint_to_i64_wrap(v));
}



// One step. 1 where a row is ready, 0 where the statement is done.
int32_t ts_sqlite_step(void *p) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  int rc = sqlite3_step(st);
  if (rc == SQLITE_ROW) {
    s->stepping = 1;
    return 1;
  }
  s->stepping = 0;
  if (rc == SQLITE_DONE) return 0;
  // The reset is what carries the error out of the statement, `step` having
  // reported only that something went wrong.
  sqlite3_reset(st);
  fail_db(sqlite3_db_handle(st));
}

// What a call does before it binds, which is as close to nothing as it can be.
//
// The statement is left reset by whatever ran last, so the reset here is for
// the one case that does not: a walk abandoned part way, which is what an
// exception between a step and its reset leaves behind. And the bindings are
// cleared only where the call writes fewer parameters than the text has, node
// answering `null` for one nobody bound rather than what the call before left
// there. Both are a field read and a predicted branch; both used to be a
// sqlite call on every `run`.
void ts_sqlite_begin(void *p, double bound) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  if (s->stepping) {
    s->stepping = 0;
    sqlite3_reset(st);
  }
  if ((int)bound < s->params) sqlite3_clear_bindings(st);
}


// Reset without clearing what was bound, for the walk between two rows of one
// result: `all()` steps to the end and resets, and the bindings are the
// caller's until the next call replaces them.
void ts_sqlite_reset_keep(void *p) {
  TsStatement *s = p;
  s->stepping = 0;
  sqlite3_reset(live_stmt(s));
}

void ts_sqlite_stmt_close(void *p) {
  TsStatement *s = p;
  if (s->stmt) {
    sqlite3_finalize(s->stmt);
    s->stmt = NULL;
  }
}

TsString *ts_sqlite_stmt_sql(void *p) {
  TsStatement *s = p;
  const char *t = sqlite3_sql(live_stmt(s));
  return t ? ts_str_new_lit(t) : NULL;
}

TsString *ts_sqlite_stmt_expanded(void *p) {
  TsStatement *s = p;
  char *t = sqlite3_expanded_sql(live_stmt(s));
  if (!t) return NULL;
  TsString *out = ts_str_new_lit(t);
  sqlite3_free(t);
  return out;
}

void ts_sqlite_set_read_bigints(void *p, int32_t on) {
  TsStatement *s = p;
  s->read_bigints = on;
}


void ts_sqlite_set_allow_bare(void *p, int32_t on) {
  TsStatement *s = p;
  s->allow_bare = on;
}

void ts_sqlite_set_allow_unknown(void *p, int32_t on) {
  TsStatement *s = p;
  s->allow_unknown = on;
}

// What `run()` answers, which is a question of the connection rather than of
// the statement: sqlite counts them per database.
double ts_sqlite_changes(void *p) {
  TsStatement *s = p;
  return (double)sqlite3_changes64(sqlite3_db_handle(live_stmt(s)));
}

double ts_sqlite_last_rowid(void *p) {
  TsStatement *s = p;
  return (double)sqlite3_last_insert_rowid(sqlite3_db_handle(live_stmt(s)));
}



// Reading one cell.
//
// `col_type` first, then the one reader the tag names. Both are emitted at the
// call, so a column the program went on to compare with a number costs the
// switch and one load rather than a value that carries its own tag for ever.
int32_t ts_sqlite_col_type(void *p, double i) {
  TsStatement *s = p;
  return (int32_t)sqlite3_column_type(s->stmt, (int)i);
}

double ts_sqlite_col_double(void *p, double i) {
  TsStatement *s = p;
  return sqlite3_column_double(s->stmt, (int)i);
}

// An `INTEGER` as a `number`, which node does unless the statement was told to
// read BigInts. A value no double can hold is node's `ERR_OUT_OF_RANGE` naming
// it rather than a rounded answer.
double ts_sqlite_col_int(void *p, double i) {
  TsStatement *s = p;
  sqlite3_int64 v = sqlite3_column_int64(s->stmt, (int)i);
  if (v > 9007199254740992LL || v < -9007199254740992LL) {
    char msg[128];
    char digits[24];
    int64_t n = tsi_int_to_buf((int64_t)v, digits);
    digits[n] = 0;
    snprintf(msg, sizeof msg,
             "Value is too large to be represented as a JavaScript number: %s",
             digits);
    tsi_throw_named("RangeError", msg);
  }
  return (double)v;
}

void *ts_sqlite_col_bigint(void *p, double i) {
  TsStatement *s = p;
  return ts_bigint_from_i64(sqlite3_column_int64(s->stmt, (int)i));
}

TsString *ts_sqlite_col_text(void *p, double i) {
  TsStatement *s = p;
  const unsigned char *t = sqlite3_column_text(s->stmt, (int)i);
  int n = sqlite3_column_bytes(s->stmt, (int)i);
  if (!t) return ts_str_new_lit("");
  // One bump allocation and one copy. sqlite's buffer is good until the next
  // step or reset, which is not long enough to borrow.
  char *bytes = NULL;
  TsString *out = tsi_str_grow((int64_t)n, &bytes);
  memcpy(bytes, t, (size_t)n);
  out->len = n;
  out->u16len = u16_len_of(bytes, n);
  return out;
}

TsArray *ts_sqlite_col_blob(void *p, double i) {
  TsStatement *s = p;
  const void *b = sqlite3_column_blob(s->stmt, (int)i);
  int n = sqlite3_column_bytes(s->stmt, (int)i);
  TsArray *out = ts_array_new(1, n, NULL);
  if (b && n) memcpy(out->data, b, (size_t)n);
  return out;
}

int32_t ts_sqlite_reads_bigints(void *p) {
  TsStatement *s = p;
  return s->read_bigints;
}
