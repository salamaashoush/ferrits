# A postgres client, and the thing everybody measures is not where the time is

This is a brief with its measurements and no code. Every number below was
taken on this machine against postgres 17.11 in a container on loopback, and
the first thing they say is that the headline everybody reaches for, rows a
second out of a `SELECT`, has almost no room left in it. The room is in round
trips.

## Read first, in this order

1. `CLAUDE.md`. The API table, the four lowerings, what a new surface costs,
   the `node:` versus `tsllvm:` rule, and the section on why C the *compiler*
   calls is a crate. All four decide something here.
2. `ROADMAP.md` under **"The sqlite decisions"**, which is this shape already
   built once: a statement whose column list is written in the source has its
   names before the program runs, so the row is a record the compiler laid out.
   The last five entries there are what a schema read while compiling bought.
3. `NEXT-EXTEND.md` under **"Item 1: built"**, which is `src/infer/sql.rs`:
   the pass that collects a program's statements, checks them and lays the rows
   out. Postgres is a second backend behind that pass and not a second pass.
4. `NEXT-IO.md` and `NEXT-NETWORK.md` for the socket and the event loop this
   would sit on, and `runtime/tls.c` for the handshake postgres asks for with
   one 8-byte packet before it.
5. The primary sources, not anyone's summary: postgres's own **Frontend/Backend
   Protocol** chapter, which is the whole specification and is short; RFC 5802
   for SCRAM; and `bun/src/sql/postgres/` for what the client being measured
   against actually does.

## What is true today, measured rather than remembered

postgres 17.11, `postgres:17-alpine` on loopback, a table of a hundred thousand
rows, `(id integer PRIMARY KEY, name text NOT NULL, v double precision NOT
NULL)`. Every `SELECT` figure is twenty passes over the whole table.

A round trip, `SELECT 1` prepared, is **18.3 us**.

**A hundred thousand inserts, inside one transaction, microseconds a row:**

    libpq, one round trip each                        13.10
    libpq, pipelined in batches of a thousand          1.91
    bun sql, one await a row                          18.88
    bun sql, Promise.all in batches of a thousand      6.65

**A hundred thousand rows out of `SELECT id, name, v`, nanoseconds a row:**

    the server's own execution, EXPLAIN ANALYZE          51
    the wire read raw, framing walked, nothing built  87-94
    libpq binary, buffered, no field read              91.1
    libpq binary, single-row mode, no field read       86.6
    libpq binary, the three fields decoded             98.5
    libpq text, the three fields decoded                147
    bun sql, a JavaScript object a row                 127.5

34.9 bytes a row on the wire in binary, so a pass is 3.5 MB.

**A point `SELECT` by primary key, microseconds a row:** libpq 25.7, bun 25.2.

### What those say

**The read is not where the win is, and pretending otherwise would be a lie
told with a benchmark.** A client that builds *nothing at all* and only walks
the message framing costs 87 to 94 nanoseconds a row. The server's own
execution is 51 of that. bun is at 127.5 with a JavaScript object built per
row, which is 36 above a floor it cannot go below. So the whole of what a
perfect client can take off bun's read number is about a quarter of it, and
most of what is left after that belongs to postgres and to the kernel.

**libpq is not slow at reading.** Its buffered binary path with no field access
is 91.1 against a raw floor of 87 to 94, which is nothing, and decoding the
three fields costs it 7. The case for writing the protocol here is not that
libpq is slow, and any argument that says so is wrong.

**Round trips are where the win is, and it is large.** Pipelining takes the
same hundred thousand inserts from 13.10 microseconds a row to 1.91, which is
6.9 times, and it is a protocol feature rather than a client one: the Bind and
Execute messages go out back to back and the results are read after. bun's best
ergonomic form, `Promise.all` over a batch, is 6.65, so there is 3.5 times
available against the fastest thing a bun program can be written as and ten
against the way one is usually written.

## The decision

**Speak protocol v3 on the socket this project already has, take the schema
from the program's own source the way `src/infer/sql.rs` already does for
sqlite, and make the API a tagged template so that the statement and its
parameters are both known while compiling.** Each half of that is below with
what forced it.

### The wire, not libpq

Three reasons, and the speed of libpq's read loop is not one of them.

**There is no amalgamation and there is no configure step here.** sqlite ships
one 269,668-line file; libpq is `src/interfaces/libpq` plus `src/port` plus
`src/common` plus a generated `pg_config.h`, and this build has nowhere to run
`configure`. `sqlcheck/build.rs` is what a vendored library looks like here and
it works because sqlite made it possible.

**The send queue has to be ours for the win above to exist.** Pipelining means
the client decides when to flush and how many Executes are outstanding, and
that has to sit on this project's event loop rather than on libpq's own
`PQflush`/`PQconsumeInput` state machine. Bolting one onto the other is more
work than the eight message types this needs.

**The row is laid out here, so the decode wants the socket buffer.** With libpq
the bytes are copied into a `PGresult` and handed back as a `char *` per field,
and the whole argument of `src/api/sqlite.rs` is that a cell whose type is
known while compiling is a straight-line read into a slot. Reading it out of
somebody else's copy is a second copy for nothing.

What that costs: startup, `SSLRequest`, SCRAM-SHA-256, `Parse`, `Bind`,
`Describe`, `Execute`, `Sync`, `Query`, and the seven backend messages that
answer them. SCRAM needs HMAC-SHA-256 and PBKDF2, and `runtime/crypto.c`
already has both out of the BoringSSL that is vendored for `node:crypto`. TLS
is `runtime/tls.c` after one 8-byte packet.

### The API is a tagged template, and that is not a style choice

    const rows = await sql`SELECT id, name FROM users WHERE id = ${id}`;

A tagged template hands the compiler the static strings and the substitutions
as separate things. The strings *are* the statement, with `$1` where each
substitution goes, and the substitutions *are* the bind parameters with the
types the checker already knows. So the same expression that reads well is the
one that can be prepared while compiling and bound without a marshaller, which
is the property `db.prepare("...")` has in `node:sqlite` and which bun's `sql`
has to work out again at run time on every call.

It goes under `tsllvm:sql`, because `CLAUDE.md` says a surface of this
project's own carries the prefix and the prefix is part of its name. `sql` is
not a name node has, so nothing here is claiming one.

### The checking is `src/infer/sql.rs` with a second backend

That pass already collects the statements a program writes out, checks them,
records what each answers and falls back to the dynamic row wherever it cannot
say. What is behind it for sqlite is `sqlcheck`, which is sqlite itself. What
would be behind it for postgres is two halves, because postgres has no
embeddable form:

**Syntax comes from postgres's own parser.** `libpg_query` is that parser
extracted as a standalone library, and it is vendorable in the way libpq is
not: 88 translation units, 176,440 lines, no configure, `pg_config.h` checked
in, and it compiles in **8.7 seconds** at `-O2` against sqlite's 14.0.
`pg_query_parse` answers a JSON tree, which `serde_json` is already a
dependency for, and every node carries a byte `location`. A syntax error comes
back as postgres's own message and a 1-based `cursorpos`:

    SELEC id FROM t        syntax error at or near "SELEC"     1
    SELECT id, FROM t      syntax error at or near "FROM"     12

**Names and types come from a binder written here.** `pg_query_parse` resolves
nothing: `SELECT id FROM nosuch` parses clean. So the `CREATE TABLE`s the
program's own source carries are walked into a catalogue and the parse tree is
resolved against it, which is the work sqlite did for free. Postgres's own type
system is large, and the answer to that is the one `src/infer/sql.rs` already
gives: what the binder cannot say is `Cell::Any` and the dynamic row, and
nothing is ever guessed.

**A live server is rejected for the reason sqlx's default is.**
`reproducible.sh` exists because a build that depends on state the source does
not pin is a build nobody else can repeat. A connection string in
`tsconfig.json` could be an opt-in later; it is not the default and never the
only source.

## What a first slice is, and what it has to answer

Connect, authenticate, run one extended-query statement, read the rows binary,
build one laid-out record per row, and print the number beside bun's. Nothing
about the schema and nothing about pipelining, both of which are the sessions
after it. What that slice settles is whether the read number lands where the
floor says it should, which is between 91 and 127.

Then pipelining, which is the whole of the win and is an API question as much
as a protocol one: what does a program write that makes a loop of inserts go
out back to back, and how does that read.

## The traps, before anyone pays for them again

- **A benchmark against a table with no index measures the sequential scan.**
  The first point-`SELECT` figure taken here was 1.7 milliseconds a row, which
  is a hundred thousand rows scanned per query and nothing to do with any
  client.
- **An insert outside a transaction measures the WAL.** bun read 2,469
  microseconds a row in autocommit and 18.88 for the same loop inside
  `sql.begin`. Both are true and only one is about the client.
- **A pipeline that errors is a pipeline that runs nothing.** The first
  pipelined figure taken here was 0.09 microseconds a row and the table had
  zero rows in it afterwards. Count the rows and check the sum, every time.
- **`PQexecPrepared` in a loop is one round trip a row** however fast the
  server is. At 18.3 microseconds a round trip that is the whole measurement,
  and it is the number pipelining exists to remove.
- **libpq is on this machine and postgres is not.** `postgresql-libs` gives
  `psql`, `pg_config` and `libpq-fe.h` and no server; the probes here run
  against `postgres:17-alpine` in docker on port 55433 with trust auth, which
  is what let a raw-protocol probe skip SCRAM while measuring the read loop.
- **A measurement taken while a gate is running measures the gate.** Recorded
  in `NEXT-EXTEND.md` and true again here.

## The rules

Commit in logical units, whole files at a time. Do not push, do not open a
pull request, do not touch `main` and do not check it out: it is at
`~/Workspace/tsllvm` and this session works in its own worktree.

Write the decisions you make into this file as you make them, with the
measurements beside them. A decision without its number is the thing the
session after you will re-litigate.
