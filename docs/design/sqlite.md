# SQLite, and SQL checked while compiling

`node:sqlite`, over the amalgamation node itself bundles, and the one place a
database driver meets this project's argument. The surface is node's and the
row is not. A `SELECT` whose column list is known before the program runs
answers a record the compiler laid out, so reading a column is a load at an
offset. Node walks `sqlite3_column_name` and hashes a key per cell. The
second half of the area is what makes the column list known for every
statement rather than the ones a token walk can read. **Every statement a
program writes out is prepared by sqlite while the program compiles, against
the schema the program's own `CREATE TABLE` carries**, by the same sqlite the
program will link. A wrong table, a wrong column, a syntax error and an
ambiguous column are compile errors carrying sqlite's own message and the byte
it points at. Every statement that prepares has its column names, `SELECT *`
and a join included. And a column of a `STRICT` table is read at the type
sqlite guarantees, with no tag and no box.

`runtime/sqlite.c` is the C, `crates/ferrits/src/api/sqlite.rs` the table,
`crates/ferrits/src/build/lower/sqlite.rs` the emitted binds and column reads,
`crates/ferrits/src/infer/sql.rs` the pass that prepares statements while
compiling, and `crates/sqlcheck/` the sqlite it prepares them with. Postgres is
the same argument over a wire protocol and has its own document,
[postgres.md](postgres.md).

## A row is a layout, pinned once at `prepare`

`db.prepare("SELECT id, name FROM t")` has its arity and its names in the
source, so `result_columns` in `crates/ferrits/src/api/sqlite.rs` reads them,
the row becomes a record the compiler laid out, and `all` is a straight line of
`sqlite3_column_*` calls into stores at known offsets. Nothing in
`runtime/sqlite.c` ever sees a row as a row: what is C there is opening a
connection, stepping a statement and turning one column of one row into a
value the runtime owns. Node builds the same row by walking
`sqlite3_column_name` and hashing a key per cell, which is 371 of the 424
nanoseconds a row costs there.

The token walk is deliberately narrow, and the narrowness is the safety
argument. What it accepts is a plain `SELECT` whose every result is either an
aliased expression or a bare column reference, which is what nearly every
statement a program writes out is. A `*`, a compound `SELECT`, a CTE, a bare
expression whose name would be sqlite's own rendering of the source text, or a
doubled quote inside a quoted identifier answers `None`, and the statement
takes the fallback below. Nothing is guessed, because guessing wrong would be a
column read under the wrong name.

**The prediction is pinned at `prepare`.** `ts_sqlite_pin_columns` asks sqlite
whether it agrees about the arity and every name, once per statement and never
per row. It has to: every read after it is positional, so a column list this
compiler read wrongly would put one column's value under another column's
name, silently. A prediction that was wrong stops the program there.

Over a hundred thousand rows in `:memory:`, ns per row, against the C
underneath all of them, from `benchmarks/sqlite/run.sh` on this machine:

```
                       insert   point get   select all
    C, this amalgamation   184        165           27
    ferrits                 156        187           47
    node 26.8.1            398        581          424
    bun 1.4.0              374        650          137
```

The insert row is faster than the C beside it because the C builds its string
with `snprintf` and this builds it with `+`; the other two are slower than C
because C reads two columns into two locals and builds no object at all, which
is 22 and 20 nanoseconds of record and boxed double a row. Against the two
engines that do build one, `select all` is 2.9 times bun and 9 times node. The
`get` column is where a schema does not show: almost all of the 40 nanoseconds
between this compiler and C on a point `get` is bind and step, so the cell is
an `all` and an `iterate` question.

## Node's record is the fallback, and it is written second on purpose

A statement whose text cannot be read, and whose database carries no schema
the pass below can apply, answers node's own type: `Record<string,
SQLOutputValue>`, a hash table with the same cells emitted into it and a
`sqlite3_column_name` per cell. It is the loop node runs for every statement,
and the laid-out row is the claim while this is the fallback. `row_of` asks
three questions in order: sqlite's own answer where the program carries a
schema, then the token walk, then the record. A program that writes `SELECT *`
against a file on disk with no schema is not refused; it gets the same members
over a hash table and prints what node prints.

## `iterate` is the statement, walked

`iterate` is its own type, `Ty::RowIter`, carrying the row, so a `for...of`
over one steps sqlite where the loop consumes it and a `break` leaves the rest
of the result unread. The rows are built the same way `all` builds them, which
is what keeps the lazy half as fast as the eager one. A walk abandoned part way
is the one case that owes a reset, and `ts_sqlite_begin` pays it only there: a
field read and a predicted branch, where both the reset and
`sqlite3_clear_bindings` used to be a sqlite call on every `run`. The bindings
are cleared only where a call writes fewer parameters than the text has, node
answering `null` for an unbound one rather than what the call before left
there.

## Binds, and named parameters

The types of what a program binds are known where it binds them, so
`stmt.run(i, name, v)` is three `sqlite3_bind_*` calls and nothing between
them, where node reaches a marshaller that asks each value what it is. Every
text and blob bind is `SQLITE_TRANSIENT`. Static would hand sqlite a pointer it
reads until the statement resets, and what is bound is a `TsString` whose count
belongs to the caller and is released at the end of the statement that bound
it. Nothing here could hold it longer, so the saving is not available. `just
rc` and `just sanitize` are the gates that would have found the use after free,
not `cargo build`.

A named parameter is resolved by name and the rest fill what is left. Node
takes `$a` and `a` for the same parameter, the bare spelling being what a
program writes because `$` and `:` need quoting in an object key; sqlite knows
only the prefixed form, so the bare one is tried under each of `$`, `:` and
`@`. What follows the object binds to the parameters sqlite gave *no* name to,
in order: `SELECT ?, $n` with `({ n: 5 }, 7)` puts the 7 in the `?`.
`setAllowBareNamedParameters` and `setAllowUnknownNamedParameters` are the two
flags node has over this and both are built.

## A callback goes through sqlite's own slot

`function`, `aggregate` and `setAuthorizer` hand sqlite a TypeScript closure,
and no trampoline is needed because sqlite has a slot for one.
`sqlite3_create_function_v2` takes a `void *` of its own and
`sqlite3_user_data` gives it back, so what sqlite calls is a C function in
`runtime/sqlite.c` and that function looks the closure up. Every argument and
every answer is the same five-shape cell, which is a pointer at the ABI either
way, so the call is a switch on arity and nothing else. That slot is the whole
difference between this and `ffi.registerCallback`, which hands a bare address
to a library with nowhere to put one and needs a thunk per signature written
while compiling ([ffi.md](ffi.md)).

The cell encoding is handed over once, the way `unknown`'s is. sqlite calls
the closure, so a value has to be built where there is no emitted code to
build one, and a sum's tags are `ty::sum_slots`'s and vary with the member
list; `Flag::SQLCELL` on the two registering helpers in
`crates/ferrits/src/rt/sqlite.rs` is what makes a program that registers a
callback pay for the handover and every other program not. The callback's
arity is what the registration declares, so neither member is a signature in
the table: `tc_sqlite_function` reads the parameter list where node reads
`fn.length`.

An aggregate's accumulator is the program's own type. Node's
`AggregateOptions<T>` infers `T` from `start` and `tc_sqlite_aggregate` reads
the same thing, which is what makes `(acc, v) => acc + v` compile at all: a
column value in its place would refuse the addition and so refuse every
aggregate anyone writes. It crosses into sqlite as one machine word, a double
where it is a number and a pointer otherwise, which is why the step has two
switches rather than one. `tsc` needs the type argument written, node's first
overload taking `T` as the whole of `SQLInputValue`.

Inside a callback, the message is taken before the reset. `sqlite3_reset`
clears the connection's error state, so `sqlite3_errmsg` read after it answers
"not an error" about a statement that plainly had one, and every failure
inside a registered callback surfaced under that name until `ts_sqlite_step`
copied the message out first.

Three ways to get a count wrong were found here by a gate and none by
`cargo build`. `ts_obj_dup` on a `start: ""` reads the eight bytes before an
interned literal, which is a global with no allocator header: the counting pair
belongs to the type and `rc::counting_ops` is where it is written. `elem_ops`
for a `number` answers a table whose pair is null, and calling through it is a
jump to zero rather than the no-op it reads as. And `*(void **)&bits` on a
`uint64_t` is a strict-aliasing violation that behaved at `-O1` and did not at
`-O3`. `just sanitize` named the first in one run.

## The cell is a union of five, and which of `number` and `bigint` is a run-time question

A column holds node's `SQLOutputValue`, which is `null | number | bigint |
string | Uint8Array`. It is a union rather than an `unknown` because two of the
five are outside the six shapes an `unknown` names: an `INTEGER` too large for
a double comes back as a `bigint` and a `BLOB` as a `Uint8Array`, and neither
is something `JSON.parse` could have produced. `ty::sum_slots` gives
the five distinct tags and the tag is three bits of the pointer, so narrowing
one with `typeof` is the same mask and compare every other union here is. What
a cell holds is the one thing sqlite decides at run time, so that stays a
switch. It is `sqlite3_column_type` and then the one reader its answer names,
five arms emitted at the call. The value goes into the union under the tag the
compiler chose, rather than into a box that carries its own type for ever.

`setReadBigInts` is a call a program makes after the type is settled, which is
exactly why the union names both `number` and `bigint`. The flag is read once
per `get` or `all` and tested per integer cell, a perfectly predicted branch;
reading it per cell was the first shape and is the same branch in a worse
place.

## A row has no prototype, and the layout says so

`Shape::null_proto` is part of the interning key, as `iface` already was, so a
`SELECT`'s row and an object literal a program wrote with the same fields are
two layouts rather than one. Without that the second would print `[Object:
null prototype]` in front of something nothing gave one. The marker is the
brace and not a prefix, which is what node makes it. `ts_ins_pre` leaves
pending text that is joined with the entry after it, and at the top level of a
`console.log` there is no entry to join with. So the marker was written for a
row inside an array and dropped for one on its own, until that was fixed.

`run`'s `{ changes, lastInsertRowid }` is an ordinary object, because node's
`run` answers one where its `get` answers one without a prototype; that is
node's inconsistency and shows in the first `console.log` of either. It is not
in `api::record` at all, that table being what lets the *runtime* build a
record and nothing in the runtime building this one: `run` is on the hot path
and its two fields are two stores the emitter writes. `columns()` goes the
other way and is the one member the runtime builds, because it is metadata,
read once, where a loop in C is smaller than five emitted calls a column.

## The session extension, `serialize` and `backup`

A session holds the connection, sqlite keeping a bare pointer to it, and
`changeset`, `patchset` and `applyChangeset` are the members over it.
`serialize` copies out of sqlite's allocator and `deserialize` copies into it
under `FREEONCLOSE`, so the array a program holds is its own the moment either
returns. `backup` is the one member that leaves the calling thread: a page at a
time on the pool, because a whole-database copy on the loop would hold every
socket for as long as it took, and `SQLITE_THREADSAFE=2` is what allows a
connection to be touched from the pool thread. The authorizer is held on the
connection for the same reason a session is, sqlite keeping a bare pointer and
the program possibly having let go of the lambda.

## The library, and the one file its defines are written in

`runtime/vendor/sqlite/` is SQLite 3.53.4, the version node 26.10.0 bundles,
which is what makes a program's answers node's by construction rather than by
chasing a release's worth of behaviour changes. The define set is node's own,
read off `PRAGMA compile_options` through `node:sqlite` rather than copied from
anyone's build file, with two departures. `SQLITE_THREADSAFE=2` where node has 1. A connection here belongs to one thread
by construction, so the mutex node takes on every entry point guards nothing,
and taking it out is 47 ns a row to 27 on `select all`. Not 0, which is another
8% on insert and leaves sqlite's own statics unguarded the moment a helper runs
on the pool. And
`SQLITE_ENABLE_UPDATE_DELETE_LIMIT`, which node lacks and which is a surface
exceeding node's rather than a divergence; no example may use it. The speed
half the tuning lists recommend was measured and moves nothing at either
threading level. `runtime/vendor/NOTICE` carries the table, the comparison
against the machine's shared `libsqlite3` and against libsql, and what the
amalgamation costs the runtime archive and the compiler binary.

A define that changes a vendored header has to reach every unit that includes
it. Half of sqlite's set decides what `sqlite3.h` *declares* rather than what
`sqlite3.c` compiles. Without `SQLITE_ENABLE_SESSION` there is no
`sqlite3_session` type and `runtime/sqlite.c` does not build. Without
`SQLITE_ENABLE_COLUMN_METADATA` there is no `sqlite3_column_origin_name`, and
what the linker reports is that the bitcode archive it fell through to has an
unrecognised format. So the list is written once, in `sqlite_defines.rs`
beside `Cargo.toml`, and included rather than imported, because a build script
cannot read a `const` out of the crate it builds. The compiler's
`crates/ferrits/src/runtime/units.rs` includes it for the amalgamation and for
`runtime/sqlite.c`, `crates/sqlcheck/build.rs` includes it for the copy
compiled into the compiler, `just abi` compiles against it, and the gate's
benchmark runner and `benchmarks/sqlite/run.sh` read the list out of the file
as text. The benchmark carried a fourth hand-written copy of the list until the
compile-time check moved it here.

## The schema comes from the program, and only where the program makes the database

sqlx connects to a live database at compile time, sends the query to the
server, reads back the parameter types and the result columns, and caches the
answer in a `.sqlx` directory so a build with no database still type checks.
Neither half is needed here. sqlite is linked into the compiler, so there is no
server to reach and no credentials to hold; and the schema is the program's
own `CREATE TABLE`, which is the one source that cannot be stale, because the
program creates the database it then queries. There is no cache: a schema in
the source tree is the answer at its source, and the compiler applies it and
prepares against it every time, at the microseconds measured below.

`check_sql` in `crates/ferrits/src/infer/sql.rs` runs before the typecheck
rather than inside it, because `prepare`'s result *is* its row, so the schema
has to be whole before the first one is typed, and the `exec` that creates a
table is regularly in another file or below the query in the same one. It
walks every file whose source contains `DatabaseSync`, finds each `const db =
new DatabaseSync(...)`, and records every `db.member(...)` on that binding.

**One connection per database, not one schema per program.** Two
`DatabaseSync`es in a program are two schemas, and conflating them would make a
`t` in each a duplicate-table error about a program that is fine.
`tests/conformance/sqlite.ts` has four connections and needed this on the first
run.

**The schema is read only where the program provably makes the database it
queries**, which is `new DatabaseSync(":memory:")` bound to a plain name whose
every use is `db.member(...)`. A file on disk may hold tables no `CREATE` in
the source mentions, and `no such table` about one of those is a compile error
about a program that runs, which is the one outcome no amount of conservatism
is too much for. Three more things take a database out of the set, each for
the same reason:

- **The name escaping.** `db` written anywhere but as the receiver of
  `db.member(...)` is a value going somewhere this pass does not follow, and
  an `exec` inside that somewhere would build a schema it cannot read. Passing
  the connection to a function is the ordinary way, and it is a drop rather
  than a guess. A name declared twice is one binding the pass can no longer
  speak for and drops the same way.
- **An `exec`, `function` or `aggregate` whose argument is not written out.**
- **`deserialize` and `loadExtension`.** The first makes the database whatever
  the bytes hold and the second may bring functions and tables of its own.
  `tests/conformance/sqlite.ts`'s `restored.deserialize(bytes)` is exactly
  this: the connection has no `CREATE` anywhere and every statement on it
  would have been `no such table: t`.

A database that drops out gets what a program had before: names from the token
walk where it can read them and node's record where it cannot, the five-member
cell everywhere. Nothing here is required of a program, and every example in
the tree with no `CREATE TABLE` compiles unchanged.

**What is applied out of an `exec` is `CREATE` and `ALTER`, in dependency
order, and nothing else.** `DROP` is deliberately not applied. Doing so in
graph order would make `create, prepare, drop` report a table the program has.
Skipping it makes the schema the union of everything created, where a table
dropped and remade differently is caught by its second `CREATE` colliding. An `INSERT` naming a table a later `exec` creates fails to prepare
here and is a perfectly good program, so a statement this is not applying is
not this pass's to judge and the rest of that text is read past. A `CREATE`
that will not prepare **is** the program's own error and is reported as one,
which `tests/types/sql_bad_schema.ts` pins. A function the program registers
gets a stub of the same name and any arity, because a statement calling one has
to find one; what it computes is never asked, nothing being stepped but the
schema.

**SQL is written between backticks.** The pass reads a string literal and a
template with no substitution in it, and the template is the common shape,
every multi-line schema in this repository being one. A template with an
expression in it is text this compiler does not have and is checked by nobody,
exactly as it was.

## The second schema source is `ferrits.toml`, and the two are never merged

A database the program opens rather than creates needs a second source, and
that is a `.sql` file named in `ferrits.toml`, the first one at or above the
entry:

```
[sql]
sqlite = "./schema.sql"
```

The value is a file, a directory, or a list of either; a directory contributes
every `.sql` directly in it in name order, which is what a directory of
migrations is, and does not recurse. Each file is applied on its own so a
message points at the file it is about rather than at an offset into a
concatenation. `crates/ferrits/src/config.rs` is the reader, and
[cli.md](cli.md) has why the file is this project's own rather than a key in
`tsconfig.json`.

**Naming one makes it the schema.** The program's own `CREATE TABLE` is then
setup code and is read past, exactly as an `INSERT` already is, and the two are
never merged. Merging is the worse rule and it is worth saying why: a schema
file usually mirrors the setup code, so the second `CREATE TABLE` of the same
name would be `table t already exists`, which this pass reports as the
program's own error. That is a compile error about a program that runs, which
is what every drop-out in `sql.rs` exists to avoid.

It also changes which databases are checked at all. Without a file the schema
is the program's own, so only a `:memory:` database whose name never escapes
qualifies; with one the schema does not come from the source, so a `CREATE
TABLE` the pass cannot see cannot make the catalogue wrong, and a database on
disk is checked like any other. `deserialize` and `loadExtension` still take
one out, both being the program saying the database is something else. A
schema file that will not apply is reported against the entry with the path
and sqlite's message, a `.sql` not being a unit with a `FileId` of its own.

## What is checked, and the message a program is told

Everything `sqlite3_prepare_v2` checks, which is a great deal more than parsing
and costs nothing extra. What it answers, in sqlite's own words, with the byte
offset `sqlite3_error_offset` gives:

```
SELECT id, name FROM nosuch          no such table: nosuch          -1
SELECT nosuchcol FROM t              no such column: nosuchcol       7
SELEC id FROM t                      near "SELEC": syntax error      0
SELECT id, FROM t                    near "FROM": syntax error      11
SELECT id FROM t LEFT JOIN s ON 1    ambiguous column name: id       7
```

The offset is mapped back into the source through the literal that carries the
text: `sql_span` finds the statement inside the argument's own span and points
at the word there. That mapping needs the literal to be plain. A string with an
escape in it or a template with a substitution has no such mapping, and there
the whole argument is what the reader is shown. **The offset is -1 for a
missing table**, the one error in the set that cannot be pointed at a
character, and it takes the same span rather than an invented one.
`tests/types/sql_bad_table.ts`, `sql_bad_column.ts`, `sql_syntax.ts` and
`sql_ambiguous.ts` pin the four messages, each against `tsc`, which accepts
every one of those programs: nothing in a `.d.ts` knows what tables a database
has. The ambiguous column is the one binding finds and parsing cannot: nothing
about the text is wrong and nothing about either table is, it is the pair that
is.

## What is typed: the names are the prize, and the cell is not

With the schema applied, `sqlite3_column_count` and `sqlite3_column_name`
answer for every statement that prepares at all, which is `SELECT *`, a
compound select, a join and an expression alike. Each of those stops being
node's hash table and becomes a record the compiler laid out, and
`ts_sqlite_pin_columns` stays and gets easier to trust, the prediction now
coming from the same library that will be asked to confirm it. Measured on a
hundred thousand rows of `(id INTEGER, v REAL, s TEXT)`, `all()` twenty times,
that is 237 nanoseconds a row for the record and 70 for the laid-out row: 3.4
times, on the statement everyone writes first, for no type information
whatever.

Two shapes keep node's record, and both were found by running the gate. A
statement with **no result columns** keeps it, because an `INSERT` has no row
and a layout with no fields is not what node hands one of those back. **Two
columns under one name** keep it, and that one is `SELECT * FROM t JOIN s`
where both tables have an `id`: node's record holds the last of them under the
one key and a layout would have to invent which.

## Only a `STRICT` table is narrowed, and nullability comes from nowhere

A non-`STRICT` column's declared type is a hint and sqlite will contradict it
on request. Measured: `UPDATE t SET score = 'not a number'` into a `REAL`
column succeeds and the read answers `SQLITE_TEXT` with the string in it. A
`STRICT` table refuses the same write outright, `SQLITE_CONSTRAINT` and `cannot
store TEXT value in REAL column s.score`. So on a `STRICT` table the declared
type is a guarantee sqlite enforces at every write, and on any other table it
is a comment somebody left in the schema. `sqlite3_column_decltype` answers the
declared type of any column that comes from a table, through a view, a join and
a compound select alike, and `NULL` for an expression or an aggregate; whether
the origin table is `STRICT` is one `pragma_table_list` query per table,
prepared once per connection and memoised in `crates/sqlcheck/sqlcheck.c`.

```
STRICT and NOT NULL     the column's own type, no tag and no box
STRICT                  that type or null, two members
anything else           the five-member cell, unchanged
```

Two of `STRICT`'s five types do not reduce to one member. `INTEGER` is
`number` or `bigint` wherever `setReadBigInts` can be reached, for the reason
the union names both; whole-program compilation collapses it where the program
never writes the name, so a `STRICT INTEGER` there is a `number` and one read
is one call. `ANY` is `STRICT`'s escape hatch and keeps all five: a probe stored
`'text in ANY'` in one and `sqlite3_column_decltype` answered `ANY`, which is
sqlite saying it has promised nothing. A statement holding a `UNION`,
`INTERSECT` or `EXCEPT` is not narrowed at all: a compound select answers one
set of columns out of two arms and the decltype describes the first, so nothing
here can hold the second to it.

The third option, trusting the hint and checking each cell at run time, was
rejected out loud: the check is a branch on `sqlite3_column_type`, which is
the dispatch narrowing existed to remove, so it costs what it saves and buys a
`throw` where the contract wanted a value.

**Nullability comes from nowhere but an explicit `NOT NULL`, and then only
without an outer join.** `sqlite3_table_column_metadata` answers `notnull` and
it is wrong about the case that matters: `SELECT s.name FROM t LEFT JOIN s ON
t.id = s.id` reports `notnull=1` for `s.name`, and the second row of that join
reads `SQLITE_NULL`. An `INTEGER PRIMARY KEY` reports `notnull=0` although a
read never gives one, so it is wrong in both directions at once, and a program
reading `id` off one is handed `number | null` and narrows it. sqlx pays 1,844
lines of VDBE opcode interpretation for this, `sqlx-sqlite/src/connection/explain.rs`,
and its own `describe.rs` still treats that answer as a fallback rather than a
fact. A `STRICT NOT NULL` column read through a statement with no `LEFT`,
`RIGHT` or `FULL` in it is the only shape where the schema and the row cannot
disagree; everything else keeps `null` in the union.

**Which reader a field takes is part of the layout's interning key.** A
`STRICT INTEGER` and a `STRICT REAL` are both `number` here, and
`sqlite3_column_int64` on a float truncates it, so which `sqlite3_column_*` a
row's field takes cannot be read off its type. `intern_sql_row` in
`crates/ferrits/src/infer/decl.rs` folds the cells into the key, so two rows
with the same names and the same types and different readers are two layouts,
which is the argument `null_proto` already makes one step further down. A side
table keyed on the shape alone would have answered one statement's readers for
another statement's row, and getting it wrong is silently wrong values rather
than a build failure. `SELECT id, v, s` over a `STRICT` table then emits three
`sqlite3_column_*` calls and no `sqlite3_column_type` at all.

## What narrowing is worth, measured

`benchmarks/sqlite/run.sh` has a fourth column, the same statement over a
`STRICT` table, and both `all` columns walk the table twenty times inside the
program. One pass over a hundred thousand rows is about five milliseconds and
`Date.now()` ticks in whole ones. At a hundred thousand rows its tick is
therefore ten nanoseconds a row, and the two columns used to differ by less
than the quantisation. Nine runs, ns per row, this machine:

```
engine       select all   strict all
C                    28           30
ferrits               52           47
node                329          318
bun                 142          138
```

The gap over the floor goes from 24 nanoseconds a row to 17. `STRICT` is 2
ns/row dearer in C because `t` declares an `INTEGER PRIMARY KEY` and reads its
`id` off the rowid where `s` stores one. Nothing changes for C or for either
engine: sqlite is dynamically typed and each of them asks every cell what it is.

Per cell, minimum of nine runs of twenty passes over a hundred thousand rows:

```
                    five-member cell    narrowed
one column                      22.0        19.5
two columns                     32.0        26.0
three columns                   54.0        45.0
```

**A narrowed cell is worth 3.0 nanoseconds, not the 11.5 that was predicted
for it.** The prediction came of reading the 11.5 between a one-cell and a
two-cell row as the dispatch, and most of it is the record's second field and
the store into it, which a known type does not remove. What it does remove is
a `sqlite3_column_type` call and the eight bytes `SumSlot::Box` puts a number
in, and against a bump allocator and a perfectly predicted five-way chain those
come to three. Worth having, and the names were always the prize.

## `tsc` cannot type a narrowed row, and that is written down

`@types/node` types every column as `SQLOutputValue`, because a declaration
cannot say that `score` was declared `REAL NOT NULL` in a `STRICT` table.
`tests/conformance/sqlite_strict.ts` declares `tsc-diverges: TS2365 TS2339
TS18048 TS18049` and those are one cause: the arithmetic, the string method and
the two absent cases. Both engines run every line of it, so what this diverges
from is what a `.d.ts` can say rather than what node does, and it is the same
property sqlx's macros have. A program written without it is unaffected:
`tests/conformance/sqlite_schema.ts` is clean under `tsc --strict` and gets
every name and every narrowed *read*; only reaching for the narrowed *type* is
a program `tsc` will not take.

## `sqlcheck` is a crate because the compiler forbids `unsafe`

The compiler has to link sqlite, and it has to be **the same** sqlite: the same
`runtime/vendor/sqlite/sqlite3.c`, the same version, the same defines. An
answer from a different build is not an answer about the program that will
run, which is the objection to `libsqlite3-sys` with `bundled` before any other.
So `crates/sqlcheck/build.rs` compiles the amalgamation with
`sqlite_defines.rs` into a static library the compiler links.

It is a crate rather than a module because `Cargo.toml` says `unsafe_code =
"forbid"` and a `forbid` cannot be lifted by an `allow`; calling
`sqlite3_prepare_v2` is `unsafe` whatever shape it takes. Every pointer stays
in `crates/sqlcheck/sqlcheck.c`: what crosses into Rust is a length, a small
integer and bytes copied into a buffer the caller owns, so the `unsafe` on the
Rust side is the call and never a dereference. That is the division `runtime/`
already makes, where C is held to its pointers by the warning set rather than
hiding them behind a Rust block. `Session::open` is a private `:memory:`
connection, because two compilations in one process must not meet;
`apply`, `stub_function` and `prepare` are the three operations, and a
`Column` comes back as a name, a `Kind` and a `not_null` bit.

What it costs a `cargo build`: the amalgamation is 269,668 lines of sqlite
3.53.4 and compiles in 14.0 seconds at `-O2` to a 2.2 MB object, measured on
this machine, and the object is kept in `OUT_DIR` and rebuilt only when
`sqlite3.c` or `sqlite_defines.rs` is newer than it, so editing
`runtime/sqlite.c` does not pay the fourteen seconds again. The release binary
went from 35.5 MB to 37.5.

What it costs a compile, a thousand rounds each, this machine:

```
open a connection and apply a three-statement schema      23.4 us
sqlite3_prepare_v2 of a SELECT with a WHERE and an ORDER   1.33 us
```

The second was 6.9 microseconds first. Whether a column's table is `STRICT` is
a query, and a statement asks it once per column; preparing that query per
column was 5.5 of the 6.9. It is prepared once per connection and its answers
memoised, a program having few tables and asking about them constantly. The
same prepare read 17.5 microseconds with `just sanitize` running on the box,
which is why every number here is a minimum over interleaved runs rather than
a mean.

## What is refused, and what is left

`setReturnArrays` is refused rather than unbuilt, and the compiler says why at
the call: what a statement answers is its *type* here, settled where it was
prepared, and a call cannot change one a program has already been compiled
against. Reading a row positionally is `Object.values` of one, and the row is
laid out, so that costs nothing this would have saved; `Object.values(row)`
prints what node prints.

`createTagStore` is declared and not built. It is node 26's tagged-template
store, a `prepare` behind a tag function, and what it needs first is the
tagged template itself rather than anything here.

Three shapes are declined rather than built, each a sentence and none a gap. A
database the program did not create and no `ferrits.toml` describes, a
connection whose name leaves `db.member(...)`, and a statement whose text was
not written out each keep what they had: names from the token walk where it
can read them and node's record where it cannot. The nullability the schema
could have offered and does not is above, with the measurement that says why.
