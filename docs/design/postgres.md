# Postgres over the project's own socket

`ferrits:sql` is a postgres client whose statements are read while the program
compiles. It speaks protocol version 3 on the socket this project already has,
with no libpq underneath. The API is bun's tagged template, so that a query's
text and its parameters are both known to the compiler. A row comes back as a
record whose fields are at offsets the compiler chose, held against what
postgres describes. The one central decision is where the time is. A client
that builds nothing at all reads a row in 87 to 94 nanoseconds and postgres's
own execution is 51 of that, so the `SELECT` everybody benchmarks has almost no
room in it. The room is in round trips: pipelining takes a hundred thousand
inserts from 13.10 microseconds a row to 1.91, and `COPY` to 0.27. Everything
below follows from taking that measurement seriously.

`runtime/pg.c` is the protocol, `crates/ferrits/src/api/pg.rs` the surface,
`crates/ferrits/src/rt/pg.rs` the helpers and `crates/ferrits/src/build/lower/pg.rs` the
binds and the field reads. `crates/pgcheck/` is postgres's own parser linked
into the compiler, `crates/ferrits/src/infer/pgsql.rs` the pass that runs it and
`crates/ferrits/src/infer/pgbind.rs` the binder that resolves names and types
against a schema. `tests/sql/hello.ts` uses every member, `tests/sql/refused/`
pins every refusal, and `benchmarks/postgres/` is where every number below came
from. The sqlite half of the same idea is [sqlite.md](sqlite.md), and it was
built first; postgres is a second backend behind `crates/ferrits/src/infer/sql.rs`'s
pass rather than a second pass.

## What was measured before anything was written

Every number here was taken on this machine against postgres 17.11,
`postgres:17-alpine` in a container on loopback, on a table of a hundred
thousand rows `(id integer PRIMARY KEY, name text NOT NULL, v double precision
NOT NULL)`. Every `SELECT` figure is twenty passes over the whole table. The
raw floor is `benchmarks/postgres/floor.c`, which speaks the protocol, walks the
message framing and builds nothing; `benchmarks/postgres/pq.c` is libpq;
`benchmarks/postgres/bench.bun.ts` is bun's `sql`.

A round trip, `SELECT 1` prepared, is 18.3 microseconds.

A hundred thousand inserts inside one transaction, microseconds a row:

    libpq, one round trip each                        13.10
    libpq, pipelined in batches of a thousand          1.91
    bun sql, one await a row                          18.88
    bun sql, Promise.all in batches of a thousand      6.65

A hundred thousand rows out of `SELECT id, name, v`, nanoseconds a row:

    the server's own execution, EXPLAIN ANALYZE          51
    the wire read raw, framing walked, nothing built  87-94
    libpq binary, buffered, no field read              91.1
    libpq binary, single-row mode, no field read       86.6
    libpq binary, the three fields decoded             98.5
    libpq text, the three fields decoded                147
    bun sql, a JavaScript object a row                 127.5

34.9 bytes a row on the wire in binary, so a pass is 3.5 MB. A point `SELECT`
by primary key is 25.7 microseconds a row through libpq and 25.2 through bun.

Three things those say. The read is not where the win is. bun is at 127.5 with
a JavaScript object built per row, which is 36 above a floor it cannot go
below. The whole of what a perfect client can take off bun's read number is
therefore about a quarter of it, and most of what is left belongs to postgres
and the kernel. libpq is not slow at reading: its buffered binary path with no field
access is 91.1 against a raw floor of 87 to 94, and decoding the three fields
costs it 7, so any case for writing the protocol here that rests on libpq's
read loop is wrong. And round trips are where the win is, and it is large. Pipelining takes the
same inserts from 13.10 to 1.91, which is 6.9 times, and it is a protocol
feature rather than a client one, the `Bind` and `Execute` messages going out
back to back and the results read after. bun's best
ergonomic form, `Promise.all` over a batch, is 6.65, so there is 3.5 times
available against the fastest thing a bun program can be written as and ten
against the way one is usually written.

Two things about how the measurements were taken are load-bearing. A benchmark
against a table with no index measures the sequential scan. The first
point-`SELECT` figure taken was 1.7 milliseconds a row, which was a hundred
thousand rows scanned per query and nothing to do with any client. And an
insert outside a transaction measures the write-ahead log: bun read 2,469
microseconds a row in autocommit and 18.88 for the same loop inside
`sql.begin`, both true and only one about the client. Every insert column in
the tables below runs inside one transaction and computes the same check value
over the rows, because the first pipelined figure ever taken here was 0.09
microseconds a row and the table had zero rows in it afterwards.

## The wire, not libpq

Three reasons, and the speed of libpq's read loop is not one of them.

There is no amalgamation and there is no configure step here. sqlite ships one
269,668-line file; libpq is `src/interfaces/libpq` plus `src/port` plus
`src/common` plus a generated `pg_config.h`, and this build has nowhere to run
`configure`. `crates/sqlcheck/build.rs` is what a vendored library looks like
in this project and it works because sqlite made it possible.

The send queue has to be this project's for the win above to exist.
Pipelining means the client decides when to flush and how many `Execute`s are
outstanding, and that has to sit on this project's event loop rather than on
libpq's own `PQflush`/`PQconsumeInput` state machine. Bolting one onto the
other is more work than the eight message types this needs.

The row is laid out here, so the decode wants the socket buffer. With libpq the
bytes are copied into a `PGresult` and handed back as a `char *` per field, and
the whole argument of `crates/ferrits/src/api/sqlite.rs` is that a cell whose type is
known while compiling is a straight-line read into a slot. Reading it out of
somebody else's copy is a second copy for nothing.

What that costs is the startup message, `SSLRequest`, SCRAM-SHA-256, `Parse`,
`Bind`, `Describe`, `Execute`, `Sync`, `Query`, `COPY`'s three, and the
backend messages that answer them. SCRAM needs HMAC-SHA-256 and PBKDF2, and
`runtime/pg.c` takes both from the BoringSSL already vendored for
`node:crypto`, so the exchange is forty lines rather than a dependency. SCRAM
and cleartext are the password methods accepted. MD5 is refused by name, being
broken and not the default since postgres 14; a method this has never heard of
is refused by its number.

`runtime/pg.c` is one entry in `RUNTIME_UNITS` in
`crates/ferrits/src/runtime/units.rs`, like every other runtime unit. What is
deliberately not in it is any loop over a result: a `SELECT` whose column list
is known has its arity before the program runs, so the lowering emits the field
reads in a straight line and the runtime never sees a row as a row. That is the
same shape `runtime/sqlite.c` has, one protocol over.

## The surface is bun's spelling

`ferrits:sql` exports `SQL`, `SQLConnection` and `SQLStatement`, and the prefix
is part of the name for the rule in `AGENTS.md`: a surface of this project's
own carries `ferrits:`, and `sql` is not a name node has, so nothing here claims
one. `ferrits:sql` is a line in `MODULES` and its three classes are the
table's, in `crates/ferrits/src/api/pg.rs`.

### `new SQL(url, { max })` is a pool, of one by default

`new SQL("postgres://user:pass@host:port/db")` connects, authenticates and is
a `Ty::Sql`. The runtime parses the URL because the socket is what needs it;
the first connection is opened at the constructor rather than at the first
query, so a URL that will not connect says so where it was written.

`max` is how many connections the pool may open and defaults to one, so
`new SQL(url)` opens one socket and behaves exactly as one connection does. It
is written at the call as a whole-number literal and read there, in
`lower::pg::max_of`, by the checker and the builder both: how many connections
there may be decides a struct's size and one word of every plan, so it is a
constant the compiler folds and never a value the program computed. A computed
`max`, a spread, a computed key and any option other than `max` are each a
compile error naming what was written (`tests/sql/refused/pool_max_computed.ts`,
`pool_unknown_option.ts`). A `max` above 64 is refused when the pool is
constructed, for a reason under the pool below.

`new pg.SQL(url)` through a namespace import is refused as `` `SQL` is not a
class``. That is older than this surface and not about postgres; `new
DatabaseSync` reached the same way says the same.

### The tagged template is the statement and its parameters

``sql`SELECT id, name FROM t WHERE id = ${x}` ``, where `sql` is the pool or a
connection, is what a bun program writes. A tagged template hands the compiler
the static strings and the substitutions as separate things: the strings are
the statement with `$1` where each substitution goes, and the substitutions are
the bind parameters with the types the checker already knows. So the same
expression that reads well is the one that can be prepared while compiling and
bound without a marshaller, which is the property `db.prepare("...")` has in
`node:sqlite` and which bun's `sql` has to work out again at run time on every
call. A substitution cannot become part of the text, so an injection is
unwritable rather than discouraged. `api::pg::template_sql` is the one place
the statement is built, and the checker and the builder both call it, so the
two cannot disagree about which text a row's names came from.

The text is a constant, so the statement is prepared once for the whole
program. `ts_pg_prepare_cached` keeps it on the connection under the interned
literal's own address, which is one pointer per distinct query and a handful of
compares against a round trip of 18.3 microseconds. Preparing per execution
would be postgres's parse and plan per execution, and it put 190 microseconds
of planning into the `SELECT` this was measured on. Measured, a loop of
templates is 16.9 microseconds a row against 16.9 for the same query through
`prepare`, and 22.3 is what bun costs for it.

That cache is what breaks the ownership cycle, and it does it by giving the
count up: a cached statement does not count its connection, and the
connection's own drop finalises what it cached. Nothing can hold one past its
connection because a template hands back rows rather than a statement. The
consequence for the emitted code is that nothing in it holds the connection
across the query on its own, so the lowering reads the connection again at the
end of the row walk, which post-dominates it; Perceus makes that a move rather
than a count and it emits nothing. Without it, liveness released the socket
straight after the statement was fetched from the cache, and every program
whose last use of a connection was a query was a use-after-free.

`await` on a query works and answers the same rows, because `await` of
something that is not a promise is the value, which JavaScript already says.
A program written against bun's asynchronous shape compiles here unchanged.

### `sql(obj)` and `sql(array)` are bun's fragments, and the array is better here

Two places the statement still has to say something about a substitution, and
both keep the property that what the program wrote goes over as a parameter:

    db`INSERT INTO users ${db(user)}`     (id, name) VALUES ($1, $2)
    db`UPDATE users SET ${db(patch)}`     name = $1, age = $2
    db`... WHERE id IN ${db(xs)}`         ... WHERE id = ANY($1)
    db`... WHERE id NOT IN ${db(xs)}`     ... WHERE id <> ALL($1)

The object's properties are known while compiling, so the columns are, and the
text is still a constant. Which of the first two it is comes from the word the
preceding text ended on, `SET` or not, which is how bun reads it too
(`api::pg::tail_keyword`).

The array is one parameter rather than an expansion, and that is the half this
does better. bun writes `IN ($1, $2, $3)`, whose text grows with the array: a
different statement for every length, a plan for every length, and a prepared
statement for none of them. `= ANY($1)` is one statement whatever the array
holds, so the query keeps the cache above. The `IN` the program wrote is taken
back off the text, which is the one place a fragment edits what was written.
An array anywhere else is refused by name, because `${db(xs)}` in a value
position says nothing about what it means, and the refusal points at `runMany`
for the bulk insert it is usually reaching for.

### `prepare`, and the five members of a statement

`db.prepare(text)` is `Parse` and `Describe` in one round trip, so the
parameter and result types are known before the first `Bind`, and what it
answers is a `SQLStatement` carrying its row type. It takes a string built at
run time, which is what bun's `sql.unsafe(text, params)` means, so `unsafe` has
no member of its own here: `prepare` is it under node's name.

`run(...params)` answers `{ changes }`, the count postgres puts in its
`CommandComplete` and nothing else; there is no `lastInsertRowid` because
postgres has no rowid and `RETURNING` is what a program writes instead. `get`
answers one row or `undefined`, `all` an array of rows, both the members
`node:sqlite` has under the same names. `values` answers each row as a tuple in
the statement's column order, so position 0 is a `number` and position 1 a
`string` with no narrowing. It is a member with its own result type rather than
bun's `setReturnArrays` mode, because what a statement answers is its type
here, settled where it was prepared, and a call cannot change one the program
is already compiled against. A statement whose column list nothing could read
has no arity to make a tuple from and `values` on it is refused by name
(`tests/sql/refused/values_no_columns.ts`). `runMany` is pipelining and has a
section of its own. `close` finalises the statement.

Every parameter goes over as text, always. Postgres casts it from the type it
declared for that position, which `Describe` already read; a binary parameter
would have to match that type's wire form exactly, and the saving would be a
few bytes on the way out. A `run(i, name, v)` is therefore three
`ts_pg_bind_*` calls chosen from the types at the call and nothing between
them. A value that may be absent is tested before it is bound, because the
singleton a `string | null` holds when it is absent has no header to flatten.

### `exec` and `file` are the simple query protocol

`exec(text)` is `Q` rather than `Parse`/`Bind`/`Execute`, for a text that
takes no parameters and has no plan worth keeping: it may hold several
statements, which is what a schema is written as, and `BEGIN`, `COMMIT` and
`ROLLBACK` are the same shape.

`file(path)` is bun's `sql.file`, and it reads its `.sql` while compiling,
which is where it diverges from bun's and the divergence is the point: read
here it travels inside the binary rather than beside it, postgres's own parser
checks it, and a `CREATE TABLE` in it is a table the binder knows about. `sql`
is bun's name rather than node's, so nothing obliges this to match it. The
cost is that the file has to exist at compile time, and a program is told so
where it wrote the name (`tests/sql/refused/file_missing.ts`).

### `begin` is a transaction with the rollback on a landing pad

`db.begin(tx => { ... })` runs the body in a transaction, commits where it
returns and rolls back where it throws. The rollback is a landing pad the
lowering pushes around the call, which is why it is a member and not three
`exec`s somebody remembers to write: a transaction that does not roll back on
the way out is worse than none.

The pad takes the exception and rethrows it rather than branching into the
enclosing one. A landing pad is entered by the unwinder and never by a branch,
so jumping into an outer pad is IR the verifier refuses (`bb86: is both a
landing pad and an ordinary branch target`). `using`'s disposal has the same
shape for the same reason: catch, clean up, throw what was caught, and the
ordinary route reaches the same handler. [unwinding.md](unwinding.md) is the
mechanism.

`begin` answers nothing where bun's answers what the body answered, and a rule
in `ret_rule_on` (`crates/ferrits/src/infer/call.rs`) is what settles that. A
callback whose declared result is `void` is deliberately left unhinted so a
`from` rule can read what the body really returned; a callback that is hinted
has its result imposed on the body. A transaction wants both halves and can
have one. The parameter is the half worth having, because without it `tx` is a
parameter nothing can infer, so the result goes and a body that computes
something assigns it to what it closed over. A `return 3` inside the body is
refused as `this function returns void`.

The callback takes a `SQLConnection`, pinned for the whole body, for the
reason under the pool below. `tx.begin(...)` inside one is
`SQLConnection.prototype.begin`, which is declared and not built: a `BEGIN`
inside a transaction is not a second transaction in postgres, and what bun
answers for one is a `SAVEPOINT` and a `ROLLBACK TO`, which is a different
lowering. Declared rather than absent, so a program that writes it is told
which member is missing (`tests/sql/refused/nested_transaction.ts`).

### `reserve` and `release` are `begin` unscoped

`pool.reserve()` answers one `SQLConnection` held until the program gives it
back with `release()`. Every member of the pool is on a connection under the
same name and without the borrow, so a query written on one runs on that
connection. A connection `reserve` handed out and nobody released stays out of
the pool until the pool closes. There is no finaliser here that runs at the
end of a scope, and the count is no help: the pool holds one reference and a
statement prepared on the connection holds another, so a drop to any particular
number says nothing about whether the program let go. `begin` is the scoped
form and releases on both ways out, and it is what a program should reach for.

### `copy` is the fastest thing here and takes no parameters at all

`db.copy("t", ["a", "b"], rows)` is `COPY t (a, b) FROM STDIN` with the rows
streamed behind it: 0.27 microseconds a row against `runMany`'s 1.9 and bun's
6.6, and it beats libpq's own `PQputCopyData` at 0.32. bun has no `COPY` at
all, so 0.27 against 6.6 is what a bulk load costs in each. No `Bind`, no plan
and no round trip a row, because the server reads a stream and puts it straight
into the table's pages.

The table and the columns are written out at the call, and that is not
tidiness. A `COPY` takes no parameters, so a name that came from a value would
go into the statement itself, which is the injection every other member of this
surface makes unwritable. Both are literals or it is a compile error naming
which. The rows are the array of tuples `runMany` takes, for the same reason.
The text format rather than the binary one: binary would save the digits and
cost a table of every type postgres has, which is the same trade the result
format made and lands the other way here, because what is being written is
what postgres would have printed anyway. Tabs, newlines and backslashes are
escaped and an absent value is `\N`, all of which round-trip.

### `listen` and `unlisten`, which no query answers

`pool.listen(channel, cb)` and `pool.unlisten(channel)`. Postgres sends a
`NotificationResponse` down a session that asked for one, at any time and
outside any answer, so what receives it is the event loop and not a query.
`NOTIFY` needs nothing of its own: it is an `exec`.

One connection carries every channel, which is what a session is for: `LISTEN`
is per session and postgres delivers every channel's notifications down the one
it was asked on. It comes out of the pool for good, because the loop reads that
descriptor and a query on it would be two readers of one socket, so `max` has
to leave room for it. A pool of one that listens has none left for a query, and
the refusal says so by name, telling a listener from a query that never
ended. The last `unlisten` takes the descriptor off the loop and gives the
connection back, which is what lets a program that has stopped listening exit
at all: a watched descriptor is work the loop counts.

The channel is a value where `copy`'s table name is a literal. `write_ident`
quotes it as postgres reads an identifier, doubling an embedded quote, and that
is a total escape rather than a careful one: there is nothing a name could
carry that would leave the identifier and reach the statement. Probed with
`weird "name"; DROP TABLE people` as a channel, which is delivered and leaves
the table alone. `copy` still wants literals because its columns have to line
up with a tuple type, which is compile-time knowledge; a channel is a string
key and nothing more.

A notification is captured where it is seen and delivered from the loop, and
both places matter. `NotificationResponse` can turn up in the middle of any
read, so `next_useful` takes it out of the stream wherever it appears and
copies it out of the read buffer immediately, because that buffer is compacted
by `fill` and grown by the pool thread while a notification is still queued.
It is handed over only from the loop, because a callback that ran inside a
query's read loop would be the program re-entered mid-statement. The queue is
taken before it is walked, so a callback that listens or unlistens changes what
happens next rather than what is happening now.

The read the loop does is not the read a query does. `conn_read` spins on the
record layer's want-read, which is right for a blocking descriptor and wrong
for a watched one: the loop said it was readable once, and a TLS record that is
not finished is a wait for the next time it says so. So the listening
connection's descriptor is non-blocking while it is watched, `conn_read_nb`
answers "nothing yet" instead of spinning, and the framing walk keeps a partial
message in the buffer until the next event. Closing the pool takes the
registration off the loop first and puts the descriptor back to blocking
before anything writes the `Terminate` to it; a registration left behind held
the poller on a descriptor it would never hear from again, and the program sat
in `epoll_wait` with no work left. `pool.close()` on the line after a `NOTIFY`
stops listening before the notification arrives, because the loop runs when the
body returns; that is the specification and not a bug, and `tests/sql/hello.ts`
closes from inside the callback instead.

## What it costs, in one table

`benchmarks/postgres/run.sh` starts its own postgres in docker, loads the
hundred thousand rows above and prints this. Every column inserts the same rows
inside one transaction and computes the same check value, which is what says
they did the same work; every timing is a `--release` build. Taken on the final
state, with the pool at its default of one, the binder, the pin carrying types,
`values`, `LISTEN` and the `Date` decoding all in:

    engine      select all  point get     insert  pipelined       copy
                    ns/row     us/row     us/row     us/row     us/row
    floor               90          -          -          -          -
    libpq               94       17.8       12.5        1.9       0.28
    ferrits              90       15.8       11.8        1.7       0.24
    bun                116       20.9       17.9        6.1          -

The same table taken earlier, before the pool existed, read `floor 91, libpq
100, ferrits 101, bun 124` in the first column and `13.1, 1.9, 0.27` for
ferrits's last three, which are the figures `AGENTS.md` and `tests/sql/hello.ts`
quote. The read column is at the floor, so what the pool's borrow added to a
row is below what this can measure, which is what a bit test and a branch
should be; `tests/sql/hello.ts` produced byte-identical output under the
binary before the pool and the one after. The read number is not going to
improve, because 92 of the 98 belongs to postgres and the socket, and the
prediction made before any of it was written was "between 91 and 127". The
`select all` column is a table `psql` made, which no `CREATE TABLE` in the
program describes, so it is the five-member cell and a laid-out record by the
column list alone; the binder's own numbers are below.

## The row is laid out here, and the format is chosen per column

A `SELECT` whose column list is written out is a record the compiler laid out,
with each field at an offset it chose and each read one `ts_pg_col_*` picked
while compiling. A statement whose text the compiler cannot read is not
refused: it answers a hash table with the same cells, which is what every other
postgres client answers for every statement. The cell where nothing narrowed it
is the same five-member union `node:sqlite` has, `null | number | boolean |
string | Uint8Array`, which is deliberate: two surfaces answering different sets
for the same question would be two surfaces over one idea.

The result format is chosen per column, which is a `Bind` field rather than a
connection setting. `int2`, `int4`, `int8`, `oid`, `float4`, `float8` and
`bool` are asked for binary and decoded straight out of the socket buffer.
Everything else is asked for text, which is what postgres would have printed,
so a `numeric` and a `timestamptz` arrive as their own digits and reading a row
needs no table of every type postgres has. A column narrowed to a `Date` is the
one exception and is under the binder.

A field of the current row is a pointer into the read buffer. That is what
makes a read a load rather than a copy, and it is why nothing may hold one
across a step: the compaction in `fill` moves what has not been read yet, and
the row before this one is not that.

`ts_pg_pin_columns` holds the compiler's prediction against what postgres
named and typed in its `RowDescription`, once per statement however many times
the emitted pin is reached. It exists for the reason `ts_sqlite_pin_columns`
does: every read after it is positional, and a prediction that was wrong would
put one column's value under another column's name. A query prepared inside the
runtime's own cache is pinned the same way. Measured, interleaved, minimum of
three runs of two thousand point queries: the template loop is 15.0
microseconds a query and the same query through `prepare` is 15.0, against a
round trip of about fifteen on this machine. The two small arrays the emitted
code builds to carry the names and the tags therefore cost nothing that can be
measured against a round trip.

## Pipelining is `runMany`, and the API question answered itself

`stmt.runMany(rows)` takes an array of tuples and nothing else. Every `Bind`
and `Execute` goes out before any answer is read, and what comes back is
`{ changes }` for the whole batch. It is 1.9 microseconds a row against 13.1
for the same inserts one round trip at a time and 6.6 for bun's fastest
ergonomic form, and it is under libpq's own pipeline mode.

The tuple is the decision. A `(string | number)[][]` does not say which
parameter is which type, so binding one would be a tag test per parameter per
row, which is the dispatch this whole boundary exists to remove; a tuple says
it, so the binds are the same straight line `run` emits. An array of anything
else is a compile error naming what was written and what it wanted, and
`[[1, "a"], [2, "b"]]` written out is a tuple array, as is an
`Array<[number, string]>` annotation on the variable holding them.

Two shapes were rejected before that one. A pipeline scope,
`db.pipeline(() => { for (...) ins.run(...) })`, has to answer something from
a `run` whose answer has not arrived. Lying about a return value is not
something this compiler does, and refusing a `run` whose result is used is
checkable syntactically but not through a function the scope calls, which is
the same escape `crates/ferrits/src/infer/sql.rs` drops a database for.
Auto-pipelining, deferring the `Sync` whenever a `run`'s result is discarded,
is the fastest of the three and surfaces the error from statement *n* at
statement *n+k*. Neither is worth what it costs when one member says the same
thing exactly.

The batch is a thousand statements for one that answers no rows and 256 for
one that does, because neither side may block on the other: with nothing read,
the server's socket send buffer fills, then ours, and both stop. A
`BindComplete` and a `CommandComplete` are about 25 bytes, so a thousand is 25
KB; a `RETURNING` row of a hundred bytes is four times that a statement. That
bound is worth more than the arithmetic says. At 256 it measured 2.63
microseconds a row and at 1024 it measured 1.93, where a `Sync` every 256
against every 1024 is 390 round trips against 98 and predicts a tenth of that
difference. Whatever the rest is, it is not the round trips, and the number is
the number.

## TLS, and `sslmode` means what libpq means by it

One 8-byte `SSLRequest` before anything else, a single byte back, and then the
whole protocol inside the record layer `runtime/tls.c` already had.
`tsi_tls_client` is the client half `runtime/http.c` uses for a descriptor it
owns itself, which is what postgres is: it drives its own readiness and speaks
its own protocol underneath. [crypto.md](crypto.md) is the record layer.

    ?sslmode=disable        no record layer at all
    ?sslmode=prefer         ask, and carry on without it; the default
    ?sslmode=require        insist on it, and check no certificate
    ?sslmode=verify-full    and authenticate the server

Those are libpq's meanings and not this project's preference. `require`
encrypting without authenticating looks like a mistake and is what postgres's
own documentation says the word means; a client that meant something safer by
it would be a trap laid for everybody who has read that documentation. Each was
run against a postgres with a self-signed certificate: `prefer` and `require`
negotiate TLS 1.3, `verify-full` refuses with `CERTIFICATE_VERIFY_FAILED`,
`require` against a server with `ssl` off refuses by name, and `prefer` against
the same server carries on in the clear. `runtime/pg.c` also accepts libpq's
other two words: `allow` is read as `prefer`, and `verify-ca` is read as
`verify-full`, which is stricter than libpq's `verify-ca` and is the one place
the mapping is not libpq's own. Any other word is refused naming the six.

The listening connection's non-blocking read has a record-layer branch, and it
is written and not measured: the probes talk to a postgres with no TLS, and no
machine this was built on had a server with a certificate and `LISTEN` on it
together.

## A query suspends in a body that can and blocks in one that cannot

The program's own `await` is not where the suspension goes. The lowering
suspends the enclosing body itself, so the code after the round trip is the
same emitted straight line it always was, in the same function, with the rows
laid out exactly as before:

    if !b.body.is_async {  ts_pg_execute        }   // blocks on its caller
    else                {  await ts_pg_execute_async  }   // yields the loop

One expression, two shapes, and the program writes neither. A query in an
`async` function yields; the same query in a script blocks, which is what a
script wants and what `node:sqlite` does throughout. No type changes, so
``await sql`...` `` and ``for (const r of sql`...`)`` both still mean what
they did. [concurrency.md](concurrency.md) is what an `async` body is.

The pool thread does bytes and nothing else. It may not build a row, because
the allocator and the counts belong to the loop thread, so `pg_run` writes the
buffer out and reads until a whole `ReadyForQuery` has arrived, walking the
framing and reading nothing that a message says. Then the emitted `ts_pg_step`
loop runs on the loop thread over bytes that are already there. It throws
nothing and allocates nothing but a `realloc`, which is the C allocator rather
than this one.

Measured: a 200-millisecond `pg_sleep` awaited in an `async` body lets a
ten-millisecond timer through and the same query in a script lets none through,
which is the whole question asked directly. What suspending costs a fast query
is inside the noise on this machine: 16.8 microseconds blocking against 17.9
suspending on a quiet run, so it is at most about one on a round trip of
seventeen.

One connection is one conversation. A second query while one is in flight has
nowhere for its rows to go, which is the protocol's rule rather than this
client's and is what libpq says too. The pool is the answer to two of them.

## The pool, and the second type it needed

`Ty::Sql` is the connections a program's queries share and `Ty::SqlConn` is one
of them, held by the program rather than by a query. A query written on the
pool borrows a connection for exactly as long as its conversation lasts; one
written on a connection uses the connection it was written on. Which of the two
a query is written on is a type rather than a flag, so the compiler emits one
shape or the other and never tests at run time. Both are spellable in an
annotation, which they have to be: a server hands its pool to the function that
answers a request, and a transaction body written as a named function declares
the connection it is given.

Measured, four two-hundred-millisecond queries awaited together:

    max 1   4 rounds
    max 2   2 rounds
    max 4   1 round

and none of them refused. A server whose request handlers are coroutines used
to get `this connection already has a query in flight` on the second concurrent
request; it now gets a second connection, and past `max` it gets a wait.

The second type is what `begin` needed, not a convenience. A transaction is
several statements that have to reach the same session, so it cannot be a query
that borrows and gives back per statement: it has to pin one connection for its
whole body while the pool goes on handing the others out. The callback
therefore takes a `SQLConnection`, and `reserve()` answers the same thing
unscoped.

### Acquire and release are in C, and the release is what forced that

A landing pad around every query would have been the obvious place and is the
wrong one. It cannot see the throw from inside C, and it would have paid for a
pad on every query to release something the runtime already knew how to
release. The release has to happen where the query throws as well, and
`runtime/pg.c` is the only thing that knows where a conversation ends: the
`ReadyForQuery` that `ts_pg_step` walks to, and `fail_error` before it throws.
Both release, so the emitted code never owns a connection and there is nothing
to leak on the error path. Measured directly, because it is the failure this
would have had: five failing `exec`s in a row against a pool of three, then a
query. Without the release in `fail_error` the fourth would have found nothing
free; with it the query after them answers. The same for five statements that
will not prepare.

`begin` is the one exception and it has to be: a transaction ends where the
program's own body does, so its release is emitted, on the normal way out and
on the landing pad that already existed for the `ROLLBACK`.

C that throws in the middle has to read into the stack and allocate after.
`ts_pg_prepare` once built its statement and then read the reply, and the reply
to a statement that will not parse is an `ErrorResponse` that throws, so every
query naming a column the table has not got leaked 1,432 bytes. Nothing here
unwinds C. `just sanitize` does not reach this file, because the gate has no
postgres; the probes have to be run under `--sanitize` by hand.

### The statement cache is a connection's, not the pool's

That is the decision that makes a template concurrent. `ts_pg_query` takes a
free connection and answers that connection's cached statement, so two
coroutines running the same template hold two connections and find two
cursors. A pool-wide cache would have handed both the same one, and the second
would have walked the first's rows: the bound parameters, the cell table and
the `running` flag are all the statement's own.

### A `prepare` on the pool is a plan, and its `Parse` rides in the `Bind`'s flush

`pool.prepare(text)` cannot pin a connection, or a pool of one would have no
socket left for anything else after the first `prepare`. So what it answers is
a plan: it borrows a connection per query and is on none between them.
Postgres names a prepared statement per session, so a plan has to be `Parse`d
on each connection it lands on. That `Parse` goes into the same flush as the
`Bind` that needs it, so it costs its own bytes and never a round trip, and the
types came back from the `Describe` the first connection answered. `parsed` is
a `uint64_t` of which slots have seen it, which is what bounds `max` at 64:
"which connections has this statement been parsed on" is a word rather than a
table. bun defaults to ten and libpq applications run tens.

The bit comes back off where the conversation aborts, and that is not belt and
braces: a `Parse` shares the implicit transaction of the statement that failed,
so postgres rolls it back, and a second `Parse` of a name that did survive is
`42P05 prepared statement already exists`. `parsed_now` on the connection is
which of the two happened.

### The wait is two calls and a loop, and a script does not wait at all

`ts_pg_pool_ready` is a load and a compare, and only a body that finds every
connection busy calls `ts_pg_pool_wait` and suspends. So the common path in an
`async` body is one test, and the table above says it costs nothing. The wait
happens last before the write, so nothing suspends between the test and the
borrow.

The loop is not caution. A release settles the promise of whoever has waited
longest, and a settle is a microtask rather than a resumption, so between it
and the woken body's own acquire a query that was never waiting may take the
connection. What a woken body does is ask again; the thief releases in its
turn, which settles the next head, so no wake is lost and there is no
deadlock. One waiter per release rather than a broadcast.

A script cannot wait, and is told so by name. A body that cannot suspend has
nothing to yield to, and pumping the loop from one would run the program's own
callbacks in the middle of a statement, which is a reentrancy every other
member here refuses. So a pool with nothing free is an error naming the bound:

    max 1  this pool's one connection is busy, and one connection is one
           conversation. `new SQL(url, { max: n })` opens more, and an
           `async` body waits for a free one where a script cannot
    max n  all n of this pool's connections are busy. An `async` body waits
           for a free one and a script cannot, so this needs a larger `max`

Giving a connection back when its count falls was rejected for the reason
`reserve` can leak: the pool's own reference and a statement's are both counts
on the same object, so no particular value means "the program let go".

## Compile-time checking: syntax from postgres, names and types from a binder

Every statement a program writes on a postgres connection is parsed by
postgres's own parser while the program compiles, and what comes back for one
postgres will not take is postgres's own message at postgres's own cursor:

    SELEC id, name FROM people WHERE id = ${id}
    postgres: syntax error at or near "SELEC"

That is a whole class of error moved off the round trip that discovers it in
production, and it needs no schema, no server and no cache. A live server as
the source of truth was rejected for the reason sqlx's default is complained
about: `just reproducible` exists because a build that depends on state the
source does not pin is a build nobody else can repeat.

### `libpg_query` is 56 units and no protobuf

Postgres has no embeddable form, so what is linked is its parser and nothing
else. `libpg_query` is that parser extracted as a standalone library,
`pganalyze/libpg_query` at 17-6.1.0, and it is vendorable in the way libpq is
not: no `configure`, a `pg_config.h` checked in. Measured: 56 translation
units, 102,031 lines of C and 94,682 of headers, 6 seconds at `-O2` serially
and 1 with eight jobs, where sqlite's amalgamation is 14. `crates/pgcheck/build.rs`
compiles them with postgres's own `-fwrapv -fno-strict-aliasing`, keeps the
objects in `OUT_DIR`, and lists the units rather than globbing, because
`src/include` holds `.c` files that are tables another unit includes.

The protobuf half is not vendored at all. `pg_query_parse.c` defines
`pg_query_parse_protobuf` beside the entry point this uses, and that one
symbol is what drags in the generated `pg_query.pb-c.c` and `protobuf-c`,
fourteen megabytes of C for a function nothing here calls; a four-line stub in
`crates/pgcheck/pgcheck.c` answering an empty buffer is the whole of what
replaces them. `vendor/xxhash` is not needed either, that being the
fingerprinting. `pg_query_parse` answers a JSON tree, which `serde_json` was
already a dependency for, and every node carries a byte `location`.

It is under `crates/pgcheck/` and not `runtime/vendor/`, and that is the rule
in `AGENTS.md` about C the compiler calls. `crates/ferrits/build.rs` packs every
`.c` and `.h` under `runtime/` into the compiler binary, because `runtime/` is
what a program links. This is what the compiler links, so 9.5 MB of postgres
headers there would be nine megabytes inside every binary and every unpacked
runtime that nothing ever reads. And the compiler forbids `unsafe`, so the
calls live in a crate of their own: everything a pointer touches is in
`pgcheck.c`, and what crosses into Rust is a length, a small integer and bytes
copied into a buffer the caller owns. The release binary grew from 39.7 MB to
41.1 with the parser linked in.

What it costs a compile: `pg_query_parse` of a `SELECT` with a `WHERE` and an
`ORDER BY` is 1.85 microseconds, and of a four-column `CREATE TABLE` 2.10,
against sqlite's 1.33 to prepare and 23.4 to open a connection and apply a
three-statement schema. A program with a hundred statements in it pays two
tenths of a millisecond. The parser is opened on the first statement written
for a postgres connection, so a program with none pays nothing.

### Which statements it sees, and where each is checked

`exec` and `prepare` are read before the typecheck, where
`crates/ferrits/src/infer/sql.rs` also runs, because a syntax error is a fact about
the text and needs no type. A tagged template cannot be, and that is not an
oversight: a query's statement is `$1` where the program wrote `${x}` and
`(a, b) VALUES ($1, $2)` where it wrote `${sql(o)}`, so the text does not exist
until the substitutions have been typed. `tc_sql_template`
(`crates/ferrits/src/infer/expr.rs`) calls the same checker on the statement it
builds.

Postgres's cursor is mapped back through the quasi that holds it, which is what
makes the error point at the word rather than at the whole query.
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

The pool's name comes from the import, where `DatabaseSync`'s does not.
`crates/ferrits/src/infer/sql.rs` takes the word `DatabaseSync` on trust; this
does not, because `SQL` is a name a program might well have of its own, and
reporting postgres's opinion of somebody else's `exec("...")` would be an error
about a program that runs. So the walk reads the local names `ferrits:sql` was
imported under, which covers `import { SQL }`, a rename and `import * as pg`.
A re-export through a file of the program's own is not found, and that is the
safe direction: what is not found is not checked, which is what every
statement had before.

### The binder says nothing rather than guessing

`crates/ferrits/src/infer/pgbind.rs` resolves a statement against the `CREATE TABLE`s
the program's own source carries: its result column names, `SELECT *` and a
join included, and a cell of one member rather than five for every column whose
type that schema declares. Nine runs of twenty passes over a hundred thousand
rows, minimum, nanoseconds a row, against a floor of 90:

    SELECT *, node's hash table                180
    SELECT *, the record the binder laid out    91

    SELECT id, name, v, five-member cell         96
    SELECT id, name, v, narrowed                 92

So a `SELECT *` is half what it was and the narrowing is four nanoseconds,
which is the shape sqlite already measured, where a narrowed cell was worth 3.0
nanoseconds against a prediction of 11.5 and the names took the statement
everyone writes first from 237 to 70. The names are the prize here too, and a
bigger one: postgres names its columns in the `RowDescription`, so what was
missing was never the names at run time but the arity and the layout before the
program ran. The feature pays a program that creates what it queries and costs
nothing to one that does not.

The catalogue is every `CREATE TABLE` and every `ALTER TABLE ... ADD COLUMN`
in an `exec` or a `file`. Any other `ALTER` takes the table out of the
catalogue, because a table the binder cannot follow is one it must stop
speaking for. `DROP` is not applied, for the reason `crates/ferrits/src/infer/sql.rs`
does not apply it either: doing so in source order would make `create, query,
drop` report a table the program has, and leaving it out makes the catalogue
the union of everything created. A schema-qualified name, `public.t`, is not
followed, because `public.t` and `t` are the same table only if the search path
says so and the search path is not something the source pins. A column
declared `NOT NULL` or `PRIMARY KEY` leaves `null` out of its cell, and an
outer join anywhere in the statement puts it back for every column. That is
blunter than postgres is, and it is the rule sqlite settled on: the side that
may be absent is the one a `NOT NULL` says nothing about, and getting it wrong
is a program that reads `null` out of a type that excluded it.

Two guards decide what is in the catalogue, and the second is not the obvious
one. `CREATE TABLE IF NOT EXISTS` contributes nothing, because the table it
names may be older than the source and shaped differently, where a plain
`CREATE TABLE` against an existing one is a program that stops at its first
statement. And neither does a `CREATE TABLE` inside a `try`, which is the same
statement written the other way and is the one every program that manages its
own schema actually writes: `try { db.exec("CREATE TABLE t (...)") } catch {}`.
Measured directly: with the `try` the row is the five-member cell and `typeof
rows[0].v` answers `"string"` against a table whose `v` really is `text`, where
the same `exec` written outright would have claimed a `double precision` the
database has not got. The statement is still parsed either way; only what it
claims about the schema is dropped.

What the binder resolves is one `SELECT`, or an `INSERT`, `UPDATE` or `DELETE`
with a `RETURNING`, over a `FROM` that is tables and joins of tables. A table
the catalogue has not got, a subquery or a function in the `FROM`, a `VALUES`,
a `LATERAL`, a set operation, a `WITH`, a three-part column name, a text
holding several statements: each answers nothing, and the row stays the hash
table with the five-member cell. A postgres database is a server the program
did not make, so the catalogue is partial by construction, and a table it does
not know is never an error. The target-list rule is worth stating on its own.
A `ResTarget` this resolves is a plain column reference, a `*`, or anything at
all with an `AS`. An expression without one is refused for the whole
statement, because its name is postgres's to decide and this will not guess:
`?column?` for some, the function's own name for others, and a rule that got it
wrong would read one column's value under another column's name. `SELECT
count(*) AS n` is fine and its cell is the five-member union.

A table the source creates outright is one the compiler knows about, and there
the binder does report what postgres would. That is `column "nosuch" does not
exist`, `column reference "id" is ambiguous` across two tables in scope, and
`missing FROM-clause entry for table "z"` for a qualifier that names no
relation in the `FROM`. Each is postgres's own message at the tree's own
offset, held by `tests/sql/refused/bind_*.ts`. A query is resolved against the same
catalogue where its text is built, so `${id}` past a misspelt column is refused
the same way (`bind_template_column.ts`).

### The type mapping agrees with the wire

The mapping is from the name postgres normalised the declaration to, and it has
to agree with `runtime/pg.c`'s mapping from the OID: that file asks for binary
on seven types and text on everything else. So `int2`, `int4`, `int8`, `oid`,
`float4` and `float8` are a `number`, `bool` a `boolean`, `bytea` a
`Uint8Array`, and everything else is a `string`, which is an answer rather
than a fallback: a `numeric`, a `timestamptz` and a `uuid` really do arrive as
the digits postgres printed. An array of anything is a `string` too, `{1,2,3}`
as postgres prints it, and that one is load-bearing: reading `integer[]` as a
number is the one way this mapping could have gone wrong. A composite, a domain
and an enum are all text postgres wrote, which is what they are.

The reader is not part of the row's key, and for sqlite it had to be. A
`STRICT INTEGER` and a `STRICT REAL` are both `number` in sqlite and want
different `sqlite3_column_*` calls, so the reader had to be folded into the
layout's interning key. Postgres needs none of that: `ts_pg_col_num` switches
on the type postgres declared and reads an `int4` and a `float8` correctly
either way, so the field's own type settles which of the readers it takes and
`reader_of` is a `match` on it.

A `timestamptz`, a `timestamp` and a `date` are a `Date`. This needs the
schema, and that was the argument for waiting for the binder: the cell used to
be a union of five whose members `typeof` tells apart, and adding a `Date` to
it would have made every row's cell wider for every program. With the column's
type known while compiling the cell is one member and the conversion is free.
It is the one narrowing that changes what goes on the wire. The column is asked
for binary, so what arrives is a count of microseconds since the millennium
rather than whatever `DateStyle` would have printed: exact, no parser, and not
something a `SET` can change out from under the program. `ts_pg_pin_columns`
sets the format, because it is already where the compiler's prediction crosses
into the runtime and it runs before the first `Bind`, which is where a result
format is chosen. `timestamptz` is an instant and needs nothing said about it;
`timestamp` and `date` carry no zone at all, and reading them as UTC is the
only answer a `Date` can hold, which is written down here rather than assumed.

A `numeric` stays a `string`, and that is a decision. The digits postgres
printed are exact and a double is not, so converting one would lose precision
on the column whose whole purpose is not to;
`tests/sql/refused/numeric_is_text.ts` pins it. `uuid`, `json` and the rest
stay strings for the plainer reason that `JSON.parse(s)` is one call and a
parsed value has no static type to be.

### The prediction is held against postgres, types as well as names

What the compiler read is a claim about a database it did not make, and a
`float8` read out of a `text` column is bytes read as a double and no error at
all. So `ts_pg_pin_columns` takes the types beside the names, and a column the
schema says holds something postgres does not is a refusal naming it:

    the schema this was compiled against says `v` holds something postgres does
    not: the table in front of this program is not the one its `CREATE TABLE`
    describes

That fires, and it was reached with the shape it exists for: a `CREATE TABLE`
in a branch that runs on the first deployment and not afterwards. A column the
pin is told is a timestamp and postgres says is not stops the program the same
way. A zero in the list asks nothing, which is every column the binder could
not narrow.

### `ferrits.toml` names the schema for a database the program did not make

A postgres program normally has no `CREATE TABLE` in it at all: the server is
older than the source and was made by somebody else. Such a program gets
nothing from the catalogue above. `ferrits.toml`, the first one at or above the
entry, is where it names the schema it is checked against, and
`tests/sql/schema/main.ts` has not one `CREATE` in it and reads a `SELECT *`
as a laid-out record with a narrowed cell per column.

    [sql]
    postgres = "./schema.sql"                        # one file
    postgres = ["./001.sql", "./002.sql"]            # several, in this order
    postgres = "./migrations"                        # every `.sql` in it

`crates/ferrits/src/config.rs` is the reader and [cli.md](cli.md) is the file as a
whole. It is a file of this project's own and not a key in `tsconfig.json`,
which reverses what was first designed: `tsc` 7.0.2 takes a `"ferrits"` key
beside `compilerOptions` and exits 0 with nothing to say, which says the key is
possible. It was never ours. `AGENTS.md`'s rule for module names is the same
question one level up: a surface this project invented goes under a name it
owns, because claiming one in somebody else's namespace shadows whatever they
put there next. Two things follow from the file rather than the key. JSON has
no comments, and every key here is one whose reason matters more than its
value, naming a schema file being an assertion about a database this compiler
cannot see. And the keys accumulate, so a growing object inside somebody
else's file gets worse with each one. The `toml` crate was free while `aube`
was a dependency and is six crates now that it is not, 121 in the tree with it
and 115 without, measured by removing it and re-resolving. A hand-written TOML
subset was the other option and is the wrong one at six crates as at zero: a
reader that accepts what TOML rejects is a divergence in a file format, and a
divergence is a bug here.

There is no `extends` chain, `tsconfig.json` having one because its ecosystem
layers presets and nothing layering this. The walk goes up from the entry to
the first `ferrits.toml` and stops, and paths in it are relative to the file
that named them, which is the only reading that survives the file being
moved.
Every key is named in `KEYS`, so a misspelling is an error naming it and what it
takes instead (`tests/sql/refused/badconfig/`); a config that decides whether a
program's SQL is checked at all is the last place to accept a key and quietly
ignore it.

A directory is every `.sql` directly in it, in name order, which is what a
migrations directory is and is the one place here that reads a convention
rather than a path. So the convention is stated: the files go in as their
names sort, it does not recurse, and a `down` migration beside its `up` is a
file this applies. A project with reversible migrations names the `up`
directory or writes the list out, which is what the array form is for. Each
file is parsed on its own, so a message points at the file and the line it is
about rather than at an offset into a concatenation. That is the whole of what
this compiler knows about migrations: nothing here runs one. Applying them is a
migration tool's job, and reading them is what makes a query typed.

Naming one makes it the schema, and the two are never merged. The program's own
`CREATE TABLE` is then setup code and is read past, exactly as an `INSERT`
already is, though it is still parsed. That is a rule rather than a merge,
because a schema file usually mirrors the setup code, so merging them declares
every table twice, which for sqlite is `table t already exists` reported as the
program's own error. The same key exists for sqlite, `[sql] sqlite`, and two
keys rather than one is not tidiness: a schema is written in a dialect, and a
`CREATE TABLE` in sqlite's fed to postgres's parser is a compile error about a
program that runs.

### How it is gated

`tsc` cannot resolve `ferrits:sql` at all, so a probe importing it fails `just
types`'s first check for a reason that says nothing about this compiler, and
neither node nor bun has the surface, so `just conformance` cannot run one
either. `benchmarks/postgres/check.sh` is the gate and needs no server: every
refusal in `tests/sql/refused/` pinned to its own message, so a refusal that
stops firing fails as much as one that fires wrongly, and every program under
`tests/sql/` still compiling, which is the half that would catch a checker
that refused everything. `just pg` runs it through the gate and `just check`
and `just ready` include it. `benchmarks/postgres/run.sh` is the half that
needs docker and cannot be in the gate; `tests/sql/hello.ts` is exercised there
rather than under `tests/conformance/`, for the reason `examples/raylib/` is not.

## What is refused, and why

Each of these is a compile error naming what was written, except where it
says otherwise.

- `${sql(xs)}` anywhere but after an `IN` or a `NOT IN`: an array in a value
  position says nothing about what it means; the refusal points at `runMany`.
- `runMany` over anything but an array of tuples: a `(string | number)[][]`
  would be a tag test per parameter per row.
- `copy` with a table name or a column list that is not a literal: a `COPY`
  takes no parameters, so a name from a value would go into the statement.
- `values` on a statement whose column list nothing could read: a tuple needs
  an arity.
- A computed `max`, a spread or an unknown option to `new SQL`: the pool's
  size is a constant the compiler folds. A `max` above 64 is refused when the
  pool is constructed, the parsed-on bitmask being one word.
- `SQLConnection.prototype.begin` is `Todo`: a nested transaction is a
  `SAVEPOINT`, a different lowering.
- `setReturnArrays` and `unsafe` are undeclared: the first is a mode that
  would change a type the program is compiled against, and `values` is the
  member that answers it; the second is `prepare` under node's name.
- A `.sql` named by `file` or `ferrits.toml` that is not there at compile
  time.
- A syntax error postgres would report, at postgres's cursor mapped back to
  the source; and, for a table the source creates outright, a column that does
  not exist, an ambiguous reference or a missing `FROM` entry.
- A result column whose type the binder could not read reached as anything
  but the five-member cell; a `numeric` reached as a `Date`.
- MD5 authentication, at run time: broken and not the default since postgres
  14.
- A pool with nothing free, in a script, at run time: a body that cannot
  suspend has nothing to yield to.
- A schema the pin finds postgres disagrees with, at run time: the table in
  front of the program is not the one its `CREATE TABLE` describes.

## What is left

`SQLConnection.prototype.begin` is declared and not built. bun answers a
`SAVEPOINT` and a `ROLLBACK TO` for a nested `begin`, which is a different
lowering from the outer one, and nothing has needed it yet.

Arrays as arrays. An `integer[]` is the text postgres printed, and the binder
reads it as a `string` on purpose, because the type mapping has to agree with
the format `runtime/pg.c` asks for and asking an array for binary means a
decoder per element type. A `number[]` out of one is the next richer decoding
and has the same shape as the `Date`: a tag the pin understands and a reader
beside it.

`LISTEN` under TLS is written and not measured. `conn_read_nb`'s record-layer
branch answers "nothing yet" where `conn_read` would spin, so the shape is
right and the branch is one read call, but no probe has run it.

A connection string as an opt-in schema source is not built and is not the
default. `ferrits.toml`'s `.sql` files answer the case a live server would
have, and a build that depends on a server is a build nobody else can repeat.
