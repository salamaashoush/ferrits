// `ferrits:sql`'s postgres half: protocol version 3, on the socket.
//
// There is no libpq here and the reason is not speed. Measured on this
// machine, libpq's own buffered binary read with no field access is 91.1
// nanoseconds a row against a raw floor of 87 to 94, so it costs nothing to
// read through; `NEXT-POSTGRES.md` carries every number. What it costs is
// elsewhere. It has no amalgamation and this build has nowhere to run a
// `configure`. Its send queue is its own, and pipelining, which is the whole
// of the win at 13.10 microseconds a row against 1.91, needs the client to
// decide when to flush. And its rows arrive as a `char *` a field, where a
// column whose type is known while compiling wants to be decoded straight out
// of the socket buffer into a slot.
//
// So what is here is the part that has to be C: the framing, the handshake,
// and turning one field of one row into a value this runtime owns. What is
// deliberately not here is any loop over a result row, for the reason
// `runtime/sqlite.c` says: a `SELECT` whose column list is written in the
// source has its arity before the program runs, so `crates/ferrits/src/build/lower/pg.rs`
// emits the field reads in a straight line and this file never sees a row as
// a row.
#include "rt.h"
#include "async.h"
#include "poll.h"
#include "net.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include <openssl/base64.h>
#include <openssl/evp.h>
#include <openssl/hmac.h>
#include <openssl/sha.h>

#include <errno.h>
#include <math.h>
#include <fcntl.h>
#include <stdarg.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

// The object identifiers this decodes binary. Everything else is asked for as
// text, which is a per-column choice the Bind message makes: postgres takes a
// format code for each result column, so a statement can have both.
enum {
  OID_BOOL = 16,
  OID_BYTEA = 17,
  OID_INT8 = 20,
  OID_INT2 = 21,
  OID_INT4 = 23,
  OID_TEXT = 25,
  OID_OID = 26,
  OID_FLOAT4 = 700,
  OID_FLOAT8 = 701,
  OID_VARCHAR = 1043,
  // The three a column narrowed to a `Date` may be. Asked for binary, and
  // only where the compiler said so: the text form is whatever `DateStyle`
  // says and the binary one is a fixed number of microseconds since the
  // millennium, which is exact and needs no parser.
  OID_DATE = 1082,
  OID_TIMESTAMP = 1114,
  OID_TIMESTAMPTZ = 1184,
};

// 2000-01-01T00:00:00Z as milliseconds since 1970, which is what postgres
// counts its timestamps from and JavaScript does not.
#define PG_EPOCH_MS 946684800000.0

#define PG_MAX_PARAMS 64
// One bit of a `uint64_t` per connection, which is what bounds the pool. bun
// defaults to ten and libpq applications run tens; the bound is here so that
// "which connections has this statement been parsed on" is a word rather than
// a table, and a `max` above it is refused at the constructor by name.
#define PG_MAX_POOL 64

typedef struct TsPgStatement TsPgStatement;
typedef struct TsPgPool TsPgPool;

typedef struct TsPgConn {
  int32_t rc;
  int32_t kind;
  int fd;
  int32_t open;
  // The pool this came out of and which slot of it this is, so that giving it
  // back is a bit rather than a search. A connection with no pool is one the
  // runtime made for itself, which nothing does today.
  TsPgPool *pool;
  int32_t slot;
  // Whether the current conversation borrowed this connection and owes it
  // back at the `ReadyForQuery` that ends it. A connection `reserve` or
  // `begin` pinned is held by the program instead and this stays zero, which
  // is the whole difference between the two.
  int32_t lent;
  // The statement the current conversation is walking, so that the error path
  // can end that conversation without having been handed one: `fail_error` has
  // the connection and nothing else.
  TsPgStatement *cur;
  // Whether this conversation is the one that parsed `cur` on this slot. A
  // `Parse` that shared an implicit transaction with the statement that failed
  // was rolled back with it, so the bit it set has to come back off; one that
  // an earlier conversation committed has not and must not.
  int32_t parsed_now;
  // The record layer, where the connection asked for one. Postgres asks with
  // one 8-byte packet before the handshake and speaks its own protocol
  // underneath, so this is the same `runtime/tls.c` a socket gets and none of
  // the socket layer around it.
  void *tls;
  const TsTlsOps *tls_ops;
  void *tlsctx;
  // Whole messages, read in chunks. A field of the current row is a pointer
  // into this, which is what makes a read a load rather than a copy; it stays
  // valid until the next message is asked for, which is exactly one row.
  unsigned char *rbuf;
  size_t rcap, rhave, rat;
  unsigned char *wbuf;
  size_t wcap, wlen;
  int32_t named;
  // Last `ReadyForQuery` transaction status byte (`'I'` idle, `'T'` in
  // transaction block, `'E'` failed transaction block) and monotonic savepoint
  // counter for nested `SQLConnection.prototype.begin`.
  unsigned char tx_status;
  int64_t savepoint_seq;
  // The `CopyData` message being filled, and whether the row in it is empty.
  size_t copy_at;
  int32_t copy_first;
  // How far the pool thread has walked the framing, and whether it is running.
  size_t scan;
  int32_t busy;
  // What the loop watches this descriptor for, which the socket layer holds
  // itself so the loop needs no table keyed on descriptors.
  int32_t interest;
  // Notifications seen and not yet handed to the program, oldest first.
  struct PgNote *notes, *notes_tail;
  // The statements a tagged template prepared, by the interned literal that
  // wrote them. A `sql`...`` has its text before the program runs, so it is
  // one pointer per distinct query in the whole program and the scan is a
  // handful of compares against a round trip of 18.3 microseconds. Preparing
  // one every time would be the parse and the plan every time, and postgres
  // put 190 microseconds of planning into the `SELECT` this was measured on.
  TsPgStatement **cache;
  const TsString **cache_key;
  int32_t cache_n, cache_cap;
  TsString *user;
  TsString *password;
  TsString *database;
} TsPgConn;

// The connections a program's queries share, which is what `Ty::Sql` is.
//
// One connection is one conversation, and that is the protocol's own rule
// rather than a limit of this client: a second `Bind` while the first
// `Execute` is unanswered has nowhere for its rows to go. So what a program
// holds is the set, and a query borrows one of them for exactly as long as its
// conversation lasts. `max` defaults to one, so a program that writes
// `new SQL(url)` gets one connection and the behaviour it had before pools.
//
// The dialling is lazy after the first. A pool of ten that never runs two
// queries at once opens one socket, and the tenth is opened the first time ten
// coroutines are in flight together.
struct TsPgPool {
  int32_t rc;
  int32_t kind;
  TsString *url;
  int32_t max;
  int32_t n;
  int32_t open;
  TsPgConn *conn[PG_MAX_POOL];
  // One bit per slot, set while a conversation or a `reserve` holds it.
  uint64_t busy;
  // The statement names, pool-wide rather than per connection: a plan carries
  // one name and is parsed under it on every connection it runs on, so the
  // counter cannot be a connection's own.
  int32_t named;
  // The coroutines waiting for a connection, in the order they asked. A
  // release settles the head; one that finds nothing free when it wakes,
  // because a query that was not waiting took the connection first, asks
  // again. That is what makes a steal a second wait rather than a deadlock:
  // whoever stole it will release it, and that release settles the next head.
  TsPromise **waiting;
  int32_t nwait, waitcap;
  // The connection `listen` dedicates, and what it is listening for.
  //
  // One connection for every channel rather than one each, which is what a
  // session is for: `LISTEN` is per session and postgres delivers every
  // channel's notifications down the one it was asked on. It is taken out of
  // the pool for good, because the loop reads it and a query reading the same
  // socket would take the bytes the loop was watching for.
  TsPgConn *notify;
  struct PgListener *listeners;
  int32_t nlisten, listencap;
};

/// One channel and what a program wants done about it.
struct PgListener {
  char name[128];
  TsClosureRef *cb;
};

// A notification that has arrived and has not been handed to the program yet.
//
// Copied out of the read buffer the moment it is seen rather than pointed
// into it, because the buffer moves: `fill` compacts it and the pool thread
// grows it. And handed over from the loop rather than from wherever it was
// seen, because a callback that ran in the middle of a query's read loop would
// be the program re-entered mid-statement.
typedef struct PgNote {
  struct PgNote *next;
  char channel[128];
  TsString *payload;
} PgNote;

struct TsPgStatement {
  int32_t rc;
  int32_t kind;
  TsPgConn *c;
  // The pool a statement `prepare` answered belongs to, and the text it was
  // prepared from.
  //
  // A statement is a plan rather than a connection's property here: postgres
  // names a prepared statement per session, so a plan that may run on any of
  // the pool's connections has to be `Parse`d on each of them the first time
  // it lands there. That `Parse` rides in the same flush as the `Bind`, so it
  // costs bytes and never a round trip, and `parsed` is which slots have seen
  // it. A statement whose `pool` is null is a connection's own, from
  // `conn.prepare` or from the template cache, and never moves.
  TsPgPool *pool;
  TsString *text;
  uint64_t parsed;
  char name[24];
  int32_t ncols;
  int32_t *ctype;
  int16_t *cformat;
  char **cname;
  int32_t nparams;
  int32_t *ptype;
  // The row that is current, as offsets into the connection's read buffer.
  const unsigned char *cell[PG_MAX_PARAMS];
  int32_t celllen[PG_MAX_PARAMS];
  int32_t have_row;
  // Whether a walk is still open, so the next execute drains what is left.
  int32_t running;
  // How many statements of the current batch have gone out unanswered.
  int32_t queued;
  // Held by the connection's own cache, which is what breaks the cycle: a
  // cached statement does not count its connection, and the connection
  // finalises what it cached when it goes.
  int32_t cached;
  // Whether the compiler's prediction has already been held against what
  // postgres described. A template's statement is prepared once and queried
  // forever, so the pin the emitted code runs every time is a compare.
  int32_t pinned;
  double affected;
  // What the next execute will bind.
  unsigned char *pbuf;
  size_t pcap, plen;
  int32_t pcount;
  int32_t poff[PG_MAX_PARAMS];
  int32_t psize[PG_MAX_PARAMS];
};

[[noreturn]] static void fail(const char *msg) { tsi_throw_message(msg); }

// The counting pair for each of the two, which `rc::counting_ops` names and
// `ty::BUILTINS` names again for the connection. The statement holds the
// connection that prepared it, so letting go of the last statement is what
// lets go of the socket.
void ts_pg_dup(void *p);
void ts_pg_drop(void *p);
void ts_pg_stmt_dup(void *p);
void ts_pg_stmt_drop(void *p);
void ts_pg_pool_dup(void *p);
void ts_pg_pool_drop(void *p);
// What a statement is freed with, which the connection needs for the ones it
// cached: their count is persistent, so a drop of one does nothing.
static void stmt_free(TsPgStatement *s);
static TsPgStatement *prepare_on(TsPgConn *c, TsString *sql);
static TsPgConn *pg_connect(TsString *url);
static void give_back(TsPgConn *c);
static void drain_quiet(TsPgConn *c);
static int32_t ts_pg_col_type(TsPgStatement *s, int at);
static void pg_capture_note(TsPgConn *c, const unsigned char *body, uint32_t len);
void ts_pg_simple(void *pv, TsString *sql);
int64_t ts_pg_conn_begin(void *pv);
void ts_pg_conn_commit(void *pv, int64_t sp);
void ts_pg_conn_rollback(void *pv, int64_t sp);
static void pg_watch(TsPgConn *c, int32_t want);
static void pg_free_notes(TsPgConn *c);
static void pg_nonblocking(TsPgConn *c, int on);

[[noreturn, gnu::format(printf, 1, 2)]] static void failf(const char *fmt, ...) {
  char msg[512];
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(msg, sizeof msg, fmt, ap);
  va_end(ap);
  tsi_throw_message(msg);
}

// ---------------------------------------------------------------- big endian

static void put32(unsigned char *p, uint32_t v) {
  p[0] = (unsigned char)(v >> 24);
  p[1] = (unsigned char)(v >> 16);
  p[2] = (unsigned char)(v >> 8);
  p[3] = (unsigned char)v;
}

static uint32_t get32(const unsigned char *p) {
  return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | p[3];
}

static uint16_t get16(const unsigned char *p) { return (uint16_t)(((uint32_t)p[0] << 8) | p[1]); }

// ------------------------------------------------------------- write buffer

static void wgrow(TsPgConn *c, size_t n) {
  if (c->wlen + n <= c->wcap) return;
  size_t want = c->wcap ? c->wcap : 4096;
  while (want < c->wlen + n) want *= 2;
  unsigned char *p = realloc(c->wbuf, want);
  if (!p) fail("out of memory writing to postgres");
  c->wbuf = p;
  c->wcap = want;
}

static void wbytes(TsPgConn *c, const void *p, size_t n) {
  wgrow(c, n);
  memcpy(c->wbuf + c->wlen, p, n);
  c->wlen += n;
}

static void wbyte(TsPgConn *c, unsigned char b) { wbytes(c, &b, 1); }
static void wstr(TsPgConn *c, const char *s) { wbytes(c, s, strlen(s) + 1); }
static void w32(TsPgConn *c, uint32_t v) {
  unsigned char b[4];
  put32(b, v);
  wbytes(c, b, 4);
}
static void w16(TsPgConn *c, uint16_t v) {
  unsigned char b[2] = { (unsigned char)(v >> 8), (unsigned char)v };
  wbytes(c, b, 2);
}

// A message whose length is written once its body is. The tag is already in
// the buffer and the four bytes after it are a hole.
static size_t begin(TsPgConn *c, char tag) {
  wbyte(c, (unsigned char)tag);
  size_t at = c->wlen;
  w32(c, 0);
  return at;
}

static void end(TsPgConn *c, size_t at) { put32(c->wbuf + at, (uint32_t)(c->wlen - at)); }

// The socket, or the record layer over it. The descriptor is blocking, so a
// `WANT_READ` or a `WANT_WRITE` is a renegotiation or a session ticket rather
// than a caller who has to come back: the next call is what waits.
static ssize_t conn_write(TsPgConn *c, const void *buf, size_t n) {
  if (!c->tls) return write(c->fd, buf, n);
  for (;;) {
    int64_t got = 0;
    const char *msg = NULL;
    int r = c->tls_ops->write(c->tls, buf, (int64_t)n, &got, &msg);
    if (r == TS_TLS_DONE) return (ssize_t)got;
    if (r == TS_TLS_FAILED) return -1;
  }
}

static ssize_t conn_read(TsPgConn *c, void *buf, size_t n) {
  if (!c->tls) return read(c->fd, buf, n);
  for (;;) {
    int64_t got = 0;
    const char *msg = NULL;
    int r = c->tls_ops->read(c->tls, buf, (int64_t)n, &got, &msg);
    if (r == TS_TLS_DONE) return (ssize_t)got;
    if (r == TS_TLS_FAILED) return -1;
  }
}

static void flush(TsPgConn *c) {
  size_t at = 0;
  while (at < c->wlen) {
    ssize_t n = conn_write(c, c->wbuf + at, c->wlen - at);
    if (n < 0) {
      if (!c->tls && errno == EINTR) continue;
      fail("the connection to postgres could not be written to");
    }
    at += (size_t)n;
  }
  c->wlen = 0;
}

// -------------------------------------------------------------- read buffer

// One more chunk, keeping whatever of the buffer has not been read yet. A
// field of the row before this one points into what is dropped here, which is
// why nothing may hold one across a step.
static int fill(TsPgConn *c) {
  if (c->rat > 0) {
    memmove(c->rbuf, c->rbuf + c->rat, c->rhave - c->rat);
    c->rhave -= c->rat;
    c->rat = 0;
  }
  if (c->rhave == c->rcap) {
    size_t want = c->rcap * 2;
    unsigned char *p = realloc(c->rbuf, want);
    if (!p) fail("out of memory reading from postgres");
    c->rbuf = p;
    c->rcap = want;
  }
  ssize_t n = conn_read(c, c->rbuf + c->rhave, c->rcap - c->rhave);
  if (n < 0) {
    if (!c->tls && errno == EINTR) return fill(c);
    return 0;
  }
  if (n == 0) return 0;
  c->rhave += (size_t)n;
  return 1;
}

// The next message: its tag, its body and the body's length. The body stays in
// the buffer and is good until the message after it is asked for.
static int next(TsPgConn *c, unsigned char *tag, const unsigned char **body, uint32_t *len) {
  for (;;) {
    if (c->rhave - c->rat >= 5) {
      uint32_t l = get32(c->rbuf + c->rat + 1);
      if (l < 4) return 0;
      if (c->rhave - c->rat >= (size_t)l + 1) {
        *tag = c->rbuf[c->rat];
        *body = c->rbuf + c->rat + 5;
        *len = l - 4;
        c->rat += (size_t)l + 1;
        if (*tag == 'Z' && *len >= 1) c->tx_status = (*body)[0];
        return 1;
      }
      // A message longer than the buffer: grow before asking for more, or the
      // read below never has room to complete it.
      while (c->rcap < (size_t)l + 1) {
        unsigned char *p = realloc(c->rbuf, c->rcap * 2);
        if (!p) fail("out of memory reading from postgres");
        c->rbuf = p;
        c->rcap *= 2;
      }
    }
    if (!fill(c)) return 0;
  }
}

// Everything up to the `ReadyForQuery` that ends the exchange, throwing at
// nothing.
//
// `next` rather than `next_useful`, because the message being walked past here
// is the one that already threw and a second `ErrorResponse` behind it would
// throw out of the unwinding of the first.
static void drain_quiet(TsPgConn *c) {
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  while (next(c, &tag, &body, &len))
    if (tag == 'Z') return;
}

// The conversation is over, so the connection goes back to the pool.
//
// This is in C rather than in a landing pad the builder emits, and that is the
// decision the whole pool rests on: the release has to happen on the error
// path as well, and `runtime/pg.c` is the only place that knows where a
// conversation ends. A connection `reserve` or `begin` pinned has `lent`
// clear, so this does nothing to one the program is holding.
static void end_conversation(TsPgConn *c) {
  TsPgStatement *s = c->cur;
  c->cur = NULL;
  c->parsed_now = 0;
  if (!c->lent) return;
  c->lent = 0;
  // A plan is on whichever connection it borrowed and on none between
  // queries; a connection's own statement stays where it was prepared.
  if (s && s->pool) s->c = NULL;
  give_back(c);
}

// The same, for a conversation postgres ended with an error rather than a
// `ReadyForQuery`: what is left of the exchange is read past, the walk is
// closed, and the `Parse` this conversation sent is taken back off the
// statement because postgres rolled it back with the transaction it shared.
static void abort_conversation(TsPgConn *c) {
  drain_quiet(c);
  if (c->cur) {
    c->cur->running = 0;
    c->cur->have_row = 0;
    c->cur->queued = 0;
    if (c->parsed_now) c->cur->parsed &= ~(1ull << c->slot);
  }
  end_conversation(c);
}

// postgres's own words. `M` is the message every error has, `C` the SQLSTATE
// and `P` a one-based character position in the statement.
[[noreturn]] static void fail_error(TsPgConn *c, const unsigned char *body, uint32_t len) {
  char msg[512] = "postgres reported an error with no message";
  char code[16] = "";
  char pos[16] = "";
  uint32_t at = 0;
  while (at < len && body[at]) {
    char field = (char)body[at++];
    const char *v = (const char *)body + at;
    size_t n = strnlen(v, len - at);
    if (field == 'M') snprintf(msg, sizeof msg, "%.*s", (int)n, v);
    if (field == 'C') snprintf(code, sizeof code, "%.*s", (int)n, v);
    if (field == 'P') snprintf(pos, sizeof pos, "%.*s", (int)n, v);
    at += (uint32_t)n + 1;
  }
  char out[640];
  if (pos[0]) snprintf(out, sizeof out, "%s (%s, at character %s)", msg, code, pos);
  else if (code[0]) snprintf(out, sizeof out, "%s (%s)", msg, code);
  else snprintf(out, sizeof out, "%s", msg);
  // On the stack before this, because the drain moves what `body` points at:
  // a field of the message is a pointer into the read buffer, exactly as a
  // field of a row is.
  abort_conversation(c);
  tsi_throw_message(out);
}

// The next message that is not one of the three the server may send at any
// time. `S` and `N` carry settings and notices and `A` a `LISTEN` payload;
// none of them answers anything asked for here.
static int next_useful(TsPgConn *c, unsigned char *tag, const unsigned char **body, uint32_t *len) {
  for (;;) {
    if (!next(c, tag, body, len)) return 0;
    // `A` is a notification and belongs to nothing that was asked for, so it
    // is taken out of the stream wherever it turns up and kept until the loop
    // can hand it over. It used to be skipped with the settings and the
    // notices, which is what made `LISTEN` impossible.
    if (*tag == 'A') {
      pg_capture_note(c, *body, *len);
      continue;
    }
    if (*tag == 'S' || *tag == 'N' || *tag == 'K') continue;
    if (*tag == 'E') fail_error(c, *body, *len);
    return 1;
  }
}

// ------------------------------------------------------------------- SCRAM

static size_t b64_encode(const unsigned char *in, size_t n, char *out) {
  size_t w = EVP_EncodeBlock((uint8_t *)out, in, n);
  out[w] = 0;
  return w;
}

static size_t b64_decode(const char *in, size_t n, unsigned char *out, size_t cap) {
  size_t w = 0;
  if (!EVP_DecodeBase64((uint8_t *)out, &w, cap, (const uint8_t *)in, n)) return 0;
  return w;
}

// One attribute out of a SCRAM message: `r=`, `s=` or `i=`, up to the comma.
static const char *scram_attr(const char *s, size_t n, char key, size_t *len) {
  size_t at = 0;
  while (at < n) {
    size_t end_at = at;
    while (end_at < n && s[end_at] != ',') end_at++;
    if (end_at - at >= 2 && s[at] == key && s[at + 1] == '=') {
      *len = end_at - at - 2;
      return s + at + 2;
    }
    at = end_at + 1;
  }
  return NULL;
}

static void hmac256(const unsigned char *key, size_t klen, const char *msg, size_t mlen,
                    unsigned char out[32]) {
  unsigned int n = 32;
  HMAC(EVP_sha256(), key, klen, (const unsigned char *)msg, mlen, out, &n);
}

// RFC 5802 with SHA-256, which is what postgres 14 and after ask for.
static void scram(TsPgConn *c, const char *password) {
  unsigned char raw[18];
  tsi_random_bytes(raw, sizeof raw);
  char nonce[64];
  b64_encode(raw, sizeof raw, nonce);

  char bare[128];
  int barelen = snprintf(bare, sizeof bare, "n=,r=%s", nonce);

  size_t at = begin(c, 'p');
  wstr(c, "SCRAM-SHA-256");
  w32(c, (uint32_t)(barelen + 3));
  wbytes(c, "n,,", 3);
  wbytes(c, bare, (size_t)barelen);
  end(c, at);
  flush(c);

  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  if (!next_useful(c, &tag, &body, &len) || tag != 'R' || len < 4 || get32(body) != 11)
    fail("postgres did not continue the SCRAM exchange");
  const char *first = (const char *)body + 4;
  size_t firstlen = len - 4;
  char server_first[512];
  if (firstlen >= sizeof server_first) fail("the SCRAM challenge is longer than this reads");
  memcpy(server_first, first, firstlen);
  server_first[firstlen] = 0;

  size_t rlen = 0, slen = 0, ilen = 0;
  const char *rnonce = scram_attr(server_first, firstlen, 'r', &rlen);
  const char *salt64 = scram_attr(server_first, firstlen, 's', &slen);
  const char *iters = scram_attr(server_first, firstlen, 'i', &ilen);
  if (!rnonce || !salt64 || !iters) fail("the SCRAM challenge is missing a field");
  unsigned char salt[128];
  size_t saltlen = b64_decode(salt64, slen, salt, sizeof salt);
  if (!saltlen) fail("the SCRAM salt could not be decoded");
  char itersz[16];
  snprintf(itersz, sizeof itersz, "%.*s", (int)ilen, iters);
  int rounds = atoi(itersz);
  if (rounds <= 0) fail("the SCRAM iteration count is not a number");

  unsigned char salted[32], client_key[32], stored[32], sig[32], proof[32];
  if (!PKCS5_PBKDF2_HMAC(password, strlen(password), salt, saltlen, (uint32_t)rounds,
                         EVP_sha256(), 32, salted))
    fail("the SCRAM key could not be derived");
  hmac256(salted, 32, "Client Key", 10, client_key);
  SHA256(client_key, 32, stored);

  char without[256];
  int wlen = snprintf(without, sizeof without, "c=biws,r=%.*s", (int)rlen, rnonce);
  char auth[1024];
  int alen = snprintf(auth, sizeof auth, "%.*s,%s,%.*s", barelen, bare, server_first, wlen, without);
  hmac256(stored, 32, auth, (size_t)alen, sig);
  for (int i = 0; i < 32; i++) proof[i] = (unsigned char)(client_key[i] ^ sig[i]);
  char proof64[64];
  size_t plen = b64_encode(proof, 32, proof64);

  at = begin(c, 'p');
  wbytes(c, without, (size_t)wlen);
  wbytes(c, ",p=", 3);
  wbytes(c, proof64, plen);
  end(c, at);
  flush(c);

  if (!next_useful(c, &tag, &body, &len) || tag != 'R' || len < 4 || get32(body) != 12)
    fail("postgres did not finish the SCRAM exchange");
}

// ------------------------------------------------------------------ connect

// `postgres://user:password@host:port/database`, and the two spellings of the
// scheme node and everyone else accept.
// What `sslmode` may say, which is libpq's own set and its own default.
// `prefer` asks for TLS and carries on without it where the server says no,
// and it does not check the certificate; `require` insists on the record layer
// and still does not check; `verify-full` is the one that authenticates the
// server. That is libpq's meaning of each word rather than this project's
// preference, and a client that meant something else by them would be a trap
// laid for everybody who has read postgres's own documentation.
enum { SSL_DISABLE = 0, SSL_PREFER = 1, SSL_REQUIRE = 2, SSL_VERIFY = 3 };

typedef struct {
  char host[256];
  char user[128];
  char password[256];
  char database[128];
  int port;
  int sslmode;
} PgUrl;

static void decode_into(char *out, size_t cap, const char *s, size_t n) {
  size_t w = 0;
  for (size_t i = 0; i < n && w + 1 < cap; i++) {
    if (s[i] == '%' && i + 2 < n) {
      char hex[3] = { s[i + 1], s[i + 2], 0 };
      out[w++] = (char)strtol(hex, NULL, 16);
      i += 2;
    } else {
      out[w++] = s[i];
    }
  }
  out[w] = 0;
}

static void parse_url(const char *url, PgUrl *u) {
  snprintf(u->host, sizeof u->host, "%s", "127.0.0.1");
  snprintf(u->user, sizeof u->user, "%s", "postgres");
  u->password[0] = 0;
  u->database[0] = 0;
  u->port = 5432;
  u->sslmode = SSL_PREFER;

  const char *at = strstr(url, "://");
  if (!at) failf("`%s` is not a postgres connection string", url);
  at += 3;
  const char *slash = strchr(at, '/');
  const char *query = strchr(at, '?');
  const char *authority_end = slash ? slash : (query ? query : at + strlen(at));
  // The last `@` rather than the first: a password may carry one encoded, and
  // a host may not carry one at all, so the last is the separator.
  const char *sep = NULL;
  for (const char *q = at; q < authority_end; q++)
    if (*q == '@') sep = q;
  const char *hostpart = at;
  if (sep) {
    const char *colon = memchr(at, ':', (size_t)(sep - at));
    decode_into(u->user, sizeof u->user, at, (size_t)((colon ? colon : sep) - at));
    if (colon) decode_into(u->password, sizeof u->password, colon + 1, (size_t)(sep - colon - 1));
    hostpart = sep + 1;
  }
  const char *colon = memchr(hostpart, ':', (size_t)(authority_end - hostpart));
  decode_into(u->host, sizeof u->host, hostpart, (size_t)((colon ? colon : authority_end) - hostpart));
  if (colon) {
    char p[16];
    decode_into(p, sizeof p, colon + 1, (size_t)(authority_end - colon - 1));
    u->port = atoi(p);
  }
  if (slash) {
    const char *end_db = query ? query : slash + 1 + strlen(slash + 1);
    decode_into(u->database, sizeof u->database, slash + 1, (size_t)(end_db - slash - 1));
  }
  if (!u->database[0]) snprintf(u->database, sizeof u->database, "%s", u->user);
  if (query) {
    const char *at2 = strstr(query, "sslmode=");
    if (at2) {
      at2 += 8;
      if (!strncmp(at2, "disable", 7)) u->sslmode = SSL_DISABLE;
      else if (!strncmp(at2, "prefer", 6)) u->sslmode = SSL_PREFER;
      else if (!strncmp(at2, "require", 7)) u->sslmode = SSL_REQUIRE;
      else if (!strncmp(at2, "verify-ca", 9)) u->sslmode = SSL_VERIFY;
      else if (!strncmp(at2, "verify-full", 11)) u->sslmode = SSL_VERIFY;
      else if (!strncmp(at2, "allow", 5)) u->sslmode = SSL_PREFER;
      else failf("`sslmode` is one of disable, allow, prefer, require, verify-ca or verify-full");
    }
  }
}

static int dial(const PgUrl *u) {
  char port[16];
  snprintf(port, sizeof port, "%d", u->port);
  struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM };
  struct addrinfo *list = NULL;
  if (getaddrinfo(u->host, port, &hints, &list) != 0 || !list)
    failf("postgres at `%s` could not be resolved", u->host);
  int fd = -1;
  for (struct addrinfo *a = list; a; a = a->ai_next) {
    fd = socket(a->ai_family, a->ai_socktype, a->ai_protocol);
    if (fd < 0) continue;
    if (connect(fd, a->ai_addr, a->ai_addrlen) == 0) break;
    close(fd);
    fd = -1;
  }
  freeaddrinfo(list);
  if (fd < 0) failf("postgres at `%s` refused the connection", u->host);
  int one = 1;
  setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
  return fd;
}

// `SSLRequest`, which is the one message with no tag and no reply of its own:
// eight bytes and a single byte back, `S` to go under TLS and `N` to carry on
// without it. It goes before the startup message because the whole protocol
// after it is inside the record layer.
static int ask_for_tls(TsPgConn *c, const PgUrl *u) {
  unsigned char req[8];
  put32(req, 8);
  put32(req + 4, 80877103);
  if (write(c->fd, req, 8) != 8) fail("postgres could not be asked for TLS");
  unsigned char answer = 0;
  ssize_t n = read(c->fd, &answer, 1);
  if (n != 1) fail("postgres closed the connection when asked for TLS");
  if (answer != 'S') {
    if (u->sslmode >= SSL_REQUIRE)
      fail("this connection asked for TLS and postgres will not do it; the server has `ssl` off, or `sslmode=disable` is what the URL wants");
    return 0;
  }
  // `verify-full` is the only mode that authenticates the server, which is
  // libpq's meaning and not a choice made here.
  TsString *host = ts_str_new_lit(u->host);
  c->tlsctx = ts_tlsctx_new(NULL, NULL, NULL, NULL, u->sslmode == SSL_VERIFY, 0);
  c->tls = tsi_tls_client(c->tlsctx, c->fd, host, &c->tls_ops);
  ts_str_drop(host);
  if (!c->tls) fail("a TLS connection to postgres could not be started");
  for (;;) {
    const char *msg = NULL;
    int r = c->tls_ops->handshake(c->tls, &msg);
    if (r == TS_TLS_DONE) break;
    if (r == TS_TLS_FAILED) failf("the TLS handshake with postgres failed: %s", msg ? msg : "no reason given");
  }
  return 1;
}

static TsPgConn *pg_connect(TsString *url) {
  PgUrl u;
  parse_url(ts_str_flatten(url), &u);
  TsPgConn *c = ts_alloc((int64_t)sizeof *c);
  c->kind = TS_OBJ_PG;
  c->rc = 1;
  c->fd = dial(&u);
  c->rcap = 1 << 16;
  c->rbuf = malloc(c->rcap);
  if (!c->rbuf) fail("out of memory opening a postgres connection");
  c->open = 1;
  c->tx_status = 'I';
  if (u.sslmode != SSL_DISABLE) ask_for_tls(c, &u);
  c->user = ts_str_new_lit(u.user);
  c->database = ts_str_new_lit(u.database);
  c->password = ts_str_new_lit(u.password);

  // StartupMessage has no tag: a length and the protocol version, then the
  // parameters and a terminator.
  size_t at = c->wlen;
  w32(c, 0);
  w32(c, 196608);
  wstr(c, "user");
  wstr(c, u.user);
  wstr(c, "database");
  wstr(c, u.database);
  wstr(c, "client_encoding");
  wstr(c, "UTF8");
  wbyte(c, 0);
  put32(c->wbuf + at, (uint32_t)(c->wlen - at));
  flush(c);

  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  for (;;) {
    if (!next_useful(c, &tag, &body, &len)) fail("postgres closed the connection during startup");
    if (tag == 'Z') break;
    if (tag != 'R') continue;
    uint32_t kind = len >= 4 ? get32(body) : 0;
    if (kind == 0) continue;                        // AuthenticationOk
    if (kind == 3) {                                // cleartext
      size_t p = begin(c, 'p');
      wstr(c, u.password);
      end(c, p);
      flush(c);
      continue;
    }
    if (kind == 10) {                               // SASL
      scram(c, u.password);
      continue;
    }
    if (kind == 5) fail("postgres asked for MD5, which this refuses: it is broken and `scram-sha-256` is the default from postgres 14");
    failf("postgres asked for an authentication method this does not have: %u", kind);
  }
  return c;
}

static void conn_close(TsPgConn *c) {
  if (!c->open) return;
  size_t at = begin(c, 'X');
  end(c, at);
  flush(c);
  close(c->fd);
  c->open = 0;
}

// ---------------------------------------------------------------------- pool

// A connection, and the pool's own count on it.
//
// The slot is taken before the socket, so a dial that throws leaves `n` where
// it was and the slot free for the next attempt.
static TsPgConn *dial_into(TsPgPool *p, int slot) {
  TsPgConn *c = pg_connect(p->url);
  c->pool = p;
  c->slot = slot;
  p->conn[slot] = c;
  if (slot >= p->n) p->n = slot + 1;
  return c;
}

// One connection out of the pool, marked busy, or an error naming the bound.
//
// The order is: a connection that is already open and free, then one more
// socket if the pool is allowed another, then the refusal. Opening last is
// what keeps a pool of ten to one socket for a program that never overlaps two
// queries.
static TsPgConn *acquire(TsPgPool *p) {
  if (!p->open) fail("the postgres pool is closed");
  for (int i = 0; i < p->n; i++) {
    if (p->busy & (1ull << i)) continue;
    p->busy |= 1ull << i;
    return p->conn[i];
  }
  if (p->n < p->max) {
    TsPgConn *c = dial_into(p, p->n);
    p->busy |= 1ull << c->slot;
    return c;
  }
  // A listening connection is the one kind that is busy for good, so it is
  // worth saying so: `max` has to leave room for it and a program that only
  // wanted to listen has nothing to tell it from a query that never ended.
  const char *listening = p->notify ? " One of them is listening, which takes it out of the "
                                      "pool until the last `unlisten`."
                                    : "";
  if (p->max == 1)
    failf("this pool's one connection is busy, and one connection is one conversation; "
          "`new SQL(url, { max: n })` opens more, and an `async` body waits for a free one "
          "where a script cannot.%s",
          listening);
  failf("all %d of this pool's connections are busy; an `async` body waits for a free one "
        "and a script cannot, so this needs a larger `max`.%s",
        p->max, listening);
}

// The connection back, and whoever has been waiting longest woken.
//
// Exactly one waiter per release. A settle is a microtask rather than a
// resumption, so between it and the woken query's own acquire a query that was
// never waiting may take the connection; that query will release it in turn,
// which settles the next head, so the wake cannot be lost.
static void give_back(TsPgConn *c) {
  TsPgPool *p = c->pool;
  if (!p) return;
  p->busy &= ~(1ull << c->slot);
  if (!p->nwait) return;
  TsPromise *w = p->waiting[0];
  p->nwait--;
  memmove(p->waiting, p->waiting + 1, (size_t)p->nwait * sizeof *p->waiting);
  tsi_promise_settle_void(w);
  ts_promise_drop(w);
}

// `new SQL(url, { max: n })`.
//
// The first connection is opened here rather than at the first query, so a URL
// that will not connect says so where it was written. It is opened *before*
// the pool is allocated, because a `ts_alloc` before a throw is a leak and
// nothing here unwinds C.
void *ts_pg_pool_new(TsString *url, double max) {
  int m = (int)max;
  if (m < 1) m = 1;
  if (m > PG_MAX_POOL) failf("`max` is at most %d connections and this asked for %d", PG_MAX_POOL, m);
  TsPgConn *first = pg_connect(url);
  TsPgPool *p = ts_alloc((int64_t)sizeof *p);
  p->kind = TS_OBJ_PG_POOL;
  p->rc = 1;
  p->max = m;
  p->open = 1;
  p->url = url;
  ts_str_dup(url);
  first->pool = p;
  first->slot = 0;
  p->conn[0] = first;
  p->n = 1;
  return p;
}

// Whether a query can have a connection now, which is what an `async` body
// tests before it decides to wait. A pool with a socket it has not opened yet
// is ready: opening one is what the acquire does.
int32_t ts_pg_pool_ready(void *pv) {
  TsPgPool *p = pv;
  if (p->n < p->max) return 1;
  for (int i = 0; i < p->n; i++)
    if (!(p->busy & (1ull << i))) return 1;
  return 0;
}

// A promise that settles when a connection is released.
//
// It carries nothing: what the woken query does is ask again, because the
// connection it was woken for may already be somebody else's.
TsPromise *ts_pg_pool_wait(void *pv) {
  TsPgPool *p = pv;
  TsPromise *out = tsi_promise_for_void();
  if (p->nwait == p->waitcap) {
    int32_t want = p->waitcap ? p->waitcap * 2 : 8;
    TsPromise **q = realloc(p->waiting, (size_t)want * sizeof *q);
    if (!q) fail("out of memory waiting for a postgres connection");
    p->waiting = q;
    p->waitcap = want;
  }
  ts_promise_dup(out);
  p->waiting[p->nwait++] = out;
  return out;
}

// The same two questions asked of a statement, which is how a `run` in an
// `async` body waits. A statement that is a connection's own rather than a
// plan is always ready: it has its connection and borrows nothing.
int32_t ts_pg_stmt_ready(void *pv) {
  TsPgStatement *s = pv;
  return s->pool ? ts_pg_pool_ready(s->pool) : 1;
}

TsPromise *ts_pg_stmt_wait(void *pv) {
  TsPgStatement *s = pv;
  if (!s->pool) {
    TsPromise *out = tsi_promise_for_void();
    tsi_promise_settle_void(out);
    return out;
  }
  return ts_pg_pool_wait(s->pool);
}

// `pool.reserve()`: a connection the program holds until it releases it.
//
// This is the unscoped half of the second type and `begin` is the scoped one.
// A reserved connection that is never released stays out of the pool until the
// pool closes, which is the program's own choice: nothing here can tell the
// difference between a connection a variable still names and one it does not,
// there being no finaliser that runs at a scope's end.
void *ts_pg_reserve(void *pv) {
  TsPgConn *c = acquire(pv);
  ts_pg_dup(c);
  return c;
}

void ts_pg_release(void *p) {
  TsPgConn *c = p;
  if (!c->pool) return;
  if (c->lent) return;
  if (!(c->pool->busy & (1ull << c->slot))) return;
  give_back(c);
}

void ts_pg_close(void *p) {
  TsPgPool *pool = p;
  if (!pool->open) return;
  pool->open = 0;
  // The listening connection comes off the loop before its descriptor is
  // closed, and its own descriptor goes back to blocking before anything
  // writes the `Terminate` to it.
  //
  // Without the first, the poller kept a descriptor nothing would ever close
  // the registration for: `poll.watched` never fell, `epoll_wait` had nothing
  // to wake it, and a program that listened and then closed the pool hung with
  // no work left to do. `/proc/<pid>/wchan` said `do_epoll_wait`, which is
  // what that looks like from outside.
  if (pool->notify) {
    pg_watch(pool->notify, 0);
    pg_nonblocking(pool->notify, 0);
    pg_free_notes(pool->notify);
    pool->notify = NULL;
  }
  for (int i = 0; i < pool->nlisten; i++) {
    if (pool->listeners[i].cb) ts_closure_drop(pool->listeners[i].cb);
  }
  pool->nlisten = 0;
  for (int i = 0; i < pool->n; i++) conn_close(pool->conn[i]);
}

// ------------------------------------------------------------ LISTEN / NOTIFY

// A notification, copied out of the read buffer the moment it is seen.
//
// `NotificationResponse` is the process id that sent it, the channel and the
// payload, each NUL-terminated. Both strings are copied because the buffer
// they point into is compacted by `fill` and grown by the pool thread, and a
// notification may sit here across either.
static void pg_capture_note(TsPgConn *c, const unsigned char *body, uint32_t len) {
  if (!c->pool || !c->pool->nlisten || len < 5) return;
  const char *chan = (const char *)body + 4;
  size_t cn = strnlen(chan, len - 4);
  if (4 + cn + 1 >= len) return;
  const char *payload = chan + cn + 1;
  size_t pn = strnlen(payload, len - 4 - cn - 1);
  PgNote *n = calloc(1, sizeof *n);
  if (!n) return;
  snprintf(n->channel, sizeof n->channel, "%.*s", (int)cn, chan);
  char *bytes = NULL;
  n->payload = tsi_str_grow((int64_t)pn, &bytes);
  memcpy(bytes, payload, pn);
  n->payload->len = (int64_t)pn;
  n->payload->u16len = u16_len_of(bytes, (int64_t)pn);
  if (c->notes_tail) c->notes_tail->next = n;
  else c->notes = n;
  c->notes_tail = n;
}

// Everything captured, handed to whoever asked for that channel.
//
// The queue is taken first and walked after, so a callback that listens or
// unlistens while it runs changes what happens next rather than what is
// happening now.
// What is queued and will never be handed over, thrown away rather than
// leaked: a pool going while a notification is in the queue is a program that
// has stopped listening.
static void pg_free_notes(TsPgConn *c) {
  PgNote *n = c->notes;
  c->notes = NULL;
  c->notes_tail = NULL;
  while (n) {
    PgNote *next = n->next;
    ts_str_drop(n->payload);
    free(n);
    n = next;
  }
}

static void pg_deliver_notes(TsPgConn *c) {
  PgNote *n = c->notes;
  c->notes = NULL;
  c->notes_tail = NULL;
  while (n) {
    PgNote *next = n->next;
    TsPgPool *p = c->pool;
    TsClosureRef *cb = NULL;
    if (p) {
      for (int i = 0; i < p->nlisten; i++) {
        if (!strcmp(p->listeners[i].name, n->channel)) {
          cb = p->listeners[i].cb;
          break;
        }
      }
    }
    if (cb) {
      ts_obj_dup(cb);
      ((void (*)(void *, TsString *, int64_t))cb->code)(cb->env, n->payload, 1);
      ts_closure_drop(cb);
    }
    ts_str_drop(n->payload);
    free(n);
    n = next;
  }
}

static void pg_nonblocking(TsPgConn *c, int on) {
  int fl = fcntl(c->fd, F_GETFL, 0);
  if (fl < 0) return;
  fcntl(c->fd, F_SETFL, on ? (fl | O_NONBLOCK) : (fl & ~O_NONBLOCK));
}

// One read that will not block, and whether the answer was "nothing yet".
//
// `conn_read` spins on the record layer's want-read, which is right for a
// blocking descriptor and wrong here: the loop said this one was readable
// once, and a record TLS has not finished is a wait for the next time it says
// so.
static ssize_t conn_read_nb(TsPgConn *c, void *buf, size_t n, int *again) {
  *again = 0;
  if (!c->tls) {
    ssize_t got = read(c->fd, buf, n);
    if (got < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
      *again = 1;
      return 0;
    }
    return got;
  }
  int64_t got = 0;
  const char *msg = NULL;
  int r = c->tls_ops->read(c->tls, buf, (int64_t)n, &got, &msg);
  if (r == TS_TLS_DONE) return (ssize_t)got;
  if (r == TS_TLS_FAILED) return -1;
  *again = 1;
  return 0;
}

// Whole messages out of what has arrived, without waiting for more.
//
// The framing walk `next` does with the blocking read taken out: a message
// that is not all here yet stays in the buffer until the descriptor is
// readable again. Only `A` is acted on, everything else reaching a listening
// connection being a setting or a notice that nobody asked for.
static void pg_drain_notes(TsPgConn *c) {
  for (;;) {
    if (c->rhave - c->rat >= 5) {
      uint32_t l = get32(c->rbuf + c->rat + 1);
      if (l >= 4 && c->rhave - c->rat >= (size_t)l + 1) {
        unsigned char tag = c->rbuf[c->rat];
        const unsigned char *body = c->rbuf + c->rat + 5;
        uint32_t len = l - 4;
        c->rat += (size_t)l + 1;
        if (tag == 'A') pg_capture_note(c, body, len);
        continue;
      }
      // A message longer than the buffer, which a large payload is: grow now
      // or the read below never has room to finish it.
      while (c->rcap < (size_t)l + 1) {
        unsigned char *p = realloc(c->rbuf, c->rcap * 2);
        if (!p) return;
        c->rbuf = p;
        c->rcap *= 2;
      }
    }
    if (c->rat > 0) {
      memmove(c->rbuf, c->rbuf + c->rat, c->rhave - c->rat);
      c->rhave -= c->rat;
      c->rat = 0;
    }
    if (c->rhave == c->rcap) {
      unsigned char *p = realloc(c->rbuf, c->rcap * 2);
      if (!p) return;
      c->rbuf = p;
      c->rcap *= 2;
    }
    int again = 0;
    ssize_t got = conn_read_nb(c, c->rbuf + c->rhave, c->rcap - c->rhave, &again);
    if (again) return;
    if (got <= 0) return;
    c->rhave += (size_t)got;
  }
}

// What the loop calls when the listening connection has something to say.
//
// `runtime/async.c` routes it here by the `kind` in the first eight bytes,
// which is how every watched descriptor in this runtime is routed.
void tsi_pg_event(void *cv, int32_t what, int32_t err) {
  TsPgConn *c = cv;
  (void)what;
  (void)err;
  pg_drain_notes(c);
  pg_deliver_notes(c);
}

static void pg_watch(TsPgConn *c, int32_t want) {
  if (c->interest == want) return;
  static const TsPollTagOps pg_poll_ops = { ts_pg_dup, ts_pg_drop, tsi_pg_event };
  if (!c->interest && want) tsi_loop_register_tag(TS_OBJ_PG, &pg_poll_ops);
  if (!tsi_loop_watch(c->fd, c->interest, want, c)) return;
  c->interest = want;
}

// An identifier as postgres reads one: double quotes, and a quote inside it
// doubled.
//
// Complete rather than careful, and that is what lets a channel be a value
// where `copy`'s table name has to be a literal. Quoting an identifier is
// total, so there is nothing a name could carry that would leave the
// identifier and reach the statement.
static void write_ident(char *out, size_t cap, const char *name) {
  size_t w = 0;
  if (cap < 3) {
    if (cap) out[0] = 0;
    return;
  }
  out[w++] = '"';
  for (const char *p = name; *p && w + 2 < cap; p++) {
    if (*p == '"') {
      if (w + 3 >= cap) break;
      out[w++] = '"';
    }
    out[w++] = *p;
  }
  out[w++] = '"';
  out[w] = 0;
}

// The connection every `LISTEN` in a program goes down, opened on the first.
//
// Taken out of the pool for good: the loop reads this descriptor, so a query
// on it would be two readers of one socket. Leaving room for it is `max`'s
// job, and a pool of one that listens has none left for a query, which is what
// the refusal in `acquire` already says.
static TsPgConn *notify_conn(TsPgPool *p) {
  if (p->notify) return p->notify;
  p->notify = acquire(p);
  return p->notify;
}

void ts_pg_listen(void *pv, TsString *chan, TsClosureRef *cb) {
  TsPgPool *p = pv;
  if (!p->open) fail("the postgres pool is closed");
  const char *name = ts_str_flatten(chan);
  if (strlen(name) >= 120) fail("a channel name is at most 119 bytes here");
  TsPgConn *c = notify_conn(p);
  // Blocking for the exchange, because `ts_pg_simple` waits for the
  // `ReadyForQuery` that ends it. Anything that arrives meanwhile is captured
  // rather than skipped, and handed over at the end.
  pg_watch(c, 0);
  pg_nonblocking(c, 0);
  // The listener goes in before the statement, so a notification arriving
  // during it has somewhere to go.
  if (p->nlisten == p->listencap) {
    int32_t want = p->listencap ? p->listencap * 2 : 4;
    struct PgListener *l = realloc(p->listeners, (size_t)want * sizeof *l);
    if (!l) fail("out of memory listening on a postgres channel");
    p->listeners = l;
    p->listencap = want;
  }
  int at = -1;
  for (int i = 0; i < p->nlisten; i++)
    if (!strcmp(p->listeners[i].name, name)) at = i;
  if (at < 0) {
    at = p->nlisten++;
    snprintf(p->listeners[at].name, sizeof p->listeners[at].name, "%s", name);
    p->listeners[at].cb = NULL;
  }
  if (p->listeners[at].cb) ts_closure_drop(p->listeners[at].cb);
  ts_obj_dup(cb);
  p->listeners[at].cb = cb;

  char quoted[264];
  char sql[300];
  write_ident(quoted, sizeof quoted, name);
  snprintf(sql, sizeof sql, "LISTEN %s", quoted);
  TsString *text = ts_str_new_lit(sql);
  ts_pg_simple(c, text);
  ts_str_drop(text);
  pg_nonblocking(c, 1);
  pg_watch(c, TS_POLL_READ);
  pg_deliver_notes(c);
}

void ts_pg_unlisten(void *pv, TsString *chan) {
  TsPgPool *p = pv;
  if (!p->open || !p->notify) return;
  const char *name = ts_str_flatten(chan);
  int at = -1;
  for (int i = 0; i < p->nlisten; i++)
    if (!strcmp(p->listeners[i].name, name)) at = i;
  if (at < 0) return;
  TsPgConn *c = p->notify;
  pg_watch(c, 0);
  pg_nonblocking(c, 0);
  char quoted[264];
  char sql[300];
  write_ident(quoted, sizeof quoted, name);
  snprintf(sql, sizeof sql, "UNLISTEN %s", quoted);
  TsString *text = ts_str_new_lit(sql);
  ts_pg_simple(c, text);
  ts_str_drop(text);
  if (p->listeners[at].cb) ts_closure_drop(p->listeners[at].cb);
  p->listeners[at] = p->listeners[--p->nlisten];
  // The last one off takes the descriptor off the loop, which is what lets a
  // program that has stopped listening exit: a watched descriptor is work the
  // loop counts. And it gives the connection back, because what took it out of
  // the pool was the listening and there is none left.
  if (p->nlisten) {
    pg_nonblocking(c, 1);
    pg_watch(c, TS_POLL_READ);
    pg_deliver_notes(c);
    return;
  }
  pg_deliver_notes(c);
  pg_free_notes(c);
  p->notify = NULL;
  give_back(c);
}

// ---------------------------------------------------------------- statements

// Everything up to the `ReadyForQuery` that ends the extended-query exchange.
static void drain(TsPgConn *c) {
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  while (next_useful(c, &tag, &body, &len))
    if (tag == 'Z') return;
}

// `Parse` and `Describe` on one connection, in one round trip.
//
// The caller has already borrowed the connection and is what decides whether
// what comes back is a plan the pool's other connections may also run, or a
// statement of this connection's own.
static TsPgStatement *prepare_on(TsPgConn *c, TsString *sql) {
  if (!c->open) fail("the postgres connection is closed");
  // Pool-wide, because a plan carries one name onto every connection it runs
  // on and two connections' own counters would collide there. A connection
  // whose pool has already gone names its own under a prefix no pool uses.
  char name[24];
  if (c->pool) snprintf(name, sizeof name, "s%d", ++c->pool->named);
  else snprintf(name, sizeof name, "x%d", ++c->named);

  size_t at = begin(c, 'P');
  wstr(c, name);
  wstr(c, ts_str_flatten(sql));
  w16(c, 0);
  end(c, at);
  at = begin(c, 'D');
  wbyte(c, 'S');
  wstr(c, name);
  end(c, at);
  at = begin(c, 'S');
  end(c, at);
  flush(c);

  // Read into the stack first and allocate afterwards, because a statement
  // that will not parse answers an `ErrorResponse` here and `next_useful`
  // throws on it. A `TsPgStatement` built before that point is 1,432 bytes
  // nothing can reach, which is what `just sanitize` said about every query
  // that named a column the table has not got.
  int32_t nparams = 0, ncols = 0;
  int32_t ptype[PG_MAX_PARAMS], ctype[PG_MAX_PARAMS];
  int16_t cformat[PG_MAX_PARAMS];
  char *cname[PG_MAX_PARAMS];
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  while (next_useful(c, &tag, &body, &len)) {
    if (tag == 'Z') break;
    if (tag == 't') {                               // ParameterDescription
      nparams = get16(body);
      if (nparams > PG_MAX_PARAMS) fail("more parameters than this binds");
      for (int i = 0; i < nparams; i++) ptype[i] = (int32_t)get32(body + 2 + 4 * i);
    } else if (tag == 'T') {                        // RowDescription
      ncols = get16(body);
      // Checked before anything is copied, so the throw leaks nothing.
      if (ncols > PG_MAX_PARAMS) fail("more result columns than this reads");
      const unsigned char *at2 = body + 2;
      for (int i = 0; i < ncols; i++) {
        size_t n = strlen((const char *)at2);
        char *held = malloc(n + 1);
        if (!held) {
          for (int k = 0; k < i; k++) free(cname[k]);
          fail("out of memory describing a statement");
        }
        memcpy(held, at2, n + 1);
        cname[i] = held;
        at2 += n + 1;
        int32_t oid = (int32_t)get32(at2 + 6);
        ctype[i] = oid;
        // Binary for the fixed-width types this decodes and text for the rest,
        // which is a choice the Bind message makes per column: a `numeric` and
        // a `timestamptz` arrive as the digits postgres would have printed and
        // an `int4` as four bytes.
        cformat[i] = (int16_t)(oid == OID_BOOL || oid == OID_INT2 || oid == OID_INT4
                                       || oid == OID_INT8 || oid == OID_FLOAT4
                                       || oid == OID_FLOAT8 || oid == OID_OID
                                   ? 1
                                   : 0);
        at2 += 18;
      }
    }
  }

  // From here nothing throws, so what is allocated is reachable.
  TsPgStatement *s = ts_alloc((int64_t)sizeof *s);
  s->kind = TS_OBJ_PG_STMT;
  s->rc = 1;
  s->c = c;
  memcpy(s->name, name, sizeof s->name);
  s->nparams = nparams;
  s->ncols = ncols;
  if (nparams) {
    s->ptype = ts_alloc((int64_t)sizeof(int32_t) * nparams);
    memcpy(s->ptype, ptype, sizeof(int32_t) * (size_t)nparams);
  }
  if (ncols) {
    s->ctype = ts_alloc((int64_t)sizeof(int32_t) * ncols);
    s->cformat = ts_alloc((int64_t)sizeof(int16_t) * ncols);
    s->cname = ts_alloc((int64_t)sizeof(char *) * ncols);
    memcpy(s->ctype, ctype, sizeof(int32_t) * (size_t)ncols);
    memcpy(s->cformat, cformat, sizeof(int16_t) * (size_t)ncols);
    for (int i = 0; i < ncols; i++) {
      size_t n = strlen(cname[i]) + 1;
      char *held = ts_alloc((int64_t)n);
      memcpy(held, cname[i], n);
      s->cname[i] = held;
      free(cname[i]);
    }
  }
  return s;
}

// `pool.prepare(sql)`: a plan, prepared on a borrowed connection.
//
// What comes back may run on any of the pool's connections and is on none of
// them between queries, which is what stops a `prepare` from taking a socket
// out of a pool of one for the rest of the program.
void *ts_pg_prepare(void *pv, TsString *sql) {
  TsPgPool *p = pv;
  TsPgConn *c = acquire(p);
  c->lent = 1;
  TsPgStatement *s = prepare_on(c, sql);
  s->pool = p;
  ts_pg_pool_dup(p);
  s->text = sql;
  ts_str_dup(sql);
  s->parsed = 1ull << c->slot;
  s->c = NULL;
  end_conversation(c);
  return s;
}

// `conn.prepare(sql)`: a statement of one connection's own, which is what a
// reserved connection and a transaction body answer. It does not roam, so it
// needs neither the text nor the `parsed` word.
void *ts_pg_conn_prepare(void *pv, TsString *sql) {
  TsPgConn *c = pv;
  TsPgStatement *s = prepare_on(c, sql);
  ts_pg_dup(c);
  return s;
}

// The statement this text prepared on this connection, prepared once.
//
// Keyed on the interned literal's address rather than its bytes: a tagged
// template's text is a constant the compiler wrote out, so one query is one
// pointer for the life of the program. A text that arrives under a second
// address is prepared a second time, which is a statement more and never a
// wrong answer.
//
// The cache is the connection's rather than the pool's, and that is what makes
// a query concurrent: two coroutines running the same template hold two
// connections, so they find two statements and neither walks the other's rows.
// A pool-wide cache would have handed both the same cursor.
void *ts_pg_prepare_cached(void *pv, TsString *sql) {
  TsPgConn *c = pv;
  for (int i = 0; i < c->cache_n; i++) {
    if (c->cache_key[i] == sql) {
      c->cur = c->cache[i];
      return c->cache[i];
    }
  }
  TsPgStatement *s = prepare_on(c, sql);
  s->cached = 1;
  if (c->cache_n == c->cache_cap) {
    int32_t want = c->cache_cap ? c->cache_cap * 2 : 8;
    TsPgStatement **st = realloc(c->cache, (size_t)want * sizeof *st);
    const TsString **key = realloc(c->cache_key, (size_t)want * sizeof *key);
    if (!st || !key) fail("out of memory caching a postgres statement");
    c->cache = st;
    c->cache_key = key;
    c->cache_cap = want;
  }
  c->cache[c->cache_n] = s;
  c->cache_key[c->cache_n] = sql;
  c->cache_n++;
  // Counted by nobody, because a cached statement's lifetime is the
  // connection's rather than the expression's: `dup` and `drop` both answer a
  // persistent count by doing nothing, so the reference the emitted code takes
  // and gives back costs a load and a compare and can be forgotten on the way
  // out of a query that threw. `stmt_free` is what the connection frees them
  // with, a `drop` of one being a no-op by construction.
  s->rc = TS_RC_PERSISTENT;
  c->cur = s;
  return s;
}

// The same, for a query written on the pool rather than on a connection the
// program is holding: one connection out of the pool, and the statement that
// connection's cache answers for this text. The connection goes back at the
// `ReadyForQuery` that ends the conversation, which is what `lent` says.
void *ts_pg_query(void *pv, TsString *sql) {
  TsPgConn *c = acquire(pv);
  c->lent = 1;
  return ts_pg_prepare_cached(c, sql);
}

// `Close` of the named statement on one connection.
static void close_on(TsPgStatement *s, TsPgConn *c) {
  if (!c->open) return;
  if (s->running && s->c == c) {
    drain(c);
    s->running = 0;
  }
  size_t at = begin(c, 'C');
  wbyte(c, 'S');
  wstr(c, s->name);
  end(c, at);
  at = begin(c, 'S');
  end(c, at);
  flush(c);
  drain(c);
}

// A statement given back to the server.
//
// A plan carries one name and was parsed under it on every connection it has
// run on, so it is closed on each of them. One that is mid-conversation is
// left alone: the session's own end is what frees it, and interrupting a walk
// to save a name is a worse trade than keeping it.
void ts_pg_stmt_close(void *p) {
  TsPgStatement *s = p;
  if (!s->pool) {
    if (s->c) close_on(s, s->c);
    return;
  }
  TsPgPool *pool = s->pool;
  for (int i = 0; i < pool->n; i++) {
    if (!(s->parsed & (1ull << i))) continue;
    if (pool->busy & (1ull << i)) continue;
    close_on(s, pool->conn[i]);
    s->parsed &= ~(1ull << i);
  }
}

// ------------------------------------------------------------------- binding

static void pgrow(TsPgStatement *s, size_t n) {
  if (s->plen + n <= s->pcap) return;
  size_t want = s->pcap ? s->pcap : 256;
  while (want < s->plen + n) want *= 2;
  unsigned char *p = realloc(s->pbuf, want);
  if (!p) fail("out of memory binding a postgres parameter");
  s->pbuf = p;
  s->pcap = want;
}

static void slot(TsPgStatement *s, const void *bytes, int32_t n) {
  if (s->pcount >= PG_MAX_PARAMS) fail("more parameters than this binds");
  s->poff[s->pcount] = (int32_t)s->plen;
  s->psize[s->pcount] = n;
  s->pcount++;
  if (n <= 0) return;
  pgrow(s, (size_t)n);
  memcpy(s->pbuf + s->plen, bytes, (size_t)n);
  s->plen += (size_t)n;
}

void ts_pg_bind_reset(void *p) {
  TsPgStatement *s = p;
  s->pcount = 0;
  s->plen = 0;
}

void ts_pg_bind_null(void *p) { slot(p, NULL, -1); }

void ts_pg_bind_int(void *p, double v) {
  char digits[32];
  int64_t n = tsi_int_to_buf((int64_t)v, digits);
  slot(p, digits, (int32_t)n);
}

void ts_pg_bind_double(void *p, double v) {
  char digits[40];
  int64_t n = tsi_num_to_buf(v, digits);
  slot(p, digits, (int32_t)n);
}

void ts_pg_bind_text(void *p, TsString *v) {
  slot(p, ts_str_flatten(v), (int32_t)ts_str_bytes(v));
}

void ts_pg_bind_bool(void *p, int32_t v) { slot(p, v ? "t" : "f", 1); }

// An array as one parameter, in postgres's own text form: `{1,2,3}` and
// `{"a","b"}`. What that buys over the expansion bun writes is one statement:
// `id = ANY($1)` has one plan whatever the array holds, where `id IN ($1, $2,
// $3)` is a different statement for every length and a prepared one for none.
void ts_pg_bind_nums(void *p, TsArray *v, int32_t ints) {
  TsPgStatement *s = p;
  if (s->pcount >= PG_MAX_PARAMS) fail("more parameters than this binds");
  // Twenty-four characters holds any double this prints and any integer.
  pgrow(s, (size_t)v->len * 26 + 3);
  char *out = (char *)s->pbuf + s->plen;
  int64_t w = 0;
  out[w++] = '{';
  for (int64_t i = 0; i < v->len; i++) {
    if (i) out[w++] = ',';
    double x = ints ? (double)((const int64_t *)(const void *)v->data)[i]
                    : ((const double *)(const void *)v->data)[i];
    w += tsi_num_to_buf(x, out + w);
  }
  out[w++] = '}';
  s->poff[s->pcount] = (int32_t)s->plen;
  s->psize[s->pcount] = (int32_t)w;
  s->pcount++;
  s->plen += (size_t)w;
}

void ts_pg_bind_texts(void *p, TsArray *v, int32_t ints) {
  TsPgStatement *s = p;
  (void)ints;
  if (s->pcount >= PG_MAX_PARAMS) fail("more parameters than this binds");
  TsString **items = (TsString **)(void *)v->data;
  size_t want = 3;
  for (int64_t i = 0; i < v->len; i++) want += (size_t)ts_str_bytes(items[i]) * 2 + 4;
  pgrow(s, want);
  char *out = (char *)s->pbuf + s->plen;
  int64_t w = 0;
  out[w++] = '{';
  for (int64_t i = 0; i < v->len; i++) {
    if (i) out[w++] = ',';
    // Quoted always, because an element that is empty, holds a comma or a
    // brace, or spells `NULL` is a different value unquoted.
    out[w++] = '"';
    const char *t = ts_str_flatten(items[i]);
    int64_t n = ts_str_bytes(items[i]);
    for (int64_t k = 0; k < n; k++) {
      if (t[k] == '"' || t[k] == '\\') out[w++] = '\\';
      out[w++] = t[k];
    }
    out[w++] = '"';
  }
  out[w++] = '}';
  s->poff[s->pcount] = (int32_t)s->plen;
  s->psize[s->pcount] = (int32_t)w;
  s->pcount++;
  s->plen += (size_t)w;
}

void ts_pg_bind_bytes(void *p, TsArray *v) {
  // `bytea`'s hex input, which is what postgres reads for a text-format
  // parameter of that type and is two characters a byte.
  static const char hex[] = "0123456789abcdef";
  TsPgStatement *s = p;
  if (s->pcount >= PG_MAX_PARAMS) fail("more parameters than this binds");
  int64_t n = v->len;
  pgrow(s, (size_t)(n * 2 + 2));
  char *out = (char *)s->pbuf + s->plen;
  out[0] = '\\';
  out[1] = 'x';
  const unsigned char *in = (const unsigned char *)v->data;
  for (int64_t i = 0; i < n; i++) {
    out[2 + i * 2] = hex[in[i] >> 4];
    out[3 + i * 2] = hex[in[i] & 15];
  }
  s->poff[s->pcount] = (int32_t)s->plen;
  s->psize[s->pcount] = (int32_t)(n * 2 + 2);
  s->pcount++;
  s->plen += (size_t)(n * 2 + 2);
}

// ------------------------------------------------------------------ executing

// Bind and Execute into the write buffer, with no Sync and no flush.
//
// Every parameter goes over as text, which is what postgres reads for any type
// without the client having to know the type: the server casts from the
// parameter's own declared type, which `Describe` already told us and which a
// binary parameter would have to match exactly.
static void write_bind_execute(TsPgStatement *s) {
  TsPgConn *c = s->c;
  if (s->pcount != s->nparams) {
    failf("the statement takes %d parameters and %d were bound", s->nparams, s->pcount);
  }
  // A plan the pool handed a connection it has not been parsed on yet. The
  // `Parse` goes in this same flush, ahead of the `Bind` that needs it, so
  // what it costs is its own bytes and never a round trip; the types came back
  // from the `Describe` the first connection answered and are the same on all
  // of them.
  if (s->pool && !(s->parsed & (1ull << c->slot))) {
    size_t p = begin(c, 'P');
    wstr(c, s->name);
    wstr(c, ts_str_flatten(s->text));
    w16(c, 0);
    end(c, p);
    s->parsed |= 1ull << c->slot;
    c->parsed_now = 1;
  }
  size_t at = begin(c, 'B');
  wbyte(c, 0);
  wstr(c, s->name);
  w16(c, 0);                                        // every parameter is text
  w16(c, (uint16_t)s->pcount);
  for (int i = 0; i < s->pcount; i++) {
    w32(c, (uint32_t)s->psize[i]);
    if (s->psize[i] > 0) wbytes(c, s->pbuf + s->poff[i], (size_t)s->psize[i]);
  }
  w16(c, (uint16_t)s->ncols);
  for (int i = 0; i < s->ncols; i++) w16(c, (uint16_t)s->cformat[i]);
  end(c, at);
  at = begin(c, 'E');
  wbyte(c, 0);
  w32(c, 0);
  end(c, at);
}

// One statement, sent and waited for. This is the 13.10 microseconds a row
// that `ts_pg_pipeline_*` exists to remove: at 18.3 microseconds a round trip
// it is the round trip and almost nothing else.
// The connection this statement's next conversation runs on.
//
// A plan borrows one and gives it back at the end; a connection's own
// statement already has one and this does nothing. A plan that is already
// walking a result is refused by name: the cells of the row it is on are the
// statement's own, so a second query through the same statement would read
// them out from under the first.
static TsPgConn *conn_for(TsPgStatement *s) {
  if (!s->pool) return s->c;
  if (s->c)
    fail("this statement already has a query in flight; a second one at the same time "
         "needs a second statement, or a query written on the connection itself");
  s->c = acquire(s->pool);
  s->c->lent = 1;
  return s->c;
}

void ts_pg_execute(void *p) {
  TsPgStatement *s = p;
  if (!s->pool && !s->c->open) fail("the postgres connection is closed");
  TsPgConn *c = conn_for(s);
  c->cur = s;
  if (s->running) {
    drain(c);
    s->running = 0;
  }
  write_bind_execute(s);
  size_t at = begin(c, 'S');
  end(c, at);
  flush(c);
  s->running = 1;
  s->have_row = 0;
  s->affected = 0;
}

// One or more statements through the simple query protocol.
//
// `Q` rather than `Parse`/`Bind`/`Execute`, which is what `exec` wants: the
// text may hold several statements, none of them takes a parameter, and there
// is no plan worth keeping. `BEGIN`, `COMMIT` and `ROLLBACK` are the same
// shape and are what `begin` sends.
static void pg_simple_cstr(TsPgConn *c, const char *sql) {
  if (!c->open) fail("the postgres connection is closed");
  size_t at = begin(c, 'Q');
  wstr(c, sql);
  end(c, at);
  flush(c);
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  while (next_useful(c, &tag, &body, &len))
    if (tag == 'Z') {
      end_conversation(c);
      return;
    }
  fail("postgres closed the connection");
}

void ts_pg_simple(void *pv, TsString *sql) {
  pg_simple_cstr(pv, ts_str_flatten(sql));
}

// `conn.begin(cb)`: starts a `BEGIN` transaction on an idle reserved
// connection (returning 0), or a named `SAVEPOINT` when the connection is
// already inside a transaction block (returning its positive savepoint id).
int64_t ts_pg_conn_begin(void *pv) {
  TsPgConn *c = pv;
  if (!c->open) fail("the postgres connection is closed");
  if (c->tx_status == 'T') {
    int64_t sp = ++c->savepoint_seq;
    char sql[48];
    snprintf(sql, sizeof sql, "SAVEPOINT ferrits_sp_%lld", (long long)sp);
    pg_simple_cstr(c, sql);
    return sp;
  }
  pg_simple_cstr(c, "BEGIN");
  return 0;
}

void ts_pg_conn_commit(void *pv, int64_t sp) {
  TsPgConn *c = pv;
  if (sp > 0) {
    char sql[64];
    snprintf(sql, sizeof sql, "RELEASE SAVEPOINT ferrits_sp_%lld", (long long)sp);
    pg_simple_cstr(c, sql);
  } else {
    pg_simple_cstr(c, "COMMIT");
  }
}

void ts_pg_conn_rollback(void *pv, int64_t sp) {
  TsPgConn *c = pv;
  if (!c->open) return;
  if (sp > 0) {
    char sql[128];
    snprintf(
      sql,
      sizeof sql,
      "ROLLBACK TO SAVEPOINT ferrits_sp_%lld; RELEASE SAVEPOINT ferrits_sp_%lld",
      (long long)sp,
      (long long)sp
    );
    pg_simple_cstr(c, sql);
  } else {
    pg_simple_cstr(c, "ROLLBACK");
  }
}

// `pool.exec(sql)`: the same, on a connection borrowed for it.
void ts_pg_pool_simple(void *pv, TsString *sql) {
  TsPgConn *c = acquire(pv);
  c->lent = 1;
  ts_pg_simple(c, sql);
}

// --------------------------------------------------------------- off the loop

// The socket, on a pool thread, with nothing allocated and nothing thrown.
//
// What a query costs is the round trip, and a round trip is the loop standing
// still. `tsi_loop_submit` is how this runtime already takes blocking C off it,
// `runtime/dns.c` being the shape; what is different here is that a pool thread
// may not build a row, because the allocator and the counts belong to the loop
// thread. So the split is the bytes on the pool and the decode on the loop:
// this reads the whole answer into the buffer and every `ts_pg_step` after it
// walks bytes that are already there.
typedef struct {
  TsWork w;
  TsPgConn *c;
  TsPromise *promise;
  const char *err;
} PgWork;

// Whether a whole `ReadyForQuery` has arrived, which is where an answer ends.
// Framing only: nothing here reads what a message says.
static int answer_complete(TsPgConn *c) {
  size_t at = c->scan;
  while (c->rhave - at >= 5) {
    uint32_t l = get32(c->rbuf + at + 1);
    if (l < 4 || c->rhave - at < (size_t)l + 1) break;
    unsigned char tag = c->rbuf[at];
    at += (size_t)l + 1;
    c->scan = at;
    if (tag == 'Z') return 1;
  }
  c->scan = at;
  return 0;
}

static void pg_run(TsWork *w) {
  PgWork *p = (PgWork *)w;
  TsPgConn *c = p->c;
  size_t at = 0;
  while (at < c->wlen) {
    ssize_t n = conn_write(c, c->wbuf + at, c->wlen - at);
    if (n < 0) {
      if (!c->tls && errno == EINTR) continue;
      p->err = "the connection to postgres could not be written to";
      return;
    }
    at += (size_t)n;
  }
  c->wlen = 0;
  while (!answer_complete(c)) {
    // Room for what is still coming. The read cursor does not move here, so
    // nothing already buffered is dropped and `scan` stays where it points.
    if (c->rhave == c->rcap) {
      unsigned char *bigger = realloc(c->rbuf, c->rcap * 2);
      if (!bigger) {
        p->err = "out of memory reading from postgres";
        return;
      }
      c->rbuf = bigger;
      c->rcap *= 2;
    }
    ssize_t n = conn_read(c, c->rbuf + c->rhave, c->rcap - c->rhave);
    if (n <= 0) {
      if (n < 0 && !c->tls && errno == EINTR) continue;
      p->err = "postgres closed the connection";
      return;
    }
    c->rhave += (size_t)n;
  }
}

static void pg_done(TsWork *w) {
  PgWork *p = (PgWork *)w;
  p->c->busy = 0;
  if (p->err) {
    // The walk that will not happen, so the borrowed connection goes back
    // here instead: what the awaiting body gets is a throw, and `ts_pg_step`
    // is never reached to end the conversation the ordinary way.
    if (p->c->cur) {
      p->c->cur->running = 0;
      p->c->cur->have_row = 0;
    }
    end_conversation(p->c);
    tsi_promise_settle_error(p->promise, p->err);
  } else {
    tsi_promise_settle_void(p->promise);
  }
  ts_promise_drop(p->promise);
  ts_pg_drop(p->c);
  free(p);
}

// `Bind`, `Execute` and `Sync` written here and sent from the pool, with the
// answer read there too. What comes back is a promise of nothing: the rows are
// built by the emitted code afterwards, out of the buffer this filled.
TsPromise *ts_pg_execute_async(void *pv) {
  TsPgStatement *s = pv;
  // A plan borrows here rather than at the bind, so the wait an `async` body
  // does for a free connection is the last thing before the write. `conn_for`
  // throws where the pool is exhausted, which the emitted wait makes
  // unreachable: nothing suspends between its last test and this call.
  TsPgConn *c = conn_for(s);
  c->cur = s;
  TsPromise *out = tsi_promise_for_void();
  if (!c->open) {
    end_conversation(c);
    tsi_promise_settle_error(out, "the postgres connection is closed");
    return out;
  }
  if (c->busy) {
    // The same connection twice over, which only a program holding one from
    // `reserve` or `begin` can write: a query on the pool takes a free
    // connection or waits for one.
    tsi_promise_settle_error(
        out, "this connection already has a query in flight; a query written on the pool "
             "takes a free connection instead, and `max` is how many there are");
    return out;
  }
  if (s->running) {
    drain(c);
    s->running = 0;
  }
  write_bind_execute(s);
  size_t at = begin(c, 'S');
  end(c, at);

  PgWork *p = calloc(1, sizeof *p);
  if (!p) {
    end_conversation(c);
    tsi_promise_settle_error(out, "out of memory starting a query");
    return out;
  }
  p->c = c;
  p->promise = out;
  p->w.run = pg_run;
  p->w.done = pg_done;
  ts_promise_dup(out);
  ts_pg_dup(c);
  // Compacted before the read starts, so `scan` and the read cursor are the
  // same offset and the pool thread never moves what the loop is reading.
  if (c->rat > 0) {
    memmove(c->rbuf, c->rbuf + c->rat, c->rhave - c->rat);
    c->rhave -= c->rat;
    c->rat = 0;
  }
  c->scan = c->rhave;
  s->running = 1;
  s->have_row = 0;
  s->affected = 0;
  c->busy = 1;
  if (!tsi_loop_submit(&p->w)) {
    c->busy = 0;
    s->running = 0;
    ts_promise_drop(out);
    ts_pg_drop(c);
    free(p);
    end_conversation(c);
    tsi_promise_settle_error(out, "could not start a query");
  }
  return out;
}

// ---------------------------------------------------------------------- COPY

// `COPY t (a, b) FROM STDIN`, which is the fastest way rows go into postgres.
//
// Neither a `Bind` nor a plan: the server reads a stream of rows and puts them
// straight into the table's pages, so there is no per-row round trip and no
// per-row parse. What it cannot do is take parameters, which is why the
// statement is a constant the lowering wrote out of a table name and a column
// list the program wrote out.
//
// The text format rather than the binary one. Binary would save the digits and
// cost a table of every type postgres has, which is the same trade the result
// format made in the other direction and lands the other way here: what is
// being written is what postgres would have printed anyway.
void ts_pg_copy_begin(void *pv, TsString *sql) {
  TsPgConn *c = pv;
  if (!c->open) fail("the postgres connection is closed");
  size_t at = begin(c, 'Q');
  wstr(c, ts_str_flatten(sql));
  end(c, at);
  flush(c);
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  for (;;) {
    if (!next_useful(c, &tag, &body, &len)) fail("postgres closed the connection starting a COPY");
    if (tag == 'G') break;                          // CopyInResponse
    if (tag == 'Z') fail("postgres did not start a COPY for that statement");
  }
  // A `CopyData` message under construction: its tag and the four bytes its
  // length goes in, filled when the buffer is handed over.
  c->copy_at = begin(c, 'd');
  c->copy_first = 1;
}

// `pool.copy(...)`: a connection borrowed for the load, and handed back so the
// rows can be written to it.
//
// It is counted on the way out, because what the emitted code holds between
// here and `ts_pg_copy_end` is a `SQLConnection` like any other and its own
// drop is what gives that count back. The *pool's* claim on it is `lent`, and
// that is settled at the `ReadyForQuery` the load ends on.
void *ts_pg_pool_copy_begin(void *pv, TsString *sql) {
  TsPgConn *c = acquire(pv);
  c->lent = 1;
  ts_pg_dup(c);
  ts_pg_copy_begin(c, sql);
  return c;
}

static void copy_flush(TsPgConn *c) {
  end(c, c->copy_at);
  flush(c);
  c->copy_at = begin(c, 'd');
}

// One field of the row being written, tab separated, with the four characters
// the text format reserves escaped and `\N` for what is not there.
static void copy_sep(TsPgConn *c) {
  if (!c->copy_first) wbyte(c, '\t');
  c->copy_first = 0;
}

void ts_pg_copy_null(void *pv) {
  TsPgConn *c = pv;
  copy_sep(c);
  wbytes(c, "\\N", 2);
}

void ts_pg_copy_num(void *pv, double v) {
  TsPgConn *c = pv;
  copy_sep(c);
  char digits[40];
  int64_t n = tsi_num_to_buf(v, digits);
  wbytes(c, digits, (size_t)n);
}

void ts_pg_copy_bool(void *pv, int32_t v) {
  TsPgConn *c = pv;
  copy_sep(c);
  wbytes(c, v ? "t" : "f", 1);
}

void ts_pg_copy_text(void *pv, TsString *v) {
  TsPgConn *c = pv;
  copy_sep(c);
  const char *t = ts_str_flatten(v);
  int64_t n = ts_str_bytes(v);
  for (int64_t i = 0; i < n; i++) {
    switch (t[i]) {
      case '\\': wbytes(c, "\\\\", 2); break;
      case '\n': wbytes(c, "\\n", 2); break;
      case '\r': wbytes(c, "\\r", 2); break;
      case '\t': wbytes(c, "\\t", 2); break;
      default: wbyte(c, (unsigned char)t[i]);
    }
  }
}

void ts_pg_copy_endrow(void *pv) {
  TsPgConn *c = pv;
  wbyte(c, '\n');
  c->copy_first = 1;
  // A message per batch of rows rather than per row, and the size is what a
  // socket write wants rather than what a row is.
  if (c->wlen - c->copy_at > (1 << 16)) copy_flush(c);
}

double ts_pg_copy_end(void *pv) {
  TsPgConn *c = pv;
  end(c, c->copy_at);
  size_t at = begin(c, 'c');                        // CopyDone
  end(c, at);
  flush(c);
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  double rows = 0;
  for (;;) {
    if (!next_useful(c, &tag, &body, &len)) fail("postgres closed the connection during a COPY");
    if (tag == 'C') {
      const char *t = (const char *)body;
      const char *sp = strrchr(t, ' ');
      rows = sp ? atof(sp + 1) : 0;
      continue;
    }
    if (tag == 'Z') {
      end_conversation(c);
      return rows;
    }
  }
}

// ----------------------------------------------------------------- pipelining

// How many statements go out before their answers are read.
//
// The bound exists because neither side may block on the other: with nothing
// read, the server's socket send buffer fills, then ours, and both stop. What
// decides the number is how much the server wants to send back for one batch,
// which for a statement answering no rows is a `BindComplete` and a
// `CommandComplete`, about 25 bytes. 256 of those is 6 KB, and a statement
// with a `RETURNING` row of a hundred bytes is 27 KB, both inside the smallest
// socket buffer a Linux kernel autotunes to.
//
// It costs almost nothing to be this careful. A `Sync` every thousand
// statements is a hundred of them over a hundred thousand rows, which is 0.02
// microseconds a row against the 18 the pipeline saves.
enum { PG_PIPELINE_ROWLESS = 1024, PG_PIPELINE_ROWS = 256, PG_PIPELINE_BYTES = 1 << 16 };

// How many of them this statement may have out at once, which is a question
// about what it answers. A statement with no result columns sends back a
// `BindComplete` and a `CommandComplete`, about 25 bytes, so a thousand of
// them is 25 KB; one with a `RETURNING` row of a hundred bytes is four times
// that a statement, so it gets a quarter as many.
static int batch_of(const TsPgStatement *s) {
  return s->ncols == 0 ? PG_PIPELINE_ROWLESS : PG_PIPELINE_ROWS;
}

// Everything queued so far, answered and counted.
static void sync_batch(TsPgStatement *s) {
  TsPgConn *c = s->c;
  size_t at = begin(c, 'S');
  end(c, at);
  flush(c);
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  for (;;) {
    if (!next_useful(c, &tag, &body, &len)) fail("postgres closed the connection mid-pipeline");
    if (tag == 'C') {
      const char *t = (const char *)body;
      const char *sp = strrchr(t, ' ');
      s->affected += sp ? atof(sp + 1) : 0;
      continue;
    }
    if (tag == 'Z') break;
  }
  s->queued = 0;
}

void ts_pg_pipeline_begin(void *p) {
  TsPgStatement *s = p;
  if (!s->pool && !s->c->open) fail("the postgres connection is closed");
  TsPgConn *c = conn_for(s);
  c->cur = s;
  if (!c->open) fail("the postgres connection is closed");
  if (s->running) {
    drain(c);
    s->running = 0;
  }
  s->queued = 0;
  s->affected = 0;
}

// One statement into the batch. Its answer is not read here, which is the
// whole of what this buys.
void ts_pg_queue(void *p) {
  TsPgStatement *s = p;
  write_bind_execute(s);
  s->queued++;
  if (s->queued >= batch_of(s) || s->c->wlen >= PG_PIPELINE_BYTES) sync_batch(s);
}

double ts_pg_pipeline_end(void *p) {
  TsPgStatement *s = p;
  if (s->queued) sync_batch(s);
  double n = s->affected;
  // The batch is the conversation, however many `Sync`es it took to answer.
  end_conversation(s->c);
  return n;
}

// One row into the cell table, or nothing where the walk is over.
int32_t ts_pg_step(void *p) {
  TsPgStatement *s = p;
  TsPgConn *c = s->c;
  if (!s->running) return 0;
  unsigned char tag;
  const unsigned char *body;
  uint32_t len;
  for (;;) {
    if (!next_useful(c, &tag, &body, &len)) fail("postgres closed the connection mid-result");
    if (tag == 'D') {
      int n = get16(body);
      if (n > PG_MAX_PARAMS) fail("more result columns than this reads");
      const unsigned char *at = body + 2;
      for (int i = 0; i < n; i++) {
        int32_t l = (int32_t)get32(at);
        at += 4;
        s->celllen[i] = l;
        s->cell[i] = l < 0 ? NULL : at;
        if (l > 0) at += l;
      }
      s->have_row = 1;
      return 1;
    }
    if (tag == 'C') {                               // CommandComplete
      // `INSERT 0 3`, `UPDATE 3`, `DELETE 3`, `SELECT 3`: the count is the
      // last word and is what `changes` answers.
      const char *t = (const char *)body;
      const char *sp = strrchr(t, ' ');
      s->affected = sp ? atof(sp + 1) : 0;
      continue;
    }
    if (tag == 'Z') {
      s->running = 0;
      s->have_row = 0;
      // Where a conversation ends, and so where a borrowed connection goes
      // back. Every walk this compiler emits runs to here: `all` and a
      // template loop until this answers nothing, `run` the same, and `get`
      // drains the rest after its one row for exactly this reason.
      end_conversation(c);
      return 0;
    }
  }
}

double ts_pg_affected(void *p) {
  TsPgStatement *s = p;
  return s->affected;
}

double ts_pg_column_count(void *p) {
  TsPgStatement *s = p;
  return s->ncols;
}

TsString *ts_pg_column_name(void *p, double i) {
  TsPgStatement *s = p;
  int at = (int)i;
  if (at < 0 || at >= s->ncols) return ts_str_new_lit("");
  return ts_str_new_lit(s->cname[at]);
}

// The prediction held against the server's own, once per statement rather than
// once per row. Every read after it is positional, so a column list this
// compiler read wrongly would answer one column's value under another's name.
//
// The types are held too, and that is what makes a narrowed column sound. What
// the compiler read is the program's own `CREATE TABLE`, which is a claim
// about a database it did not make; if the table in front of the program has
// drifted, a `float8` read out of a `text` column is bytes read as a double
// and no error at all. Held here, it is a refusal naming the column. A zero
// asks nothing, which is every column this could not narrow.
//
// Once per statement rather than once per query. A template's statement is
// prepared once for the whole program and used forever after, so the emitted
// pin runs on every query and is a load and a compare after the first.
void ts_pg_pin_columns(void *p, TsArray *names, TsArray *kinds) {
  TsPgStatement *s = p;
  if (s->pinned) return;
  s->pinned = 1;
  if ((int64_t)s->ncols != names->len)
    fail("the statement answers a different number of columns than its text said");
  TsString **want = (TsString **)(void *)names->data;
  for (int i = 0; i < s->ncols; i++) {
    if (strcmp(s->cname[i], ts_str_flatten(want[i])) != 0)
      fail("the statement names a column its text did not");
  }
  if (kinds->len != names->len) return;
  const double *tag = (const double *)(const void *)kinds->data;
  for (int i = 0; i < s->ncols; i++) {
    int wanted = (int)tag[i];
    if (!wanted) continue;
    // A `Date`, which is the one prediction that changes what goes on the
    // wire: the column is asked for binary from here on, because the text a
    // timestamp arrives as is whatever `DateStyle` says and the binary form is
    // a count of microseconds. The format is a `Bind` field, and the first
    // `Bind` has not happened yet.
    if (wanted == 5) {
      if (s->ctype[i] != OID_TIMESTAMPTZ && s->ctype[i] != OID_TIMESTAMP
          && s->ctype[i] != OID_DATE)
        failf("the schema this was compiled against says `%s` is a timestamp and postgres "
              "says it is not: the table in front of this program is not the one its "
              "`CREATE TABLE` describes",
              s->cname[i]);
      s->cformat[i] = 1;
      continue;
    }
    if (wanted != ts_pg_col_type(s, i))
      failf("the schema this was compiled against says `%s` holds something postgres does "
            "not: the table in front of this program is not the one its `CREATE TABLE` "
            "describes",
            s->cname[i]);
  }
}

// ------------------------------------------------------------------ decoding

static const unsigned char *field(TsPgStatement *s, int i, int32_t *len) {
  if (!s->have_row || i < 0 || i >= s->ncols) fail("there is no row to read a column from");
  *len = s->celllen[i];
  return s->cell[i];
}

int32_t ts_pg_col_is_null(void *p, double i) {
  int32_t len;
  return field(p, (int)i, &len) == NULL;
}

// The four fixed-width shapes, straight out of the socket buffer. A column
// whose type is not one of them arrived as text and is parsed from the digits,
// which is what postgres would have printed.
double ts_pg_col_num(void *p, double i) {
  TsPgStatement *s = p;
  int at = (int)i;
  int32_t len;
  const unsigned char *f = field(s, at, &len);
  if (!f) return 0;
  switch (s->ctype[at]) {
    case OID_INT2:
      return (double)(int16_t)get16(f);
    case OID_INT4:
    case OID_OID:
      return (double)(int32_t)get32(f);
    case OID_INT8: {
      int64_t v = ((int64_t)get32(f) << 32) | get32(f + 4);
      if (v > 9007199254740992LL || v < -9007199254740992LL) {
        char msg[128];
        char digits[24];
        int64_t n = tsi_int_to_buf(v, digits);
        digits[n] = 0;
        snprintf(msg, sizeof msg,
                 "Value is too large to be represented as a JavaScript number: %s", digits);
        tsi_throw_named("RangeError", msg);
      }

      return (double)v;
    }
    case OID_FLOAT4: {
      uint32_t bits = get32(f);
      float x;
      memcpy(&x, &bits, 4);
      return (double)x;
    }
    case OID_FLOAT8: {
      uint64_t bits = ((uint64_t)get32(f) << 32) | get32(f + 4);
      double x;
      memcpy(&x, &bits, 8);
      return x;
    }
    default: {
      char buf[64];
      int n = len < (int32_t)sizeof buf - 1 ? len : (int32_t)sizeof buf - 1;
      memcpy(buf, f, (size_t)n);
      buf[n] = 0;
      return atof(buf);
    }
  }
}

// A timestamp as JavaScript counts one: milliseconds since 1970.
//
// Binary, which the pin asked for, so there is no text to parse and no
// `DateStyle` to depend on. `timestamptz` is an instant and needs nothing said
// about it; `timestamp` and `date` carry no zone at all, and reading them as
// UTC is the only answer a `Date` can hold, which is what every client does
// and is worth knowing rather than guessing at.
//
// Postgres spells an infinite timestamp as the extreme of the integer, and
// JavaScript has no infinite `Date`: what that answers is an invalid one,
// which is what `new Date(NaN)` is.
double ts_pg_col_date(void *p, double i) {
  TsPgStatement *s = p;
  int at = (int)i;
  int32_t len;
  const unsigned char *f = field(s, at, &len);
  if (!f || s->cformat[at] != 1) return (double)NAN;
  if (s->ctype[at] == OID_DATE) {
    if (len != 4) return (double)NAN;
    int32_t days = (int32_t)get32(f);
    if (days == INT32_MAX || days == INT32_MIN) return (double)NAN;
    return (double)days * 86400000.0 + PG_EPOCH_MS;
  }
  if (len != 8) return (double)NAN;
  int64_t us = (int64_t)(((uint64_t)get32(f) << 32) | (uint64_t)get32(f + 4));
  if (us == INT64_MAX || us == INT64_MIN) return (double)NAN;
  return (double)us / 1000.0 + PG_EPOCH_MS;
}

int32_t ts_pg_col_bool(void *p, double i) {
  TsPgStatement *s = p;
  int at = (int)i;
  int32_t len;
  const unsigned char *f = field(s, at, &len);
  if (!f || len < 1) return 0;
  return f[0] == 1 || f[0] == 't';
}

TsString *ts_pg_col_text(void *p, double i) {
  TsPgStatement *s = p;
  int at = (int)i;
  int32_t len;
  const unsigned char *f = field(s, at, &len);
  if (!f || len <= 0) return ts_str_new_lit("");
  char *bytes = NULL;
  TsString *out = tsi_str_grow(len, &bytes);
  memcpy(bytes, f, (size_t)len);
  out->len = len;
  out->u16len = u16_len_of(bytes, len);
  return out;
}

TsArray *ts_pg_col_bytes(void *p, double i) {
  TsPgStatement *s = p;
  int at = (int)i;
  int32_t len;
  const unsigned char *f = field(s, at, &len);
  // `bytea` arrives as text in postgres's hex form, `\x` and two characters a
  // byte, because a binary `bytea` is the only type whose wire form this would
  // have to know and the digits cost one pass.
  if (!f || len < 2) return ts_array_new(1, 0, NULL);
  int64_t n = (len - 2) / 2;
  TsArray *out = ts_array_new(1, n, NULL);
  unsigned char *o = (unsigned char *)out->data;
  for (int64_t k = 0; k < n; k++) {
    char hex[3] = { (char)f[2 + k * 2], (char)f[3 + k * 2], 0 };
    o[k] = (unsigned char)strtol(hex, NULL, 16);
  }
  return out;
}

// What a column is, for the row a statement whose text this could not read
// answers: the same five shapes `node:sqlite` names, decided by the type
// postgres declared rather than by the value.
// Which of the four readers a column takes, from the type postgres declared
// for it rather than from the bytes of any row. `ts_pg_col_kind` is the same
// question asked of the current row, where a null answers before the type
// does; `ts_pg_pin_columns` asks it of the statement.
static int32_t ts_pg_col_type(TsPgStatement *s, int at) {
  switch (s->ctype[at]) {
    case OID_INT2:
    case OID_INT4:
    case OID_INT8:
    case OID_OID:
    case OID_FLOAT4:
    case OID_FLOAT8:
      return 1;                                     // number
    case OID_BOOL:
      return 2;                                     // boolean
    case OID_BYTEA:
      return 3;                                     // bytes
    default:
      return 4;                                     // string
  }
}

int32_t ts_pg_col_kind(void *p, double i) {
  TsPgStatement *s = p;
  int at = (int)i;
  int32_t len;
  if (!field(s, at, &len)) return 0;                // null
  switch (s->ctype[at]) {
    case OID_INT2:
    case OID_INT4:
    case OID_INT8:
    case OID_OID:
    case OID_FLOAT4:
    case OID_FLOAT8:
      return 1;                                     // number
    case OID_BOOL:
      return 2;                                     // boolean
    case OID_BYTEA:
      return 3;                                     // bytes
    default:
      return 4;                                     // string
  }
}

// ------------------------------------------------------------------ counting

void ts_pg_dup(void *p) {
  TsPgConn *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("dup of a postgres connection whose count is already negative", c);
  if (c->kind != TS_OBJ_PG)
    rc_fail("dup of a postgres connection with a corrupt kind, probably already freed", c);
#endif
  c->rc++;
}

void ts_pg_drop(void *p) {
  TsPgConn *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("drop of a postgres connection whose count is already negative", c);
  if (c->kind != TS_OBJ_PG)
    rc_fail("drop of a postgres connection with a corrupt kind, probably already freed", c);
#endif
  if (--c->rc > 0) return;
  // What the cache holds, before the socket it was prepared on goes. Each of
  // these counts the connection not at all, so this is the whole of what frees
  // them.
  for (int i = 0; i < c->cache_n; i++) {
    c->cache[i]->c = NULL;
    stmt_free(c->cache[i]);
  }
  free(c->cache);
  free(c->cache_key);
  if (c->tls) {
    c->tls_ops->shutdown(c->tls);
    c->tls_ops->release(c->tls);
    c->tls = NULL;
  }
  if (c->tlsctx) {
    ts_tlsctx_drop(c->tlsctx);
    c->tlsctx = NULL;
  }
  if (c->open) {
    close(c->fd);
    c->open = 0;
  }
  free(c->rbuf);
  free(c->wbuf);
  ts_str_drop(c->user);
  ts_str_drop(c->database);
  ts_str_drop(c->password);
  ts_free(c, (int64_t)sizeof *c);
}

TS_ELEM_OPS(ts_elem_pg, void, ts_pg_dup, ts_pg_drop);

void ts_pg_stmt_dup(void *p) {
  TsPgStatement *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a postgres statement whose count is already negative", s);
  if (s->kind != TS_OBJ_PG_STMT)
    rc_fail("dup of a postgres statement with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_pg_stmt_drop(void *p) {
  TsPgStatement *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a postgres statement whose count is already negative", s);
  if (s->kind != TS_OBJ_PG_STMT)
    rc_fail("drop of a postgres statement with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  stmt_free(s);
}

static void stmt_free(TsPgStatement *s) {
  // The names and the two type tables are the statement's own, and the
  // parameter buffer is `malloc`'s rather than the allocator's.
  for (int i = 0; i < s->ncols; i++) ts_free(s->cname[i], (int64_t)strlen(s->cname[i]) + 1);
  if (s->cname) ts_free(s->cname, (int64_t)sizeof(char *) * (s->ncols ? s->ncols : 1));
  if (s->ctype) ts_free(s->ctype, (int64_t)sizeof(int32_t) * (s->ncols ? s->ncols : 1));
  if (s->cformat) ts_free(s->cformat, (int64_t)sizeof(int16_t) * (s->ncols ? s->ncols : 1));
  if (s->ptype) ts_free(s->ptype, (int64_t)sizeof(int32_t) * (s->nparams ? s->nparams : 1));
  free(s->pbuf);
  // A plan counts the pool it may run on any connection of; a connection's
  // own statement counts that connection; a cached one counts neither and is
  // freed by the connection whose cache holds it.
  if (s->pool) {
    ts_str_drop(s->text);
    ts_pg_pool_drop(s->pool);
  } else if (!s->cached && s->c) {
    ts_pg_drop(s->c);
  }
  ts_free(s, (int64_t)sizeof *s);
}

// The pool's own counting pair, which `ty::BUILTINS` names for `Ty::Sql`.
//
// It holds every connection it opened and nothing holds it back: a plan counts
// the pool and a cached statement counts nothing, so the last reference to the
// pool is what closes the sockets.
void ts_pg_pool_dup(void *p) {
  TsPgPool *pool = p;
  if (!pool || pool->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (pool->rc < 0) rc_fail("dup of a postgres pool whose count is already negative", pool);
  if (pool->kind != TS_OBJ_PG_POOL)
    rc_fail("dup of a postgres pool with a corrupt kind, probably already freed", pool);
#endif
  pool->rc++;
}

void ts_pg_pool_drop(void *p) {
  TsPgPool *pool = p;
  if (!pool || pool->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (pool->rc < 0) rc_fail("drop of a postgres pool whose count is already negative", pool);
  if (pool->kind != TS_OBJ_PG_POOL)
    rc_fail("drop of a postgres pool with a corrupt kind, probably already freed", pool);
#endif
  if (--pool->rc > 0) return;
  pool->open = 0;
  // The listening connection comes off the loop first, because a watched
  // descriptor is a reference the poller holds and closing one it still has is
  // an epoll entry nothing will ever hear from again.
  if (pool->notify) {
    pg_watch(pool->notify, 0);
    pg_free_notes(pool->notify);
  }
  for (int i = 0; i < pool->nlisten; i++) {
    if (pool->listeners[i].cb) ts_closure_drop(pool->listeners[i].cb);
  }
  free(pool->listeners);
  pool->listeners = NULL;
  pool->nlisten = 0;
  pool->listencap = 0;
  pool->notify = NULL;
  // The back-pointer goes before the count does. A connection a statement or
  // a `reserve` still holds outlives the pool, and one that read a freed
  // pool's slot count would be reading freed memory; with it null the
  // connection is simply nobody's, which `give_back` and `prepare_on` both
  // already answer.
  for (int i = 0; i < pool->n; i++) {
    pool->conn[i]->pool = NULL;
    ts_pg_drop(pool->conn[i]);
  }
  for (int i = 0; i < pool->nwait; i++) ts_promise_drop(pool->waiting[i]);
  free(pool->waiting);
  ts_str_drop(pool->url);
  ts_free(pool, (int64_t)sizeof *pool);
}

TS_ELEM_OPS(ts_elem_pg_pool, void, ts_pg_pool_dup, ts_pg_pool_drop);

TS_ELEM_OPS(ts_elem_pg_stmt, void, ts_pg_stmt_dup, ts_pg_stmt_drop);
