// `node:sqlite`, over the amalgamation in `vendor/sqlite/`.
//
// What is here is the part that has to be C: opening a connection, stepping a
// statement, and turning one column of one row into a value this runtime owns.
// What is deliberately *not* here is any loop over a result row. A `SELECT`
// whose column list is written in the source has a known arity before the
// program runs, so `crates/ferrits/src/build/lower/sqlite.rs` emits the column reads in a
// straight line and this file never sees a row as a row. That is the whole
// reason `node:sqlite` is 424 ns a row there and the C underneath it is 28.
//
// The connection is one thread's. `SQLITE_THREADSAFE=2` is what says so, and
// the surface cannot express anything else: every member is synchronous and
// runs on its caller.
#include "rt.h"
#include "bigint.h"
#include "async.h"
#include "collections.h"
#include "except.h"
#include "pool.h"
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
  // The authorizer, held: sqlite keeps a bare pointer to it and a program may
  // have let go of the lambda. One per connection, so setting a second
  // releases the first.
  TsClosureRef *authorizer;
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
  if (d->authorizer) ts_closure_drop(d->authorizer);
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

// `db.isTransaction`, which is whether a statement has opened one and not
// closed it: sqlite answers the opposite question and this is its negation.
int32_t ts_sqlite_in_transaction(void *p) {
  TsDatabase *d = p;
  return sqlite3_get_autocommit(live(d)) ? 0 : 1;
}

// `db.enableLoadExtension(on)` and `db.loadExtension(path)`.
//
// Two switches rather than one: sqlite has a C-level enable that the SQL
// function `load_extension()` does not follow, and node's own surface leaves
// the SQL half off. `SQLITE_DBCONFIG_ENABLE_LOAD_EXTENSION` with a 1 in the
// second slot is what turns on the C entry point alone.
void ts_sqlite_enable_load_extension(void *p, int32_t on) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  if (sqlite3_db_config(db, SQLITE_DBCONFIG_ENABLE_LOAD_EXTENSION, on ? 1 : 0, NULL)
      != SQLITE_OK) {
    fail_db(db);
  }
  d->allow_ext = on;
}

void ts_sqlite_load_extension(void *p, TsString *path, TsString *entry) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  if (!d->allow_ext) tsi_throw_message("extension loading is not allowed");
  char *err = NULL;
  int rc = sqlite3_load_extension(db, ts_str_flatten(path),
                                  entry ? ts_str_flatten(entry) : NULL, &err);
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

void ts_sqlite_enable_defensive(void *p, int32_t on) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  if (sqlite3_db_config(db, SQLITE_DBCONFIG_DEFENSIVE, on ? 1 : 0, NULL) != SQLITE_OK) {
    fail_db(db);
  }
}

// `db.serialize()`, which is the whole database as bytes.
//
// sqlite hands back memory it allocated with its own allocator, so the copy
// into an array this runtime owns is not avoidable: what a program holds has
// to be freed by `ts_free` like everything else.
TsArray *ts_sqlite_serialize(void *p, TsString *name) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  sqlite3_int64 n = 0;
  unsigned char *bytes =
      sqlite3_serialize(db, name ? ts_str_flatten(name) : "main", &n, 0);
  if (!bytes) tsi_throw_message("unable to serialize database");
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  memcpy(out->data, bytes, (size_t)n);
  sqlite3_free(bytes);
  return out;
}

// `db.deserialize(bytes)`, the other way.
//
// The bytes are copied into sqlite's own allocator rather than borrowed:
// `SQLITE_DESERIALIZE_FREEONCLOSE` then makes the connection own them, which
// is what lets the caller's array be released the moment this returns. A
// borrow would be a use after free the first time the program dropped it.
void ts_sqlite_deserialize(void *p, TsString *name, TsArray *bytes) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  sqlite3_int64 n = bytes->len;
  unsigned char *own = sqlite3_malloc64((sqlite3_uint64)n);
  if (!own) tsi_throw_message("out of memory");
  memcpy(own, bytes->data, (size_t)n);
  int rc = sqlite3_deserialize(db, name ? ts_str_flatten(name) : "main", own, n, n,
                               SQLITE_DESERIALIZE_FREEONCLOSE
                                   | SQLITE_DESERIALIZE_RESIZEABLE);
  if (rc != SQLITE_OK) fail_db(db);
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



// How a column value is held, handed over by the module the way `unknown`'s
// encoding is and for the same reason: a sum's tags are `ty::sum_slots`'s and
// vary with the member list, so nothing here could write them down.
//
// Only a program that registers a callback pays for this. Everywhere else the
// cells are emitted at the call, where the compiler has the tags in hand; this
// exists because sqlite calls *us*, and what it calls has to build a value
// before there is any emitted code to build one.
enum { CELL_NULL, CELL_NUM, CELL_BIGINT, CELL_STR, CELL_BYTES, CELL_KINDS };
static int32_t cell_tag[CELL_KINDS];
static const TsElemOps *cell_ops;

void ts_sqlite_set_cell_layout(const int32_t *tags, const TsElemOps *ops) {
  for (int i = 0; i < CELL_KINDS; i++) cell_tag[i] = tags[i];
  cell_ops = ops;
}

// A pointer under one of those tags, which is the encoding `emit.rs` writes:
// the tag is the low three bits and the block is sixteen-byte aligned, so they
// are free.
static void *tagged(const void *p, int kind) {
  return (void *)((uintptr_t)p | (uintptr_t)(uint32_t)cell_tag[kind]);
}

// One sqlite value as a cell. `NULL` is the singleton and not the null
// pointer: the second is `undefined` here and a program can tell them apart.
//
// `bigints` is node's `useBigIntArguments`, and it is off by default there:
// an integer no double holds throws rather than arriving as a `bigint`, which
// is the same rule a column read follows and the same message.
static void *cell_of(sqlite3_value *v, int bigints) {
  switch (sqlite3_value_type(v)) {
    case SQLITE_INTEGER: {
      sqlite3_int64 n = sqlite3_value_int64(v);
      // The heap form, because the cell's tag lives where a word keeps
      // its own.
      if (bigints) return tagged(ts_bigint_heap(ts_bigint_from_i64(n)), CELL_BIGINT);
      if (n > 9007199254740992LL || n < -9007199254740992LL) {
        char msg[128];
        char digits[24];
        int64_t len = tsi_int_to_buf((int64_t)n, digits);
        digits[len] = 0;
        snprintf(msg, sizeof msg,
                 "Value is too large to be represented as a JavaScript number: %s",
                 digits);
        tsi_throw_named("RangeError", msg);
      }
      return tsi_num_put((double)n, (uintptr_t)(uint32_t)cell_tag[CELL_NUM]);
    }
    case SQLITE_FLOAT: {
      return tsi_num_put(sqlite3_value_double(v), (uintptr_t)(uint32_t)cell_tag[CELL_NUM]);
    }
    case SQLITE_TEXT: {
      const unsigned char *t = sqlite3_value_text(v);
      int n = sqlite3_value_bytes(v);
      char *bytes = NULL;
      TsString *out = tsi_str_grow((int64_t)n, &bytes);
      if (t && n) memcpy(bytes, t, (size_t)n);
      out->len = n;
      out->u16len = u16_len_of(bytes, n);
      return tagged(out, CELL_STR);
    }
    case SQLITE_BLOB: {
      const void *b = sqlite3_value_blob(v);
      int n = sqlite3_value_bytes(v);
      TsArray *out = ts_array_new(1, n, NULL);
      if (b && n) memcpy(out->data, b, (size_t)n);
      return tagged(out, CELL_BYTES);
    }
    default: return tsi_null;
  }
}

// A cell back out, as this function's answer. What a program may return is
// node's `SQLInputValue`, which is the same five shapes.
static void result_of(sqlite3_context *ctx, void *cell) {
  uintptr_t w = (uintptr_t)cell;
  int32_t t = (int32_t)(w & 7);
  void *bare = (void *)(w & ~(uintptr_t)7);
  if (!cell || t == cell_tag[CELL_NULL]) {
    sqlite3_result_null(ctx);
  } else if (t == cell_tag[CELL_NUM]) {
    sqlite3_result_double(ctx, tsi_num_get(cell));
  } else if (t == cell_tag[CELL_BIGINT]) {
    sqlite3_result_int64(ctx, ts_bigint_to_i64_wrap(bare));
  } else if (t == cell_tag[CELL_STR]) {
    TsString *str = bare;
    sqlite3_result_text64(ctx, ts_str_flatten(str), (sqlite3_uint64)str->len,
                          SQLITE_TRANSIENT, SQLITE_UTF8);
  } else if (t == cell_tag[CELL_BYTES]) {
    TsArray *a = bare;
    sqlite3_result_blob64(ctx, a->data, (sqlite3_uint64)a->len, SQLITE_TRANSIENT);
  } else {
    sqlite3_result_error(ctx, "a function answered a value node:sqlite cannot store", -1);
  }
}

// What a registered function carries: the closure and how many arguments it
// declared. Held rather than borrowed, because sqlite keeps the registration
// until the connection closes and the program may have let go of the lambda.
typedef struct TsSqlFn {
  TsClosureRef *fn;
  int arity;
  int bigints;
} TsSqlFn;

static void sqlfn_free(void *p) {
  TsSqlFn *f = p;
  if (f->fn) ts_closure_drop(f->fn);
  ts_free(f, (int64_t)sizeof *f);
}

// A TypeScript closure called from C, which is the mechanism `node:ffi`'s
// `registerCallback` wants too and the one this half can have without it.
//
// sqlite hands the registration a `void *` of its own, so there is somewhere
// to put the closure and no trampoline is needed: what sqlite calls is this,
// and this looks the closure up. Every argument and the answer are the same
// five-shape cell, which is a pointer at the ABI either way, so the call is a
// switch on arity and nothing else. The count after the arguments is the
// closure ABI's, which every body declares whether or not it reads it; a
// native call would drop it on the floor and a `call_indirect` traps on a
// signature without it.
static void *call_closure(const TsClosureRef *c, void **a, int n) {
  void *e = c->env;
  void *f = c->code;
  int64_t k = n;
  switch (n) {
    case 0: return ((void *(*)(void *, int64_t))f)(e, k);
    case 1: return ((void *(*)(void *, void *, int64_t))f)(e, a[0], k);
    case 2: return ((void *(*)(void *, void *, void *, int64_t))f)(e, a[0], a[1], k);
    case 3:
      return ((void *(*)(void *, void *, void *, void *, int64_t))f)(e, a[0], a[1], a[2], k);
    case 4:
      return ((void *(*)(void *, void *, void *, void *, void *, int64_t))f)(e, a[0], a[1],
                                                                             a[2], a[3], k);
    case 5:
      return ((void *(*)(void *, void *, void *, void *, void *, void *, int64_t))f)(
          e, a[0], a[1], a[2], a[3], a[4], k);
    case 6:
      return ((void *(*)(void *, void *, void *, void *, void *, void *, void *, int64_t))f)(
          e, a[0], a[1], a[2], a[3], a[4], a[5], k);
    case 7:
      return ((void *(*)(void *, void *, void *, void *, void *, void *, void *, void *,
                         int64_t))f)(e, a[0], a[1], a[2], a[3], a[4], a[5], a[6], k);
    default:
      return ((void *(*)(void *, void *, void *, void *, void *, void *, void *, void *,
                         void *, int64_t))f)(e, a[0], a[1], a[2], a[3], a[4], a[5], a[6],
                                             a[7], k);
  }
}

// The most a registration may declare, which is what bounds the switch above.
#define TS_SQL_MAX_ARGS 8

static void sqlfn_call(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
  TsSqlFn *f = sqlite3_user_data(ctx);
  void *cells[TS_SQL_MAX_ARGS];
  int n = argc > TS_SQL_MAX_ARGS ? TS_SQL_MAX_ARGS : argc;
  for (int i = 0; i < n; i++) cells[i] = cell_of(argv[i], f->bigints);
  void *r = call_closure(f->fn, cells, n);
  result_of(ctx, r);
  // The cells and the answer belong to this call, and the closure took a
  // reference to whatever it kept. Releasing them through the element
  // operations the module handed over is the release the emitted code does.
  if (cell_ops) {
    for (int i = 0; i < n; i++) cell_ops->drop(cells[i]);
    cell_ops->drop(r);
  }
}

// `db.function(name, options, fn)`.
//
// `nArg` is the arity the closure declared, which node reads off `fn.length`
// and this compiler knows outright: a lambda's parameter list is in the
// source. `-1` is what `varargs` asks for, and the switch above is what caps
// how many of them reach the closure.
void ts_sqlite_function(void *p, TsString *name, double arity, int32_t deterministic,
                        int32_t direct_only, int32_t bigints, void *closure) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  TsSqlFn *f = ts_alloc((int64_t)sizeof(TsSqlFn));
  f->fn = closure;
  f->arity = (int)arity;
  f->bigints = bigints;
  int flags = SQLITE_UTF8;
  if (deterministic) flags |= SQLITE_DETERMINISTIC;
  if (direct_only) flags |= SQLITE_DIRECTONLY;
  int rc = sqlite3_create_function_v2(db, ts_str_flatten(name), (int)arity, flags, f,
                                      sqlfn_call, NULL, NULL, sqlfn_free);
  // `create_function_v2` runs the destructor itself when it fails, so the
  // closure has been given back already and must not be a second time.
  if (rc != SQLITE_OK) fail_db(db);
}

// What a registered aggregate carries.
//
// The accumulator is the program's own type rather than a column value, which
// is what node's `AggregateOptions<T>` says and what makes `(acc, v) => acc +
// v` compile: `T` is `number` there. Two things follow. It crosses the closure
// ABI as a double where it is a number and as a pointer otherwise, which is
// why `acc_num` is here; and where it is counted, this holds a reference for
// as long as the aggregation is running, which is what `acc_ops` is for.
typedef struct TsSqlAgg {
  TsClosureRef *step;
  // `null` where the aggregate has none, and then the accumulator is the
  // answer and has to be a column value in its own right.
  TsClosureRef *result;
  // `start` as a function, called once per aggregation. Where it is a plain
  // value instead, `start_bits` holds it and every aggregation takes a
  // reference to the same one.
  TsClosureRef *start_fn;
  uint64_t start_bits;
  const TsElemOps *acc_ops;
  int arity;
  int bigints;
  int acc_num;
} TsSqlAgg;

// One aggregation's state. sqlite zeroes this the first time it hands it over,
// so `ready` is what says the accumulator has been started.
typedef struct TsSqlAccum {
  int ready;
  uint64_t bits;
} TsSqlAccum;

// The accumulator, as the three shapes it crosses in.
//
// Every one of these is a `memcpy` and none is a cast through a pointer to
// another type. `*(void **)&bits` reads a `uint64_t` object as a `void *`,
// which is undefined however well it behaves at `-O1`: the release build
// inlines the aggregate's whole path and the string accumulator then faulted,
// where the development build ran. `runtime/text.c` says the same thing about
// the eight bytes in front of a growable buffer.
static double bits_num(uint64_t b) {
  double d;
  memcpy(&d, &b, sizeof d);
  return d;
}

static uint64_t num_bits(double d) {
  uint64_t b;
  memcpy(&b, &d, sizeof b);
  return b;
}

static void *bits_ptr(uint64_t b) {
  void *p;
  memcpy(&p, &b, sizeof p);
  return p;
}

static uint64_t ptr_bits(void *p) {
  uint64_t b;
  memcpy(&b, &p, sizeof b);
  return b;
}

static void sqlagg_free(void *p) {
  TsSqlAgg *a = p;
  if (a->step) ts_closure_drop(a->step);
  if (a->result) ts_closure_drop(a->result);
  if (a->start_fn) ts_closure_drop(a->start_fn);
  if (!a->start_fn && a->acc_ops && a->acc_ops->drop) {
    a->acc_ops->drop(bits_ptr(a->start_bits));
  }
  ts_free(a, (int64_t)sizeof *a);
}

// `start`, per aggregation. A function is called and a value is taken a
// reference to, which is what lets every aggregation over one registration
// share the same starting object.
static void accum_start(const TsSqlAgg *g, TsSqlAccum *acc) {
  if (acc->ready) return;
  acc->ready = 1;
  if (g->start_fn) {
    const TsClosureRef *c = g->start_fn;
    if (g->acc_num) {
      acc->bits = num_bits(((double (*)(void *, int64_t))c->code)(c->env, 0));
    } else {
      acc->bits = ptr_bits(((void *(*)(void *, int64_t))c->code)(c->env, 0));
    }
    return;
  }
  acc->bits = g->start_bits;
  // A table with no pair is what a type that is not counted answers, and a
  // `number` is one: calling through it is a jump to zero.
  if (g->acc_ops && g->acc_ops->dup) g->acc_ops->dup(bits_ptr(acc->bits));
}

// The step, which takes the accumulator first and answers the next one.
//
// Two switches rather than one, because the closure ABI passes a number as a
// double and everything else as a pointer, and which of the two the
// accumulator is, is the program's own choice. Everything after the
// accumulator is a column value and so a pointer either way.
static uint64_t call_step(const TsSqlAgg *g, uint64_t acc, void **a, int n) {
  const TsClosureRef *c = g->step;
  void *e = c->env;
  void *f = c->code;
  // The count the closure ABI ends on: the accumulator and every cell.
  int64_t k = 1 + n;
  if (g->acc_num) {
    double d = bits_num(acc);
    switch (n) {
      case 0: return num_bits(((double (*)(void *, double, int64_t))f)(e, d, k));
      case 1: return num_bits(((double (*)(void *, double, void *, int64_t))f)(e, d, a[0], k));
      case 2:
        return num_bits(
            ((double (*)(void *, double, void *, void *, int64_t))f)(e, d, a[0], a[1], k));
      case 3:
        return num_bits(((double (*)(void *, double, void *, void *, void *, int64_t))f)(
            e, d, a[0], a[1], a[2], k));
      default:
        return num_bits(
            ((double (*)(void *, double, void *, void *, void *, void *, int64_t))f)(
                e, d, a[0], a[1], a[2], a[3], k));
    }
  }
  void *p = bits_ptr(acc);
  void *r;
  switch (n) {
    case 0: r = ((void *(*)(void *, void *, int64_t))f)(e, p, k); break;
    case 1: r = ((void *(*)(void *, void *, void *, int64_t))f)(e, p, a[0], k); break;
    case 2:
      r = ((void *(*)(void *, void *, void *, void *, int64_t))f)(e, p, a[0], a[1], k);
      break;
    case 3:
      r = ((void *(*)(void *, void *, void *, void *, void *, int64_t))f)(e, p, a[0], a[1],
                                                                          a[2], k);
      break;
    default:
      r = ((void *(*)(void *, void *, void *, void *, void *, void *, int64_t))f)(
          e, p, a[0], a[1], a[2], a[3], k);
      break;
  }
  return ptr_bits(r);
}

// The most an aggregate's step may take past its accumulator.
#define TS_SQL_MAX_AGG_ARGS 4

static void sqlagg_step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
  TsSqlAgg *g = sqlite3_user_data(ctx);
  TsSqlAccum *acc = sqlite3_aggregate_context(ctx, (int)sizeof(TsSqlAccum));
  if (!acc) {
    sqlite3_result_error_nomem(ctx);
    return;
  }
  accum_start(g, acc);
  void *cells[TS_SQL_MAX_AGG_ARGS];
  int n = argc > TS_SQL_MAX_AGG_ARGS ? TS_SQL_MAX_AGG_ARGS : argc;
  for (int i = 0; i < n; i++) cells[i] = cell_of(argv[i], g->bigints);
  uint64_t next = call_step(g, acc->bits, cells, n);
  // The accumulator the step answered replaces the one it was given, so the
  // old one is released here: the step took no reference to it and this is
  // the only place holding one.
  if (g->acc_ops && g->acc_ops->drop && next != acc->bits) {
    g->acc_ops->drop(bits_ptr(acc->bits));
  }
  acc->bits = next;
  if (cell_ops) {
    for (int i = 0; i < n; i++) cell_ops->drop(cells[i]);
  }
}

static void sqlagg_final(sqlite3_context *ctx) {
  TsSqlAgg *g = sqlite3_user_data(ctx);
  // Zero, so this does not allocate: an aggregation over no rows never
  // stepped, and node still starts the accumulator and runs `result` on it.
  TsSqlAccum *held = sqlite3_aggregate_context(ctx, 0);
  TsSqlAccum empty = { 0, 0 };
  TsSqlAccum *acc = held ? held : &empty;
  accum_start(g, acc);
  void *answer;
  if (g->result) {
    const TsClosureRef *c = g->result;
    if (g->acc_num) {
      answer = ((void *(*)(void *, double, int64_t))c->code)(c->env, bits_num(acc->bits), 1);
    } else {
      answer = ((void *(*)(void *, void *, int64_t))c->code)(c->env, bits_ptr(acc->bits), 1);
    }
  } else if (g->acc_num) {
    // No `result`, so the accumulator is the answer. A number has to be put
    // under a tag to be one, which is the same box a column read builds.
    answer = tsi_num_put(bits_num(acc->bits), (uintptr_t)(uint32_t)cell_tag[CELL_NUM]);
  } else {
    answer = bits_ptr(acc->bits);
    if (cell_ops) cell_ops->dup(answer);
  }
  result_of(ctx, answer);
  if (cell_ops) cell_ops->drop(answer);
  if (g->acc_ops && g->acc_ops->drop) g->acc_ops->drop(bits_ptr(acc->bits));
}

// `db.aggregate(name, options)`.
void ts_sqlite_aggregate(void *p, TsString *name, double arity, int32_t bigints,
                         int32_t acc_num, const TsElemOps *acc_ops, void *start_fn,
                         double start_num, void *start_ptr, void *step, void *result) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  TsSqlAgg *g = ts_alloc((int64_t)sizeof(TsSqlAgg));
  memset(g, 0, sizeof *g);
  g->step = step;
  g->result = result;
  g->start_fn = start_fn;
  // The starting accumulator in whichever form it crosses, which `acc_num`
  // is what says: a number is its own bits and everything else is a pointer.
  if (acc_num) {
    g->start_bits = num_bits(start_num);
  } else {
    g->start_bits = ptr_bits(start_ptr);
  }
  g->acc_ops = acc_ops;
  g->arity = (int)arity;
  g->bigints = bigints;
  g->acc_num = acc_num;
  int rc = sqlite3_create_function_v2(db, ts_str_flatten(name), (int)arity, SQLITE_UTF8, g,
                                      NULL, sqlagg_step, sqlagg_final, sqlagg_free);
  if (rc != SQLITE_OK) fail_db(db);
}

// A session: what has changed in one database since it was opened.
//
// It holds the connection, because sqlite3_session keeps a bare pointer to it
// and a program may let go of the database first. `SQLITE_ENABLE_SESSION` and
// `SQLITE_ENABLE_PREUPDATE_HOOK` are both compiled in; the second is what the
// first is built on, and leaving it out is a library that builds and then
// fails at the first `createSession`.
typedef struct TsSession {
  int32_t rc;
  int32_t kind;
  sqlite3_session *session;
  TsDatabase *db;
} TsSession;

void ts_sqlite_session_dup(void *p) {
  TsSession *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a session whose count is already negative", s);
  if (s->kind != TS_OBJ_SQLITE_SESSION)
    rc_fail("dup of a session with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_sqlite_session_drop(void *p) {
  TsSession *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a session whose count is already negative", s);
  if (s->kind != TS_OBJ_SQLITE_SESSION)
    rc_fail("drop of a session with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  if (s->session) sqlite3session_delete(s->session);
  ts_sqlite_db_drop(s->db);
  ts_free(s, (int64_t)sizeof *s);
}

TS_ELEM_OPS(ts_elem_sqlite_session, void, ts_sqlite_session_dup, ts_sqlite_session_drop);

void *ts_sqlite_create_session(void *p, TsString *db_name, TsString *table) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  sqlite3_session *sess = NULL;
  int rc = sqlite3session_create(db, db_name ? ts_str_flatten(db_name) : "main", &sess);
  if (rc != SQLITE_OK) fail_db(db);
  // One table or every table. Node's `table` option is the first and its
  // absence is the second, which is what a null name means to sqlite.
  rc = sqlite3session_attach(sess, table ? ts_str_flatten(table) : NULL);
  if (rc != SQLITE_OK) {
    sqlite3session_delete(sess);
    fail_db(db);
  }
  TsSession *s = ts_alloc((int64_t)sizeof(TsSession));
  s->rc = 1;
  s->kind = TS_OBJ_SQLITE_SESSION;
  s->session = sess;
  s->db = d;
  ts_sqlite_db_dup(d);
  return s;
}

static sqlite3_session *live_session(TsSession *s) {
  if (!s->session) tsi_throw_message("session is not open");
  return s->session;
}

// The changes, either whole or as a patch. A patchset carries only the
// columns that changed, which is what makes it smaller and what makes it
// unable to detect a conflict the changeset would have.
static TsArray *session_bytes(void *p, int patch) {
  TsSession *s = p;
  sqlite3_session *sess = live_session(s);
  int n = 0;
  void *bytes = NULL;
  int rc = patch ? sqlite3session_patchset(sess, &n, &bytes)
                 : sqlite3session_changeset(sess, &n, &bytes);
  if (rc != SQLITE_OK) fail_code(rc);
  TsArray *out = ts_array_new(1, n, NULL);
  if (bytes && n) memcpy(out->data, bytes, (size_t)n);
  sqlite3_free(bytes);
  return out;
}

TsArray *ts_sqlite_session_changeset(void *p) { return session_bytes(p, 0); }
TsArray *ts_sqlite_session_patchset(void *p) { return session_bytes(p, 1); }

void ts_sqlite_session_close(void *p) {
  TsSession *s = p;
  if (s->session) {
    sqlite3session_delete(s->session);
    s->session = NULL;
  }
}

// `db.applyChangeset(bytes, options)`.
//
// `onConflict` is a number here and not a closure: node takes either, and the
// closure half is the callback mechanism this file already has. What it is
// not yet is declared, so a program gets the constant form and an error
// naming the other.
int32_t ts_sqlite_apply_changeset(void *p, TsArray *bytes, double on_conflict) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  int resolution = (int)on_conflict;
  int rc = sqlite3changeset_apply_v2(
      db, (int)bytes->len, bytes->data, NULL,
      // The conflict handler answers the same constant for every conflict,
      // which is what a number in `onConflict` means. sqlite has no way to
      // pass one without a function, so the resolution travels as the user
      // data and this reads it back.
      NULL, &resolution, NULL, NULL, 0);
  if (rc == SQLITE_ABORT) return 0;
  if (rc != SQLITE_OK) fail_db(db);
  return 1;
}

// `sqlite.backup(source, path, options)`.
//
// A page at a time on the pool, which is what the second argument to
// `sqlite3_backup_step` is for: a whole-database copy on the loop thread
// would hold every socket for as long as it took. The connection is only ever
// touched from the pool thread here, which is what `SQLITE_THREADSAFE=2`
// allows and what makes this the one member that leaves the calling thread.
typedef struct BackupWork {
  TsWork w;
  TsPromise *promise;
  TsDatabase *db;
  char *path;
  char *source;
  char *target;
  int rate;
  int pages;
  int rc;
  char err[256];
} BackupWork;

static void backup_run(TsWork *w) {
  BackupWork *b = (BackupWork *)w;
  sqlite3 *dest = NULL;
  b->rc = sqlite3_open_v2(b->path, &dest,
                          SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, NULL);
  if (b->rc != SQLITE_OK) {
    snprintf(b->err, sizeof b->err, "%s",
             dest ? sqlite3_errmsg(dest) : sqlite3_errstr(b->rc));
    if (dest) sqlite3_close_v2(dest);
    return;
  }
  sqlite3_backup *bk = sqlite3_backup_init(dest, b->target, b->db->db, b->source);
  if (!bk) {
    b->rc = sqlite3_errcode(dest);
    snprintf(b->err, sizeof b->err, "%s", sqlite3_errmsg(dest));
    sqlite3_close_v2(dest);
    return;
  }
  do {
    b->rc = sqlite3_backup_step(bk, b->rate);
    b->pages = sqlite3_backup_pagecount(bk);
  } while (b->rc == SQLITE_OK || b->rc == SQLITE_BUSY || b->rc == SQLITE_LOCKED);
  sqlite3_backup_finish(bk);
  if (b->rc == SQLITE_DONE) {
    b->rc = SQLITE_OK;
  } else {
    snprintf(b->err, sizeof b->err, "%s", sqlite3_errmsg(dest));
  }
  sqlite3_close_v2(dest);
}

static void backup_done(TsWork *w) {
  BackupWork *b = (BackupWork *)w;
  if (b->rc == SQLITE_OK) {
    tsi_promise_settle_num(b->promise, (double)b->pages);
  } else {
    tsi_promise_settle_error(b->promise, b->err);
  }
  ts_promise_drop(b->promise);
  ts_sqlite_db_drop(b->db);
  free(b->path);
  free(b->source);
  free(b->target);
  free(b);
}

static char *dup_str(TsString *s, const char *fallback) {
  const char *t = s ? ts_str_flatten(s) : fallback;
  size_t n = strlen(t);
  char *out = malloc(n + 1);
  if (!out) trap("out of memory starting a backup");
  memcpy(out, t, n + 1);
  return out;
}

TsPromise *ts_sqlite_backup(void *p, TsString *path, TsString *source, TsString *target,
                            double rate) {
  TsDatabase *d = p;
  live(d);
  BackupWork *b = calloc(1, sizeof *b);
  if (!b) trap("out of memory starting a backup");
  b->db = d;
  ts_sqlite_db_dup(d);
  b->path = dup_str(path, "");
  b->source = dup_str(source, "main");
  b->target = dup_str(target, "main");
  b->rate = (int)rate > 0 ? (int)rate : 100;
  TsPromise *promise = tsi_promise_for_num();
  b->promise = promise;
  ts_promise_dup(promise);
  b->w.run = backup_run;
  b->w.done = backup_done;
  if (!tsi_loop_submit(&b->w)) {
    tsi_promise_settle_error(promise, "could not start a backup");
    ts_promise_drop(promise);
    ts_sqlite_db_drop(d);
    free(b->path);
    free(b->source);
    free(b->target);
    free(b);
  }
  return promise;
}

// `db.setAuthorizer(fn)`.
//
// The one callback here with a signature that does not vary, so it needs
// neither the cell encoding nor an arity: five arguments, four of them a
// string or `null`, and a number back. sqlite keeps one authorizer per
// connection, so the previous closure is released when a new one replaces it.
static void authorizer_free(void *p) {
  if (p) ts_closure_drop(p);
}

// `null` and not the null pointer for a parameter sqlite left out, which is
// what node hands the callback and what a program compares against.
static void *auth_str(const char *p) {
  return p ? (void *)ts_str_new_lit(p) : tsi_null;
}

static int authorizer_call(void *ud, int action, const char *a, const char *b,
                           const char *c, const char *d) {
  const TsClosureRef *fn = ud;
  void *pa = auth_str(a), *pb = auth_str(b), *pc = auth_str(c), *pd = auth_str(d);
  double r = ((double (*)(void *, double, void *, void *, void *, void *, int64_t))fn->code)(
      fn->env, (double)action, pa, pb, pc, pd, 5);
  ts_str_drop(pa == tsi_null ? NULL : pa);
  ts_str_drop(pb == tsi_null ? NULL : pb);
  ts_str_drop(pc == tsi_null ? NULL : pc);
  ts_str_drop(pd == tsi_null ? NULL : pd);
  return (int)r;
}

void ts_sqlite_authorizer(void *p, void *closure) {
  TsDatabase *d = p;
  sqlite3 *db = live(d);
  if (sqlite3_set_authorizer(db, authorizer_call, closure) != SQLITE_OK) {
    ts_closure_drop(closure);
    fail_db(db);
  }
  authorizer_free(d->authorizer);
  d->authorizer = closure;
}

// The row a statement whose column list could not be read answers, which is
// node's own `Record<string, SQLOutputValue>` and a hash table here.
//
// Made by the runtime rather than emitted because the null-prototype bit lives
// on the table: `console.log` prints `[Object: null prototype]` in front of one
// and a program can see the difference. The cells are still emitted, one at a
// time, by the loop `crates/ferrits/src/build/lower/sqlite.rs` writes.
TsMap *ts_sqlite_row_new(const TsElemOps *vops) {
  TsMap *m = ts_map_new(1, NULL, vops);
  tsi_map_null_proto(m);
  return m;
}

double ts_sqlite_column_count(void *p) {
  TsStatement *s = p;
  return (double)sqlite3_column_count(live_stmt(s));
}

TsString *ts_sqlite_column_name(void *p, double i) {
  TsStatement *s = p;
  const char *n = sqlite3_column_name(s->stmt, (int)i);
  return ts_str_new_lit(n ? n : "");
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
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  for (int i = 0; i < n; i++) {
    TsRecStatementColumn *c = ts_alloc((int64_t)sizeof *c);
    c->column = named(sqlite3_column_origin_name(st, i));
    c->database = named(sqlite3_column_database_name(st, i));
    const char *name = sqlite3_column_name(st, i);
    c->name = ts_str_new_lit(name ? name : "");
    c->table = named(sqlite3_column_table_name(st, i));
    c->type = named(sqlite3_column_decltype(st, i));
    ts_store_ptr(ts_array_push_slot(out), c);
  }
  return out;
}





// Where a named parameter is, resolved once at the call.
//
// Node takes the name with its prefix and without: `$a` and `a` are the same
// parameter, and the bare spelling is what a program writes because `$` and
// `:` need quoting in an object key. sqlite knows only the prefixed form, so
// the bare one is tried under each prefix it could have had.
double ts_sqlite_bind_index(void *p, TsString *name) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  const char *n = ts_str_flatten(name);
  int at = sqlite3_bind_parameter_index(st, n);
  if (!at) {
    char pre[128];
    size_t len = strlen(n);
    if (len + 2 <= sizeof pre) {
      for (const char *c = "$:@"; *c && !at; c++) {
        pre[0] = *c;
        memcpy(pre + 1, n, len + 1);
        at = sqlite3_bind_parameter_index(st, pre);
      }
    }
  }
  if (!at) {
    char msg[256];
    snprintf(msg, sizeof msg, "Unknown named parameter '%s'", n);
    tsi_throw_message(msg);
  }
  return (double)at;
}

// Where the k-th anonymous parameter is, which is not k: node binds an object
// of names first and then fills what is left in order, so `SELECT ?, $n` with
// `({ n: 5 }, 7)` puts the 7 in the `?`. sqlite answers NULL for a parameter
// with no name, which is what says which those are.
double ts_sqlite_anon_index(void *p, double k) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  int want = (int)k;
  int seen = 0;
  for (int i = 1; i <= s->params; i++) {
    if (sqlite3_bind_parameter_name(st, i)) continue;
    if (seen++ == want) return (double)i;
  }
  char msg[128];
  snprintf(msg, sizeof msg,
           "the statement has %d anonymous parameter(s) and was given more", seen);
  tsi_throw_message(msg);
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

void ts_sqlite_bind_cell(void *p, double i, void *cell) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  uintptr_t w = (uintptr_t)cell;
  int32_t t = (int32_t)(w & 7);
  void *bare = (void *)(w & ~(uintptr_t)7);
  if (!cell || t == cell_tag[CELL_NULL]) {
    sqlite3_bind_null(st, (int)i);
  } else if (t == cell_tag[CELL_NUM]) {
    sqlite3_bind_double(st, (int)i, tsi_num_get(cell));
  } else if (t == cell_tag[CELL_BIGINT]) {
    sqlite3_bind_int64(st, (int)i, ts_bigint_to_i64_wrap(bare));
  } else if (t == cell_tag[CELL_STR]) {
    TsString *str = bare;
    sqlite3_bind_text64(st, (int)i, ts_str_flatten(str),
                        (sqlite3_uint64)str->len, SQLITE_TRANSIENT, SQLITE_UTF8);
  } else if (t == cell_tag[CELL_BYTES]) {
    TsArray *a = bare;
    sqlite3_bind_blob64(st, (int)i, a->data, (sqlite3_uint64)a->len, SQLITE_TRANSIENT);
  } else {
    tsi_throw_named("TypeError", "provided value cannot be bound to SQLite parameter");
  }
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
  // The message before the reset, not after. `sqlite3_reset` clears the
  // connection's error state, so reading it afterwards answers "not an error"
  // about a statement that plainly had one: every failure inside a registered
  // callback came out under that name.
  char keep[512];
  const char *msg = sqlite3_errmsg(sqlite3_db_handle(st));
  size_t n = strlen(msg ? msg : "");
  if (n >= sizeof keep) n = sizeof keep - 1;
  memcpy(keep, msg ? msg : "", n);
  keep[n] = 0;
  sqlite3_reset(st);
  tsi_throw_message(keep);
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

// `stmt.stat(counter)` and `stmt.resetStats()`, which are
// `sqlite3_stmt_status` under node's own names for the five it exposes. The
// name is written at the call, so which counter it is, is a constant here and
// the string never reaches the runtime.
double ts_sqlite_stat(void *p, double which, int32_t reset) {
  TsStatement *s = p;
  return (double)sqlite3_stmt_status(live_stmt(s), (int)which, reset);
}

void ts_sqlite_reset_stats(void *p) {
  TsStatement *s = p;
  sqlite3_stmt *st = live_stmt(s);
  // Reading with the reset flag is the only way to clear one, so every
  // counter node exposes is read and thrown away.
  static const int counters[] = { SQLITE_STMTSTATUS_SORT, SQLITE_STMTSTATUS_AUTOINDEX,
                                  SQLITE_STMTSTATUS_REPREPARE, SQLITE_STMTSTATUS_RUN,
                                  SQLITE_STMTSTATUS_MEMUSED };
  for (size_t i = 0; i < sizeof counters / sizeof *counters; i++) {
    sqlite3_stmt_status(st, counters[i], 1);
  }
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
