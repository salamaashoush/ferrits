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
3. `NEXT-EXTEND.md` under **"Item 1: built"**, which is `crates/tsllvm/src/infer/sql.rs`:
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
from the program's own source the way `crates/tsllvm/src/infer/sql.rs` already does for
sqlite, and make the API a tagged template so that the statement and its
parameters are both known while compiling.** Each half of that is below with
what forced it.

### The wire, not libpq

Three reasons, and the speed of libpq's read loop is not one of them.

**There is no amalgamation and there is no configure step here.** sqlite ships
one 269,668-line file; libpq is `src/interfaces/libpq` plus `src/port` plus
`src/common` plus a generated `pg_config.h`, and this build has nowhere to run
`configure`. `crates/sqlcheck/build.rs` is what a vendored library looks like here and
it works because sqlite made it possible.

**The send queue has to be ours for the win above to exist.** Pipelining means
the client decides when to flush and how many Executes are outstanding, and
that has to sit on this project's event loop rather than on libpq's own
`PQflush`/`PQconsumeInput` state machine. Bolting one onto the other is more
work than the eight message types this needs.

**The row is laid out here, so the decode wants the socket buffer.** With libpq
the bytes are copied into a `PGresult` and handed back as a `char *` per field,
and the whole argument of `crates/tsllvm/src/api/sqlite.rs` is that a cell whose type is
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

### The checking is `crates/tsllvm/src/infer/sql.rs` with a second backend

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
system is large, and the answer to that is the one `crates/tsllvm/src/infer/sql.rs` already
gives: what the binder cannot say is `Cell::Any` and the dynamic row, and
nothing is ever guessed.

**A live server is rejected for the reason sqlx's default is.**
`just reproducible` exists because a build that depends on state the source does
not pin is a build nobody else can repeat. A connection string in
`tsconfig.json` could be an opt-in later; it is not the default and never the
only source.

## The slice, built

`runtime/pg.c` is the protocol, `crates/tsllvm/src/api/pg.rs` the surface, `crates/tsllvm/src/rt/pg.rs` the
helpers and `crates/tsllvm/src/build/lower/pg.rs` the binds and the field reads.
`tests/sql/hello.ts` runs and `benchmarks/postgres/run.sh` starts its own
postgres in docker, loads a hundred thousand rows and prints this:

    engine      select all  point get     insert  pipelined       copy
                    ns/row     us/row     us/row     us/row     us/row
    floor               91          -          -          -          -
    libpq              100       17.6       13.6        2.0       0.32
    tsllvm             101       20.3       13.1        1.9       0.27
    bun                124       29.7       20.0        6.6          -

**Six nanoseconds a row above a client that builds nothing**, while building a
record per row with its fields at offsets the compiler chose. The read number
is not going to improve, because 92 of the 98 belongs to postgres and the
socket; the prediction this file made before any of it was written was "between
91 and 127".

**And the last two columns are what this area was for.** `runMany` is 1.9
microseconds a row against 13.1 for the same inserts one round trip at a time
and 6.6 for bun's fastest ergonomic form, and it is under libpq's own pipeline
mode. `copy` is 0.27, which is seven times that again and is what postgres can
actually do: no `Bind`, no plan and no round trip a row, because the server
reads a stream and puts it straight into the table's pages. bun has no `COPY`
at all, so 0.27 against its 6.6 is what a bulk load costs in each.

Every column inserts the same hundred thousand rows inside one transaction and
computes the same check value, which is what says they did the same work.

### What is in it

`new SQL("postgres://user:pass@host:port/db")` connects, authenticates and is a
`Ty::Sql`. `prepare` is `Parse` and `Describe` in one round trip, so the
parameter and result types are known before the first `Bind`, and `run`, `get`
and `all` are the members `node:sqlite` has under the same names. A `SELECT`
whose column list is written out is a record the compiler laid out and
`ts_pg_pin_columns` holds the prediction against what postgres named, once, for
the reason `ts_sqlite_pin_columns` exists.

SCRAM-SHA-256 works and is the only password method: `runtime/crypto.c` already
had HMAC-SHA-256 and PBKDF2 out of the vendored BoringSSL, so it is forty lines
rather than a dependency. MD5 is refused by name, being broken and not the
default since postgres 14.

**The result format is chosen per column**, which is a Bind field rather than a
connection setting. `int2`, `int4`, `int8`, `oid`, `float4`, `float8` and
`bool` are asked for binary and decoded straight out of the socket buffer.
Everything else is asked for text, which is what postgres would have printed,
so a `numeric` and a `timestamptz` arrive as their own digits and reading a row
needs no table of every type postgres has.

**A parameter goes over as text, always.** Postgres casts it from the type it
declared for that position, which `Describe` already read; a binary parameter
would have to match that type's wire form exactly. The saving would be a few
bytes on the way out.

**A field of the current row is a pointer into the read buffer.** That is what
makes a read a load rather than a copy, and it is why nothing may hold one
across a step: the compaction in `fill` moves what has not been read yet, and
the row before this one is not that.

### Pipelining is `runMany`, and the API question answered itself

**`stmt.runMany(rows)` takes an array of tuples and nothing else.** Every
`Bind` and `Execute` goes out before any answer is read, and what comes back is
the rows the whole batch changed.

The tuple is the decision. A `(string | number)[][]` does not say which
parameter is which type, so binding one would be a tag test per parameter per
row, which is the dispatch this whole boundary exists to remove; a tuple says
it, so the binds are the same straight line `run` emits. An array of anything
else is a compile error naming what was written and what it wanted.

Two shapes were rejected before that one. **A pipeline scope**,
`db.pipeline(() => { for (...) ins.run(...) })`, has to answer something from a
`run` whose answer has not arrived. Lying about a return value is not something
this compiler does, and refusing a `run` whose result is *used* is checkable
syntactically but not through a function the scope calls, which is the same
escape `crates/tsllvm/src/infer/sql.rs` drops a database for. **Auto-pipelining**, deferring
the `Sync` whenever a `run`'s result is discarded, is the fastest of the three
and surfaces the error from statement *n* at statement *n+k*. Neither is worth
what it costs when one member says the same thing exactly.

**The batch is a thousand statements for one that answers no rows and 256 for
one that does**, because neither side may block on the other: with nothing
read, the server's socket send buffer fills, then ours, and both stop. A
`BindComplete` and a `CommandComplete` are about 25 bytes, so a thousand is 25
KB; a `RETURNING` row of a hundred bytes is four times that a statement.

That bound is worth more than the arithmetic says. At 256 it measured 2.63
microseconds a row and at 1024 it measured 1.93, where a `Sync` every 256
against every 1024 is 390 round trips against 98 and predicts a tenth of that
difference. Whatever the rest is, it is not the round trips, and the number is
the number.

### The tagged template is bun's spelling and costs nothing

``sql`SELECT id, name FROM t WHERE id = ${x}` `` where `sql` is the connection,
which is what a bun program writes. The static strings are the statement and
the substitutions are the values, so that is `... WHERE id = $1` and one bind,
and a substitution cannot become part of the text: an injection is unwritable
rather than discouraged.

**The text is a constant, so the statement is prepared once for the whole
program.** `ts_pg_prepare_cached` keeps it on the connection under the interned
literal's own address, which is one pointer per distinct query and a handful of
compares against a round trip of 18.3 microseconds. Preparing per execution
would be postgres's parse and plan per execution, and it put 190 microseconds
of *planning* into the `SELECT` this was measured on. Measured, a loop of
templates is **16.9 microseconds a row against 16.9** for the same query
through `prepare`, and 22.3 is what bun costs for it.

That cache is what breaks the ownership cycle, and it does it by giving the
count up: a cached statement does not count its connection, and the
connection's own drop finalises what it cached. Nothing can hold one past its
connection because a template hands back rows rather than a statement.

**`await` on one works and answers the same rows.** `await` of something that
is not a promise is the value, which JavaScript already says, so a program
written against bun's asynchronous shape compiles here unchanged and keeps
working when the asynchronous half lands.

### `exec` is the simple query protocol, and `begin` is a landing pad

`Q` rather than `Parse`/`Bind`/`Execute` for a text that takes no parameters
and has no plan worth keeping: `exec` may hold several statements now, which is
what a schema is written as, and `BEGIN`, `COMMIT` and `ROLLBACK` are the same
shape.

`db.begin(fn)` runs the body in a transaction, commits where it returns and
rolls back where it throws. The rollback is a landing pad this lowering pushes
around the call, which is why it is a member and not three `exec`s somebody
remembers to write: a transaction that does not roll back on the way out is
worse than none.

**The pad takes the exception and rethrows it rather than branching into the
enclosing one.** A landing pad is entered by the unwinder and never by a
branch, so jumping into an outer pad is IR the verifier refuses, which it said
as `bb86: is both a landing pad and an ordinary branch target`. `using`'s
disposal has the same shape for the same reason: catch, clean up, throw what
was caught, and the ordinary route reaches the same handler.

**`begin` answers nothing where bun's answers what the body answered**, and
what stops that is a rule in `ret_rule_on` worth reading before changing. A
callback whose declared result is `void` is deliberately left *unhinted* so a
`from` rule can read what the body really returned; a callback that is hinted
has its result imposed on the body. A transaction wants both halves and can
have one. The parameter is the half worth having, because without it `tx` is a
parameter nothing can infer, so the result goes and a body that computes
something assigns it to what it closed over.

### TLS, and `sslmode` means what libpq means by it

One 8-byte `SSLRequest` before anything else, a single byte back, and then the
whole protocol inside the record layer `runtime/tls.c` already had.
`tsi_tls_client` is the client half of what `runtime/http.c` was already using
for a descriptor it owns itself, which is what postgres is: it drives its own
readiness and speaks its own protocol underneath.

    ?sslmode=disable        no record layer at all
    ?sslmode=prefer         ask, and carry on without it; the default
    ?sslmode=require        insist on it, and check no certificate
    ?sslmode=verify-full    and authenticate the server

**Those are libpq's meanings and not this project's preference.** `require`
encrypting without authenticating looks like a mistake and is what postgres's
own documentation says the word means; a client that meant something safer by
it would be a trap laid for everybody who has read that documentation. Each was
run against a postgres with a self-signed certificate: `prefer` and `require`
negotiate TLS 1.3, `verify-full` refuses with `CERTIFICATE_VERIFY_FAILED`,
`require` against a server with `ssl` off refuses by name, and `prefer` against
the same server carries on in the clear.

### `sql(obj)` and `sql(array)`, which are bun's and are better here

Two places the *statement* still has to say something about a substitution, and
both keep the property that what the program wrote goes over as a parameter:

    db`INSERT INTO users ${db(user)}`     (id, name) VALUES ($1, $2)
    db`UPDATE users SET ${db(patch)}`     name = $1, age = $2
    db`... WHERE id IN ${db(xs)}`         ... WHERE id = ANY($1)
    db`... WHERE id NOT IN ${db(xs)}`     ... WHERE id <> ALL($1)

The object's properties are known while compiling, so the columns are, and the
text is still a constant. Which of the first two it is comes from the word the
preceding text ended on, `SET` or not, which is how bun reads it too.

**The array is one parameter rather than an expansion, and that is the half
this does better.** bun writes `IN ($1, $2, $3)`, whose text grows with the
array: a different statement for every length, a plan for every length, and a
prepared statement for none of them. `= ANY($1)` is one statement whatever the
array holds, so the query keeps the cache above. The `IN` the program wrote is
taken back off the text, which is the one place a fragment edits what was
written.

An array anywhere else is refused by name, because `${db(xs)}` in a value
position says nothing about what it means, and the refusal points at
`runMany` for the bulk insert it is usually reaching for.

### `copy` is the fastest thing here and takes no parameters at all

`db.copy("t", ["a", "b"], rows)` is `COPY t (a, b) FROM STDIN` with the rows
streamed behind it: 0.27 microseconds a row against `runMany`'s 1.9 and bun's
6.6, and it beats libpq's own `PQputCopyData` at 0.32.

**The table and the columns are written out at the call, and that is not
tidiness.** A `COPY` takes no parameters, so a name that came from a value
would go into the statement itself, which is the injection every other member
of this surface makes unwritable. Both are literals or it is a compile error
naming which.

The rows are the array of tuples `runMany` takes and for the same reason. The
text format rather than the binary one: binary would save the digits and cost a
table of every type postgres has, which is the same trade the *result* format
made and lands the other way here, because what is being written is what
postgres would have printed anyway. Tabs, newlines and backslashes are escaped
and an absent value is `\N`, all of which round-trip.

### A query suspends in a body that can and blocks in one that cannot

The continuation this file said the decode would need turned out not to be
needed. **The program's own `await` is not where the suspension has to go.**
The lowering suspends the *enclosing* body itself, so the code after the round
trip is the same emitted straight line it always was, in the same function,
with the rows laid out exactly as before.

    if !b.body.is_async {  ts_pg_execute        }   // blocks on its caller
    else                {  await ts_pg_execute_async  }   // yields the loop

One expression, two shapes, and the program writes neither. A query in an
`async` function yields; the same query in a script blocks, which is what a
script wants and what `node:sqlite` does throughout. No type changes, so
``await sql`...` `` and ``for (const r of sql`...`)`` both still mean what they
did.

**The pool thread does bytes and nothing else.** It may not build a row,
because the allocator and the counts belong to the loop thread, so `pg_run`
writes the buffer out and reads until a whole `ReadyForQuery` has arrived,
walking the framing and reading nothing that a message *says*. Then the emitted
`ts_pg_step` loop runs on the loop thread over bytes that are already there. It
throws nothing and allocates nothing but a `realloc`, which is the C allocator
rather than this one.

Measured: a 200-millisecond `pg_sleep` awaited in an `async` body lets a
ten-millisecond timer through and the same query in a script lets none through,
which is the whole question asked directly. What suspending costs a fast query
is inside the noise on this machine: 16.8 microseconds blocking against 17.9
suspending on a quiet run, so it is at most about one on a round trip of
seventeen.

**One connection is one conversation.** A second query while one is in flight
has nowhere for its rows to go, which is the protocol's rule rather than this
client's and is what libpq says too. The pool below is the answer to two of
them.

## The pool, and the second type it needed

**`Ty::Sql` is the connections a program's queries share and `Ty::SqlConn` is
one of them, held by the program rather than by a query.** A query written on
the pool borrows a connection for exactly as long as its conversation lasts;
one written on a connection uses the connection it was written on. `max`
defaults to one, so `new SQL(url)` opens one socket and behaves exactly as it
did before there was a pool.

Measured, four two-hundred-millisecond queries awaited together:

    max 1   4 rounds
    max 2   2 rounds
    max 4   1 round

and none of them refused. That is the cliff this closes. A server whose request
handlers are coroutines used to get `this connection already has a query in
flight` on the second concurrent request; it now gets a second connection, and
past `max` it gets a wait.

### The second type is what `begin` needed, not a convenience

A transaction is several statements that have to reach the same session, so it
cannot be a query that borrows and gives back per statement: it has to pin one
connection for its whole body while the pool goes on handing the others out.
The callback therefore takes a `SQLConnection`, and `pool.reserve()` answers
the same thing unscoped. Which of the two a query is written on is what decides
whether it borrows, and that is a type rather than a flag, so the compiler
emits one shape or the other and never tests at run time.

Both are spellable in an annotation, which they have to be: a server hands its
pool to the function that answers a request, and a transaction body written as
a named function declares the connection it is given.

### Acquire and release are in C, and the release is what forced that

A landing pad around every query would have been the obvious place and is the
wrong one. The release has to happen where the query *throws* as well, and
`runtime/pg.c` is the only thing that knows where a conversation ends: the
`ReadyForQuery` that `ts_pg_step` walks to, and `fail_error` before it throws.
Both release, so the emitted code never owns a connection and there is nothing
to leak on the error path.

Measured directly, because it is the failure this would have had: five failing
`exec`s in a row against a pool of three, then a query. Without the release in
`fail_error` the fourth would have found nothing free; with it the query after
them answers. The same for five statements that will not prepare.

`begin` is the one exception and it has to be: a transaction ends where the
program's own body does, so the release is emitted, on the normal way out and
on the landing pad that already existed for the `ROLLBACK`.

### The statement cache is a connection's, not the pool's

That is the decision that makes a template concurrent. `ts_pg_query` takes a
free connection and answers *that connection's* cached statement, so two
coroutines running the same template hold two connections and find two cursors.
A pool-wide cache would have handed both the same one, and the second would
have walked the first's rows: the bound parameters, the cell table and the
`running` flag are all the statement's own.

### A `prepare` is a plan, and its `Parse` rides in the `Bind`'s flush

`pool.prepare(text)` cannot pin a connection, or a pool of one would have no
socket left for anything else after the first `prepare`. So what it answers is
a plan: it borrows a connection per query and is on none between them.

Postgres names a prepared statement per session, so a plan has to be `Parse`d
on each connection it lands on. That `Parse` goes into the same flush as the
`Bind` that needs it, so it costs its own bytes and never a round trip, and the
types came back from the `Describe` the first connection answered. `parsed` is
a `uint64_t` of which slots have seen it, which is what bounds `max` at 64.

The bit comes back off where the conversation aborts, and that is not
belt and braces: a `Parse` shares the implicit transaction of the statement
that failed, so postgres rolls it back, and a second `Parse` of a name that
*did* survive is `42P05 prepared statement already exists`. `parsed_now` on the
connection is which of the two happened.

### The wait is two calls and a loop, and a script does not wait at all

`ts_pg_pool_ready` is a load and a compare, and only a body that finds every
connection busy calls `ts_pg_pool_wait` and suspends. So the common path in an
`async` body is one test, and the numbers below say it costs nothing.

The loop is not caution. A release settles the promise of whoever has waited
longest, and a settle is a microtask rather than a resumption, so between it
and the woken body's own acquire a query that was never waiting may take the
connection. What a woken body does is ask again; the thief releases in its
turn, which settles the next head, so no wake is lost and there is no
deadlock. One waiter per release rather than a broadcast.

**A script cannot wait, and is told so by name.** A body that cannot suspend
has nothing to yield to, so a pool with nothing free is an error naming the
bound:

    max 1  this pool's one connection is busy, and one connection is one
           conversation; `new SQL(url, { max: n })` opens more, and an
           `async` body waits for a free one where a script cannot
    max n  all n of this pool's connections are busy; an `async` body waits
           for a free one and a script cannot, so this needs a larger `max`

### `reserve` can leak and `begin` cannot, which is why `begin` is the one to use

A connection `reserve` handed out and nobody released stays out of the pool
until the pool closes. There is no finaliser here that runs at the end of a
scope, and the count is no help: the pool holds one reference and a statement
prepared on the connection holds another, so a drop to any particular number
says nothing about whether the program let go. `begin` is the scoped form and
releases on both ways out, and it is what the example reaches for.

### What it costs, which is nothing measurable

The same benchmark, same machine, same hundred thousand rows, with the pool in
place and `max` at its default of one:

    engine      select all  point get     insert  pipelined       copy
                    ns/row     us/row     us/row     us/row     us/row
    floor               90          -          -          -          -
    libpq               94       17.8       12.5        1.9       0.28
    tsllvm              90       15.8       11.8        1.7       0.24
    bun                116       20.9       17.9        6.1          -

Taken again on the final state, with the pool, the binder, the pin carrying
types, `values`, `LISTEN` and the `Date` decoding all in. Every column computes
the same `check:` value. The read column is *at* the floor, so what the borrow added to a row is below what this can measure, which
is what a bit test and a branch should be. `tests/sql/hello.ts` also
produces byte-identical output under the binary before this change and the one
after, which is the stronger statement: the default pool of one does exactly
what one connection did.

### What is not built, and is declared

`SQLConnection.prototype.begin` is `Todo`. A `BEGIN` inside a transaction is
not a second transaction in postgres, and what bun answers for one is a
`SAVEPOINT` and a `ROLLBACK TO`, which is a different lowering. Declared rather
than absent, so a program that writes it is told which member is missing.

### What was rejected here

- **A landing pad around every query.** It cannot see the throw from inside C
  and it would have paid for a pad on every query to release something the
  runtime already knew how to release.
- **A pool-wide statement cache**, above.
- **Giving a connection back when its count falls.** The pool's own reference
  and a statement's are both counts on the same object, so no particular value
  means "the program let go".
- **Waiting in a script.** Pumping the loop from a body that cannot suspend
  would run the program's own callbacks in the middle of a statement, which is
  a reentrancy every other member here refuses.

## The syntax half of the compile-time checking, built

**Every statement a program writes on a postgres connection is parsed by
postgres's own parser while the program compiles, and what comes back for one
postgres will not take is postgres's own message at postgres's own cursor.**
`crates/pgcheck/` is the crate, `crates/tsllvm/src/infer/pgsql.rs` is the pass, and
`tests/sql/refused/` is what pins it.

    SELEC id, name FROM people WHERE id = ${id}
    postgres: syntax error at or near "SELEC"

That is a whole class of error moved off the round trip that discovers it in
production, and it needs no schema, no server and no cache.

### `libpg_query` is 56 units and no protobuf, which corrects this file

The estimate above said 88 translation units and named `protobuf/` and
`vendor/protobuf-c/` among them. Measured on 17-6.1.0: **56 units, 102,031
lines of C and 94,682 of headers, 6 seconds at `-O2` serially and 1 with eight
jobs**, where sqlite's amalgamation is 14. The protobuf half is not vendored at
all. `pg_query_parse.c` defines `pg_query_parse_protobuf` beside the entry
point this uses, and that one symbol is what drags in the generated
`pg_query.pb-c.c` and `protobuf-c`, fourteen megabytes of C for a function
nothing here calls. A four-line stub in `pgcheck.c` answering an empty buffer
is the whole of what replaces them.

`vendor/xxhash` is not needed either, that being the fingerprinting.

### It is under `crates/pgcheck/` and not `runtime/vendor/`

`crates/tsllvm/build.rs` packs every `.c` and `.h` under `runtime/` into the compiler binary,
because `runtime/` is what a *program* links. This is what the *compiler*
links, so 9.5 MB of postgres headers there would be nine megabytes inside every
binary and every unpacked runtime that nothing ever reads. The release binary
grew 39.7 MB to 41.1 with the parser linked in.

### What it costs a compile

    pg_query_parse of a SELECT with a WHERE and an ORDER BY   1.85 us
    pg_query_parse of a four-column CREATE TABLE              2.10 us

against sqlite's 1.33 to prepare and 23.4 to open a connection and apply a
three-statement schema. A program with a hundred statements in it pays two
tenths of a millisecond. The parser is opened on the first statement written
for a postgres connection, so a program with none pays nothing.

### A name is never an error here, and that is the difference from sqlite

sqlite can say `no such table` because `new DatabaseSync(":memory:")` is a
database the program provably creates. A postgres database is a server the
program did not make and whose tables may be older than the source, so the same
message would be a compile error about a program that runs, which is the one
failure this feature could have that is worse than not having it.

So this half reports syntax and nothing else. The binder that will read names
and types out of the tree has to answer the same question, and the answer it
will give is the one `crates/tsllvm/src/infer/sql.rs` already gives everywhere it cannot
speak: nothing at all, and the row stays what it was.

### Which statements it can see, and where each is checked

`exec` and `prepare` are read before the typecheck, where `crates/tsllvm/src/infer/sql.rs`
runs, because a syntax error is a fact about the text and needs no type. **A
tagged template cannot be**, and that is not an oversight: a query's statement
is `$1` where the program wrote `${x}` and `(a, b) VALUES ($1, $2)` where it
wrote `${sql(o)}`, so the text does not exist until the substitutions have been
typed. `tc_sql_template` calls the same checker on the statement it builds.

**Postgres's cursor is mapped back through the quasi that holds it**, which is
what makes the error point at the word rather than at the whole query.
`api::pg::template_offsets` answers where each quasi begins in the statement,
walking exactly as `template_sql` does so the two cannot disagree, and a unit
test holds every fragment shape to it. The mapping is then checked against the
source before it is used: a quasi with an escape in it is shorter cooked than
written, and there the whole query is what the reader is shown.

    SELECT id FROM people WHERE id = ${id} ORDR BY id
                                            ^ here, past a bind
    INSERT INTO people ${db(o)} RETURNIG id
                                ^ here, past a column list
    SELECT id FROM people WHERE id IN ${db(xs)} ORDR BY id
                                                ^ here, past a fragment that
                                                  took the `IN` back off

### The pool's name comes from the import, and `DatabaseSync`'s does not

`crates/tsllvm/src/infer/sql.rs` takes the word `DatabaseSync` on trust. This does not:
`SQL` is a name a program might well have of its own, and reporting postgres's
opinion of somebody else's `exec("...")` would be an error about a program that
runs. So the walk reads the local names `tsllvm:sql` was imported under, which
covers `import { SQL }`, a rename, and `import * as pg`. A re-export through a
file of the program's own is not found, and that is the safe direction: what is
not found is not checked, which is what every statement had before.

`new pg.SQL(url)` through a namespace import is refused by the checker as
`` `SQL` is not a class``, and that is older than this and not about postgres:
the same holds for `new DatabaseSync` reached that way.

### How it is gated, which is a gate of its own

`tsc` cannot resolve `tsllvm:sql` at all, so a probe importing it fails
`just types`'s first check for a reason that says nothing about this compiler;
and neither engine has the surface, so `just conformance` cannot run one either.
`benchmarks/postgres/check.sh` is what does, and it needs no server: every
refusal in `tests/sql/refused/` pinned to its own message, and every example
under `tests/sql/` still compiling, which is the half that would catch a
checker that refused everything. `just pg` runs it and `just ready` includes
it, where `benchmarks/postgres/run.sh` cannot be.

## The binder, built, and the names are the prize again

**A statement resolved against the `CREATE TABLE` the program's own source
carries: its result column names, `SELECT *` and a join included, and a cell of
one member rather than five for every column whose type that schema declares.**
`crates/tsllvm/src/infer/pgbind.rs` is the walk, `tests/sql/refused/bind_*.ts` are its
refusals, and `tests/sql/hello.ts` is what it answers.

### What it is worth, which is the same answer sqlite gave

Nine runs of twenty passes over a hundred thousand rows, minimum, ns per row,
against a floor of 90:

    SELECT *, node's hash table                180
    SELECT *, the record the binder laid out    91

    SELECT id, name, v, five-member cell         96
    SELECT id, name, v, narrowed                 92

**So a `SELECT *` is half what it was and the narrowing is four nanoseconds.**
That is the shape `NEXT-EXTEND.md` already measured for sqlite, where a
narrowed cell was worth 3.0 nanoseconds against a prediction of 11.5 and the
names took the statement everyone writes first from 237 to 70. The names are
the prize here too, and this time they are a bigger one: postgres names its
columns in the `RowDescription`, so what was missing was never the *names* at
run time but the arity and the layout before the program ran.

The `select all` column of `benchmarks/postgres/run.sh` is unchanged at 92
against a floor of 90, because that table is made by `psql` and no `CREATE
TABLE` in the program's source describes it. Which is the honest summary of
this feature: it pays a program that creates what it queries and costs nothing
to one that does not.

### It says nothing rather than guessing, and that is most of the file

A table the catalogue has not got, a `FROM` this does not read, a set
operation, a `WITH`, a subquery, a target that is an expression with no `AS` of
its own: each answers nothing, and the row stays the hash table with the
five-member cell that every postgres client answers for every statement.

The target-list rule is worth stating on its own. A `ResTarget` this resolves
is a plain column reference, a `*`, or anything at all with an `AS`. **An
expression without one is refused for the whole statement**, because its name
is postgres's to decide and this will not guess: `?column?` for some, the
function's own name for others, and a rule that got it wrong would read one
column's value under another column's name. `SELECT count(*) AS n` is fine and
its cell is the five-member union, which is the answer it had before.

### Two guards, and the second is not the obvious one

A table is in the catalogue only where the program's source creates it
outright. **`CREATE TABLE IF NOT EXISTS` contributes nothing**, because the
table it names may be older than the source and shaped differently, where a
plain `CREATE TABLE` against an existing one is a program that stops at its
first statement.

**And neither does a `CREATE TABLE` inside a `try`.** That is the same
statement written the other way, and it is the one every program that manages
its own schema actually writes:

    try { db.exec("CREATE TABLE t (...)") } catch {}

Measured directly: with the `try` the row is the five-member cell and
`typeof rows[0].v` answers `"string"` against a table whose `v` really is
`text`, where the same `exec` written outright claims a `double precision` the
database has not got.

### The prediction is held against postgres, types as well as names

`ts_pg_pin_columns` took the names and takes the types too, and that is what
makes a narrowed read sound rather than hopeful. What the compiler read is a
claim about a database it did not make, and a `float8` read out of a `text`
column is bytes read as a double and no error at all. Held, it is a refusal
naming the column:

    the schema this was compiled against says `v` holds something postgres does
    not: the table in front of this program is not the one its `CREATE TABLE`
    describes

That fires, and it was reached with the shape it exists for: a `CREATE TABLE`
in a branch that runs on the first deployment and not afterwards. A zero in the
list asks nothing, which is every column the binder could not narrow.

**A query is pinned now too**, which it was not. Its statement is prepared
inside the runtime's own cache rather than at a `prepare` the program wrote, so
nothing held its prediction at all; it matters more than it did, the binder
answering a `SELECT *` whose names come from the source. `runtime/pg.c` does
the comparison once per statement however many times the emitted pin is
reached, so a template in a loop pays a load and a compare, plus the two small
arrays the emitted code builds to carry the names and the tags.

Measured, interleaved, minimum of three runs of two thousand point queries:
**15.0 microseconds a query for the template loop and 15.0 for the same query
through `prepare`**, against a round trip that is about fifteen on this
machine. So the arrays cost nothing that can be measured against a round trip,
which is the same answer this file already had for the template itself at 16.9
against 16.9.

### The reader is not part of the row's key, and for sqlite it had to be

`NEXT-EXTEND.md` records that a `STRICT INTEGER` and a `STRICT REAL` are both
`number` in sqlite and want different `sqlite3_column_*` calls, so the reader
had to be folded into the layout's interning key. Postgres needs none of that:
`ts_pg_col_num` switches on the type postgres declared and reads an `int4` and
a `float8` correctly either way, so the field's own type settles which of the
four readers it takes and `reader_of` is a `match` on it.

The type mapping is from the *name* postgres normalised the declaration to, and
it has to agree with `runtime/pg.c`'s mapping from the OID: that file asks for
binary on seven types and text on everything else. So `int2`, `int4`, `int8`,
`oid`, `float4`, `float8` are a `number`, `bool` a `boolean`, `bytea` a
`Uint8Array`, and **everything else is a `string`**, which is an answer rather
than a fallback: a `numeric`, a `timestamptz` and a `uuid` really do arrive as
the digits postgres printed. An array of anything is a `string` too, and that
one is load-bearing: reading `integer[]` as a number is the one way this
mapping could have gone wrong.

## The second schema source, built, and it is not in `tsconfig.json`

**`tsllvm.toml`, the first one at or above the entry, names the schema a
program is checked against.** `crates/tsllvm/src/config.rs` is the reader,
`tests/sql/schema/` is a whole program using it, and
`tests/sql/refused/badconfig/` is what pins a misspelled key.

    [sql]
    postgres = "./schema.sql"                        # one file
    postgres = ["./001.sql", "./002.sql"]            # several, in this order
    postgres = "./migrations"                        # every `.sql` in it

That is the line that matters most in this whole area, because a postgres
program *normally* has no `CREATE TABLE` in it at all: the server is older than
the source and was made by somebody else. Such a program got nothing from the
binder and now gets all of it. `tests/sql/schema/main.ts` has not one
`CREATE` in it and reads a `SELECT *` as a laid-out record with a narrowed cell
per column.

### A file of this project's own, which reverses what this file said

`NEXT-EXTEND.md` designed a `"tsllvm"` key beside `compilerOptions`, and it
measured the right thing: `tsc` 7.0.2 takes one and exits 0 with nothing to
say. That says the key is *possible*. It was never ours. `CLAUDE.md`'s rule for
module names is the same question one level up, and it answers it the other
way: a surface this project invented goes under a name it owns, because
claiming one in somebody else's namespace shadows whatever they put there next.

Two things follow from the file rather than the key. JSON has no comments, and
every key here is one whose *reason* matters more than its value: naming a
schema file is an assertion about a database this compiler cannot see. And the
keys accumulate, `NEXT-ICU.md`'s `--icu` slice and this file's own rejected
compile-time connection string both being candidates, so a growing object
inside somebody else's file gets worse with each one.

**The `toml` crate was free and is now six crates.** It was free while `aube`
was a dependency, which brought it; `aube` has since gone, and measured by
removing `toml` and re-resolving, the tree is 121 crates with it and 115
without. Writing a TOML subset by hand was the other option and is the wrong
one at six crates as much as at zero: a reader that accepts what TOML rejects
is a divergence in a file format, and a divergence is a bug here.

**There is no `extends` chain.** `tsconfig.json` has one because its ecosystem
layers presets over each other and nothing layers this. The walk goes up from
the entry to the first `tsllvm.toml` and stops, and paths in it are relative to
the file that named them, which is the only reading that survives the file
being moved.

**Every key is named in `KEYS`**, so a misspelling is an error naming it and
what it takes instead. A config that decides whether a program's SQL is checked
at all is the last place to accept a key and quietly ignore it.

**A directory is every `.sql` directly in it, in name order**, which is what a
migrations directory is, and it is the one place here that reads a convention
rather than a path. So the convention is stated rather than guessed: the files
go in as their names sort, it does not recurse, and **a `down` migration beside
its `up` is a file this applies**. A project with reversible migrations names
the `up` directory or writes the list out, which is what the array form is for.
Each file is applied on its own, so a message points at the file it is about
rather than at an offset into a concatenation.

That is the whole of what this compiler knows about migrations, and it is the
half worth having: nothing here runs one. Applying them is a package manager's
job or a migration tool's, and reading them is what makes a query typed.

### Naming one makes it the schema, and the two are never merged

The program's own `CREATE TABLE` is then setup code and is read past, exactly
as an `INSERT` already is. That is a rule rather than a merge, and the reason
is the one this whole area keeps meeting: a schema file usually mirrors the
setup code, so merging them declares every table twice, which for sqlite is
`table t already exists` reported as the program's own error. A compile error
about a program that runs is the one failure worth any amount of rule-writing
to avoid.

The same key exists for sqlite, `[sql] sqlite`, and two keys rather than one is
not tidiness: a schema is written in a dialect, and a `CREATE TABLE` in
sqlite's fed to postgres's parser is that same compile error again.

For sqlite the file also changes *which* databases are checked. Without one the
schema is the program's own, so only `new DatabaseSync(":memory:")` with a name
that never escapes qualifies; with one the schema does not come from the source
at all, so a `CREATE TABLE` the pass cannot see cannot make the catalogue
wrong, and a database on disk is checked like any other. `deserialize` and
`loadExtension` still take one out, because both are the program saying the
database is something else entirely.

## `LISTEN`, which is the one thing no query answers

**`pool.listen(channel, cb)` and `pool.unlisten(channel)`.** Postgres sends a
`NotificationResponse` down a session that asked for one, at any time and
outside any answer, so what receives it is the event loop and not a query.
`NOTIFY` needs nothing of its own: it is an `exec`.

**One connection carries every channel**, which is what a session is for:
`LISTEN` is per session and postgres delivers every channel's notifications
down the one it was asked on. It comes out of the pool for good, because the
loop reads that descriptor and a query on it would be two readers of one
socket, so `max` has to leave room for it. A pool of one that listens has none
left for a query, and the refusal says so by name now that it can tell a
listener from a query that never ended.

The last `unlisten` takes the descriptor off the loop and gives the connection
back. That is what lets a program that has stopped listening exit at all: a
watched descriptor is work the loop counts.

### The channel is a value where `copy`'s table name is a literal

`write_ident` quotes it as postgres reads an identifier, doubling an embedded
quote, and that is a *total* escape rather than a careful one: there is nothing
a name could carry that would leave the identifier and reach the statement.
Probed with `weird "name"; DROP TABLE people` as a channel, which is delivered
and leaves the table alone. `copy` still wants literals because its columns
have to line up with a tuple type, which is compile-time knowledge; a channel
is a string key and nothing more.

### A notification is captured where it is seen and delivered from the loop

Those are two different places and both matter. `NotificationResponse` can turn
up in the middle of any read, so `next_useful` takes it out of the stream
wherever it appears, and it used to *skip* it along with the settings and the
notices, which is what made `LISTEN` impossible. It is copied out of the read
buffer immediately, because that buffer is compacted by `fill` and grown by the
pool thread while a notification is still queued.

And it is handed over only from the loop, because a callback that ran inside a
query's read loop would be the program re-entered mid-statement. The queue is
taken before it is walked, so a callback that listens or unlistens changes what
happens next rather than what is happening now.

### What is not exercised, which is the TLS half of it

`conn_read_nb` has a record-layer branch and nothing here has run it: the
probes talk to a postgres with no TLS, and this machine has no server with a
certificate on it. What it does is answer "nothing yet" where `conn_read`
would have spun, so the shape is right and the branch is one read call; the
honest statement is that it is written and not measured. A `LISTEN` under
`sslmode=require` is the first thing to try on a machine that has one.

### The read the loop does is not the read a query does

`conn_read` spins on the record layer's want-read, which is right for a
blocking descriptor and wrong for a watched one: the loop said it was readable
*once*, and a TLS record that is not finished is a wait for the next time it
says so. So the listening connection's descriptor is non-blocking while it is
watched, `conn_read_nb` answers "nothing yet" instead of spinning, and the
framing walk keeps a partial message in the buffer until the next event.

### Two ways to hang, and both were hit

**Closing the pool while listening.** `ts_pg_close` closed the descriptors and
left the registration, so the poller held one it would never hear from again,
`poll.watched` never fell, and the program sat in `epoll_wait` with no work
left. `/proc/<pid>/wchan` said `do_epoll_wait`, which is what that looks like
from outside when `ptrace` is not available. The registration comes off first
now, and the descriptor goes back to blocking before anything writes the
`Terminate` to it.

**Closing before the loop has run.** `pool.close()` on the line after a
`NOTIFY` stops the listening before the notification arrives, because the loop
runs when the body returns. That is not a bug and is what `tests/sql/hello.ts`
shows by closing from inside the callback instead.

### What the slice does not have, in the order it is worth having

`.values()`, `db.file` and `LISTEN` are built, which is the whole of what was
left of bun's `sql`. `.values()` answers each row as a *tuple*,
so position 0 is a number and position 1 a string and neither needs narrowing;
it is a member with its own result type and not bun's `setReturnArrays` mode,
for the reason that mode is still rejected below. A statement whose column list
nothing could read has no arity to make one from and is refused by name.

`db.file(path)` reads its `.sql` **while compiling**, which is where it
diverges from bun's and the divergence is the point: read here it travels
inside the binary rather than beside it, postgres's own parser checks it, and a
`CREATE TABLE` in it is a table the binder knows about. `sql` is bun's name
rather than node's, so nothing obliges this to match it. The cost is that the
file has to exist at compile time, and a program is told so where it wrote the
name.

`sql.unsafe(text, params)` is `db.prepare(text)` and is already there under its
own name: `prepare` takes a string built at run time and answers node's record
for it, which is what `unsafe` means.

**Arrays as arrays.** An `integer[]` is the text postgres printed, `{1,2,3}`,
and the binder reads it as a `string` on purpose: the type mapping has to agree
with the format `runtime/pg.c` asks for, and asking an array for binary means a
decoder per element type. A `number[]` out of one is the next richer decoding
and is the same shape as the `Date` above, a tag the pin understands and a
reader beside it.

## Richer decoding, built, and the binder is what made it possible

**A `timestamptz`, a `timestamp` and a `date` are a `Date`.** The argument this
file made for it was that it needs the schema, and that was right: the cell
used to be a union of five whose members `typeof` tells apart, and adding a
`Date` to it would have made every row's cell wider for every program. With the
column's type known while compiling the cell is one member and the conversion
is free.

**It is the one narrowing that changes what goes on the wire.** The column is
asked for *binary*, so what arrives is a count of microseconds since the
millennium rather than whatever `DateStyle` would have printed: exact, no
parser, and not something a `SET` can change out from under the program.
`ts_pg_pin_columns` is what sets the format, because it is already where the
compiler's prediction crosses into the runtime and it runs before the first
`Bind`, which is where a result format is chosen. A column the pin is told is a
timestamp and postgres says is not stops the program by name, exactly as a
wrong `number` does.

`timestamptz` is an instant and needs nothing said about it. **`timestamp` and
`date` carry no zone at all, and reading them as UTC is the only answer a
`Date` can hold**, which is written down here rather than assumed.

**A `numeric` stays a `string`, and that is a decision.** The digits postgres
printed are exact and a double is not, so converting one would lose precision
on the column whose whole purpose is not to;
`tests/sql/refused/numeric_is_text.ts` pins it. `uuid`, `json` and the rest
stay strings for the plainer reason that `JSON.parse(s)` is one call and a
parsed value has no static type to be.

### `console.log` could not print a `Date`, or a `Map`, or a `Set`

Two bugs the narrowing walked straight into, neither of them postgres's.

A `Date` was refused outright by the formatter, and nothing reached that
refusal until a `timestamptz` became one and `console.log(rows)` was the first
thing anybody wrote. It prints as its ISO form now, bare rather than quoted,
and an invalid one as `Invalid Date`: `toISOString` throws for that value
because the specification says so, and inspecting a value is not converting one.

The second is older and worse. **No program could print a `Map` or a `Set` at
all.** The size a map answers is a double and the length an array answers is an
`i64`, and one shared helper was told the wrong one of the two, so what it
emitted was `sitofp i64` in front of a double and the assembler refused the
module: `console.log(new Map([["k", 1]]))` did not build. It stayed invisible
because the `Date` refusal fired first for the row that found it, and because
nothing under `tests/conformance/` logged one. `inspect.ts` does now.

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
- **A `ts_alloc` before a throw is a leak, and nothing here unwinds C.**
  `ts_pg_prepare` built its statement and then read the reply, and the reply to
  a statement that will not parse is an `ErrorResponse` that throws: every
  query naming a column the table has not got leaked 1,432 bytes. It reads into
  the stack now and allocates after, which is the shape any C that throws in
  the middle has to have. `just sanitize` does not reach it, because the gate
  has no postgres; the probes have to be run under `--sanitize` by hand.
- **A tagged template's tag has to be typed through the ordinary path.**
  Reading its type out of `var_ty_of` and going on is not enough: `tc_expr` on
  an identifier is also what records that a function body reads it, and without
  that the connection stayed in `main`'s frame rather than becoming a module
  global. Every query inside any lifted body was then
  `` `sql` is not supported yet in the MIR builder``.
- **A value that may be absent has to be tested before it is bound.**
  `ts_str_flatten` of the singleton a `string | null` holds when it is absent
  reads a header that is not there, and what the program gets is a
  segmentation fault rather than an error. `tests/sql/hello.ts` found it
  within a minute of `runMany` existing, because a `note` column is nullable
  and every real table has one.
- **A `\` at the end of a line in a Rust string does not survive a heredoc.**
  The refusal `runMany` prints was one long line with forty spaces in the
  middle of it, because python ate the continuation before rustc saw it. Read
  the output rather than the source.

## The rules

Commit in logical units, whole files at a time. Do not push, do not open a
pull request, do not touch `main` and do not check it out: it is at
`~/Workspace/tsllvm` and this session works in its own worktree.

Write the decisions you make into this file as you make them, with the
measurements beside them. A decision without its number is the thing the
session after you will re-litigate.
