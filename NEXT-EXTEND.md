# Two things a program cannot say yet, and one of them TypeScript already can

Both are the same question asked twice: **what may a program add to a surface
the compiler laid out, and when is it checked?** One asks it of a database
schema and one asks it of a type. Neither is built here, and TypeScript has an
answer to the second already, which is what makes it a divergence rather than
a gap.

This was a research brief and both halves are now areas. **Item 2 is built**:
`crates/tsllvm/src/infer/extend.rs` is the mechanism and `tests/types/merge_*.ts` pins
what each of `tsc`, node, bun and this compiler does with all four of
TypeScript's declaration-merging forms. **Item 1 is built too**:
`crates/tsllvm/src/infer/sql.rs` prepares every statement a program writes out against the
schema its own source carries, and `crates/sqlcheck/` is the sqlite it prepares them
with. Each item keeps its decision section and gains a built one; where the
two disagree the built one has the measurement and won.

Three of the entries under **What is true today** were wrong when this file was
written. They are corrected there, and the ones item 2 has since changed say
so, so re-run rather than quote.

## Read first, in this order

1. `CLAUDE.md`. The API table, the four lowerings, what a new surface costs,
   what a new builtin type costs, and the `node:` versus `tsllvm:` rule.
   Everything below assumes it. Read the compatibility contract twice: both
   items here are constrained by it and one of them may have to break it.
2. `ROADMAP.md` under **"The sqlite decisions"**, which is the most recent
   worked example of exactly this shape: a `SELECT` whose column list is
   written in the source has its names before the program runs, so the row is
   a record the compiler laid out. That section also carries the numbers you
   will be measured against and the traps already paid for.
3. `crates/tsllvm/src/api/sqlite.rs::result_columns`, which is the whole of what the compiler
   currently knows about SQL: a conservative token walk that answers the
   result column names or `None`. It knows no types and no schema. Read
   `column_name` and the `DENY`-shaped refusals around it, and read
   `runtime/sqlite.c::ts_sqlite_pin_columns`, which is what makes trusting it
   sound.
4. `crates/tsllvm/src/infer/expr.rs::extension_write`. This is the refusal item 2 is about,
   and it is already written, already precise, and already names the file a
   member would go in. Whatever replaces it has to be at least as good at
   saying no. `crates/tsllvm/src/infer/decl.rs::refuse_augmentations` is its module half and
   is the one thing this file has built; read the comment on it for why it
   runs where it does rather than beside every other statement refusal.
5. `crates/tsllvm/src/api/mod.rs` from the top through `members!`, `MODULES`, `LIBRARIES`
   and `PREFIX_ONLY`. `LIBRARIES` is the mechanism nobody has connected to
   item 2 yet: a surface that is TypeScript rather than a table, compiled with
   the program that imports it. `lib/@tsllvm/tui/` and `lib/node/test/` are what it looks
   like when it works.
6. `NEXT-MODULES.md` for how a specifier becomes a `Dep`, and
   `NEXT-CLASSES.md` for what a class is here. Both are long; read the parts
   the grep for `declare` and `augment` lands in.
7. The primary sources, not anyone's summary:
   `https://docs.rs/sqlx` on the `query!` macros and `SQLX_OFFLINE`;
   `https://www.typescriptlang.org/docs/handbook/declaration-merging.html`;
   the Swift book on extensions; the Rust book on traits and the orphan rule.
   Kotlin's extension functions and C#'s extension methods are the two that
   resolve statically and are worth ten minutes each.

## What is true today, measured rather than remembered

Re-run anything you intend to design against. Everything below was re-run
before the decisions were written, and three of the entries this section used
to carry were wrong. The item 2 entries record what was true *before* it was
built, because that is what the decision was made against; each says what it is
now.

- `db.prepare("SELECT id, name FROM t")` answers a statement whose row is a
  **record laid out by the compiler**, with `id` and `name` at known offsets.
  The cell type is one interned union, `null | number | bigint | string |
  Uint8Array`, for every column: sqlite is dynamically typed and nothing here
  knows a column is an `INTEGER`.
- `SELECT *`, a compound select and a computed string each answer node's own
  `Record<string, SQLOutputValue>` instead, which is a hash table and a
  `sqlite3_column_name` per cell. A hundred thousand rows of
  `(id INTEGER, v REAL, s TEXT)`, `all()` twenty times, ns per row: the
  laid-out row is 70 and the record is 237.
- A column name the compiler read wrongly is caught at `prepare` by
  `ts_sqlite_pin_columns`, once per statement. Nothing checks that the table
  exists, that the column exists, or that the SQL parses, until the program
  runs.
- `declare global { interface Array<T> { last(): T } }` plus
  `Array.prototype.last = ...` was **refused by name** with the message in
  `extension_write`, which named `crates/tsllvm/src/api/array.rs` as where the line goes.
  Item 2 builds it; the message stays for a write with no declaration.
- **Interface merging works, and it is the floor this file was looking for.**
  `interface Box { height: number }` beside `interface Box { width: number }`
  is one type carrying both, and a literal that leaves `width` out is
  `missing property `width``.
- **Class-and-interface merging did not work.** `class Point { x = 1 }`
  beside `interface Point { y: number }` built, and reading `p.y` was an error
  saying `Point` has no property `y`: the interface contributed nothing. The
  entry that used to be here said the opposite. Item 2 merges them.
- **A module augmentation is refused rather than ignored**, which is the third
  entry this section had backwards. `declare module "node:path" { ... }` on
  its own was `this statement is outside the supported subset`, which names
  nothing. What made it look ignored is pass ordering: imports are bound
  before any statement is checked and that pass returns on its first error, so
  a program that also imported the augmented name was told only that `twice`
  is not exported. Item 2 splits it: the half adding an export is refused by
  name and the half adding types is performed.
- **The type-only augmentation runs everywhere and is the one that matters.**
  `declare module "./lib.ts" { interface Request { user?: string } }` is clean
  under `tsc --strict` and prints under node and bun, adding nothing at run
  time. It is the shape middleware in node is typed with, and item 2 performs
  it: the members merge into the shape the named module registered.
- **`declare global { var appName: string }` with `globalThis.appName = "demo"`
  beside it** is clean under `tsc` and prints `demo demo` under node, reading
  the name both ways. It was `extension_write`'s refusal, which is right for a
  program that declared nothing and was wrong for this one; item 2 gives it a
  module global that both spellings read.
- **A namespace with a value in it is refused**, unnamed, and node cannot run
  one either: `SyntaxError [ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX]: TypeScript
  namespace declaration is not supported in strip-only mode`. bun runs it.

## Item 1: SQL checked while compiling

sqlx connects to a live database at compile time, sends the query to the
server, and gets back the parameter types and the result columns with their
types and nullability. `cargo sqlx prepare` caches that in a JSON file so a
build with no database still type checks, which is `SQLX_OFFLINE`.

This compiler is in a better position than sqlx and a worse one. Better:
sqlite is **linked into the compiler's own output already**, so there is no
server to reach and no credentials to hold, and a schema is a file on disk.
Worse: sqlite is dynamically typed, so a column's declared type is a hint and
not a guarantee, and the compatibility contract says the observable result is
node's.

The bar: a wrong table name, a wrong column name and a syntax error are each a
compile error naming the thing, with sqlite's own message and the offset in
the source string. A `SELECT` over a `STRICT` table binds and reads a column
at its declared type with no tag and no box, and `benchmarks/sqlite/run.sh`
shows the difference against the C floor it already prints.

## Item 1: the decision

**Parse and bind every statement while compiling, against a schema the
program's own source carries. Narrow a cell only where sqlite guarantees the
type, which is a `STRICT` table. Take no nullability from the schema at all.**
The build change is the expensive half and it is the last part of this section.

### Where the schema comes from

**The program's own `CREATE TABLE`, and nothing else without being asked.**
`db.exec("CREATE TABLE ...")` written out in the source is read the way
`prepare`'s text already is, through `written_name`. It is the one case the
compiler can be provably right about: the program creates the database it then
queries, so there is no second copy of the schema to disagree with. It is the
least general of the four options and the only one with no way to be stale.

A database the program does not create needs a second source, and that is a
`.sql` file named in `tsconfig.json`. `crates/tsllvm/src/loader.rs::tsconfig_types` already
opens that file and walks its `extends` chain, so this is a key rather than a
mechanism. A `.db` on disk is read only where that key names one. A build that
picks up whatever `./app.db` happens to hold is sqlx's own complaint with the
daemon taken out and nothing else fixed, and `just reproducible` exists in this
repo precisely because a build that depends on a file the source does not pin
is a build nobody else can repeat.

No cache, and that is the part sqlx needs and this does not.
`sqlx-macros-core/src/query/mod.rs` looks for `query-<hash of the SQL>.json`
under `SQLX_OFFLINE_DIR`, then the crate's `.sqlx`, then the workspace's, and
`cargo sqlx prepare` is the command that writes them. All of that exists to
carry an answer from a machine with the database to one without. A schema in
the source tree is that answer at its source, so the compiler applies it and
prepares against it every time, at the 23.3 and 1.3 microseconds below.

### What is checked

Everything `sqlite3_prepare_v2` checks, which is a great deal more than parsing
and costs nothing. Against `:memory:` with the schema applied, this machine:

    open a connection and apply a three-statement schema      23.3 us
    sqlite3_prepare_v2 of a SELECT with a WHERE and an ORDER   1.3 us

and what it answers, in sqlite's own words, with the byte offset
`sqlite3_error_offset` gives:

    SELECT id, name FROM nosuch          no such table: nosuch          -1
    SELECT nosuchcol FROM t              no such column: nosuchcol       7
    SELEC id FROM t                      near "SELEC": syntax error      0
    SELECT id, FROM t                    near "FROM": syntax error      11
    SELECT id FROM t LEFT JOIN s ON 1    ambiguous column name: id       7

**The offset is -1 for a missing table**, which is the one entry in that list
that cannot be pointed at a character. Report the statement and sqlite's
message there rather than inventing a span; the string literal's own span is
what the program gets.

### What is typed, and the bigger prize is not the cell

**Names for a statement `result_columns` cannot read.** With the schema
applied, `sqlite3_column_count` and `sqlite3_column_name` answer for every
statement that prepares at all, which is `SELECT *`, a compound select, a join
and an expression alike. That is the 237 ns record above becoming the 70 ns
laid-out row: 3.4 times, on the statement everyone writes first, for no type
information whatever. `ts_sqlite_pin_columns` stays and gets easier to trust,
the prediction now coming from the same library that will be asked to confirm
it.

**Narrowing the cell** is the second prize and it is smaller.
`sqlite3_column_decltype` answers the declared type of any column that comes
from a table, through a view, a join and a compound select alike, and `NULL`
for an expression or an aggregate. Measured on the same harness, minimum of
nine runs, ns per row:

    SELECT id FROM t          one cell                          25.0
    SELECT id, z FROM t       a second cell, always NULL        36.5
    SELECT id, v FROM t       a second cell, REAL               47.0
    SELECT id, s FROM t       a second cell, TEXT               51.0

A numeric cell costs 22.0 ns of an `all`, a cell that dispatches and allocates
nothing costs 11.5, and the C underneath reads the same second column in 9.3.
What a known type removes is the `ts_sqlite_col_type` call, the compare chain
behind it and the eight bytes `SumSlot::Box` puts a `number` in, which is the
12.7 separating this compiler's numeric cell from C's. What it does not remove
is the record and the array around it. `SELECT id, v FROM t` is 47.0 against
C's 22.1, so two narrowed cells would account for that gap almost exactly,
which is the edge of what timings at this scale can separate and not a
prediction. Build it and put the number in `benchmarks/sqlite/run.sh`, which
prints the C floor beside every engine already.

`get` is not where this shows. `benchmarks/sqlite/run.sh` on this machine puts
a point `get` at 200 ns against the C's 160, and almost all of that 40 is bind
and step. The cell is an `all` and an `iterate` question.

### Whether a wrong hint is a bug: only a `STRICT` table is narrowed

This is the decision the item turns on and it is settled by measurement rather
than by argument.

A non-`STRICT` column's declared type is a hint and sqlite will contradict it
on request. `UPDATE t SET score = 'not a number'` into a `REAL` column succeeds
and the read answers `SQLITE_TEXT` with the string in it. A `STRICT` table
refuses the same write outright, `SQLITE_CONSTRAINT` and `cannot store TEXT
value in REAL column s.score`. So on a `STRICT` table the declared type is a
guarantee sqlite enforces at every write, and on any other table it is a
comment somebody left in the schema.

    STRICT and NOT NULL     the column's own type, no tag and no box
    STRICT                  that type or `null`, two members
    anything else           today's five, unchanged

Two of `STRICT`'s five types do not reduce to one member and the table above
would be wrong without them. `INTEGER` is `number` or `bigint` because
`setReadBigInts` is a call a program makes after the type is settled, which is
the reason the union names both in the first place; whole-program compilation
can still collapse it, a statement no `setReadBigInts(true)` reaches reading
its flag as a constant. And `ANY` is `STRICT`'s escape hatch and keeps all
five: the probe stored `'text in ANY'` in one and `sqlite3_column_decltype`
answered `ANY`, which is sqlite saying it has promised nothing.

The third option, trusting the hint and checking each cell at run time, is
worth rejecting out loud: the check is a branch on `sqlite3_column_type`, which
is the dispatch narrowing existed to remove, and it is 11.5 of the 22.0 ns
above. It costs what it saves and it buys a `throw` where the contract wanted a
value.

**Nullability comes from nowhere.** `sqlite3_table_column_metadata` answers
`notnull` and it is wrong about the case that matters:
`SELECT s.name FROM t LEFT JOIN s ON t.id = s.id` reports `notnull=1` for
`s.name`, and the second row of that join reads `SQLITE_NULL`. An
`INTEGER PRIMARY KEY` reports `notnull=0` although a read never gives one, so
it is wrong in both directions at once. sqlx pays 1,844 lines of VDBE opcode
interpretation for this, `sqlx-sqlite/src/connection/explain.rs`, and its own
`describe.rs` still treats that answer as a fallback rather than a fact. A
`STRICT NOT NULL` column read through a statement with no outer join is the
only shape where the schema and the row cannot disagree; everything else keeps
`null` in the union.

### What a program without a schema gets

Today's answer exactly: names from the source where `result_columns` can read
them, node's record where it cannot, the five-member cell everywhere. The
schema is never required, and every example in the tree has to keep compiling
with no `tsconfig` key and no `CREATE TABLE` anywhere in it.

### The build change, which is the expensive half

The compiler has to link sqlite, and it has to be **the same** sqlite: the same
`runtime/vendor/sqlite/sqlite3.c`, the same version, the same
`SQLITE_DEFINES`. An answer from a different build is not an answer about the
program that will run, which is why `libsqlite3-sys` with `bundled` is the
wrong shape here before any other objection to it.

Measured on this machine: that translation unit is 269,668 lines of sqlite
3.53.4 and compiles in 14.0 seconds to a 2.2 MB object, once per `cargo build`
rather than once per compile, taking the binary from 35.5 MB to about 37.5.

`SQLITE_DEFINES` is the trap this file already names and it gets one reader
worse. It is a `const` in `crates/tsllvm/src/main.rs`, and a build script cannot read a
`const` out of the crate it builds, so it has to move to a file both `include!`
while `just runtime` keeps reading the same one with `sed`. Five
readers then, not four, and the amalgamation the compiler links is the fifth.
`SQLITE_ENABLE_COLUMN_METADATA` is already in that list, which is why
`sqlite3_column_origin_name` and `sqlite3_table_column_metadata` are available
to the measurements above.

## Item 1: built

**Every statement a program writes out is prepared by sqlite while the program
compiles, against the schema the program's own `CREATE TABLE` carries. A wrong
table, a wrong column, a syntax error and an ambiguous column are compile
errors with sqlite's own message and the offset it points at. Every statement
that prepares has its result column names, `SELECT *` and a join included. A
column of a `STRICT` table is read at the type sqlite guarantees, with no tag
and no box.** `crates/tsllvm/src/infer/sql.rs` is the pass, `crates/sqlcheck/` is the library, and
`tests/types/sql_*.ts` and `tests/conformance/sqlite_{schema,strict}.ts`
are what pin it.

### The build change, which was the expensive half and was not the hard one

`sqlcheck` is a crate of its own, and that is the one decision the section
above did not anticipate. The compiler forbids `unsafe`, and a `forbid` cannot
be lifted by an `allow`; calling `sqlite3_prepare_v2` is `unsafe` whatever
shape it takes. So the calls live behind a crate boundary and the compiler
links a library, which keeps `unsafe_code = "forbid"` in `Cargo.toml` exactly
what it says. Every pointer stays in `crates/sqlcheck/sqlcheck.c`: what crosses is a
length, a small integer and bytes copied into a buffer the caller owns, so the
Rust beside it holds `unsafe` calls and dereferences nothing.

`SQLITE_DEFINES` moved as the trap said it would, and to a file rather than a
second constant: `sqlite_defines.rs`, which `crates/tsllvm/src/main.rs` and
`crates/sqlcheck/build.rs` both `include!` and which `just runtime` and
`benchmarks/sqlite/run.sh` both grep. Five readers, and the benchmark was the
one this file had not counted: it carried a fourth hand-written copy of the
list.

Measured after: `runtime/vendor/sqlite/sqlite3.c` at `-O2` is 14.0 seconds and
the object is kept in `OUT_DIR` and reused, so a change to any other part of
`runtime/` does not pay it again. The release binary is 37.5 MB against 35.5,
which is what the estimate said.

### One connection per database, not one schema per program

Two `DatabaseSync`es in a program are two schemas, and conflating them would
make a `t` in each a duplicate-table error about a program that is fine.
`tests/conformance/sqlite.ts` has four connections and needed this on the
first run.

The schema is read **only** where the program provably makes the database it
queries, which is `new DatabaseSync(":memory:")` bound to a plain name. A file
on disk may hold tables no `CREATE` in the source mentions, and `no such
table` about one of those is a compile error about a program that runs, which
is the one outcome no amount of conservatism is too much for. Everything else
gets what it got before, and every example in the tree that has no schema still
compiles unchanged.

Three more things take a database out of the set, each for the same reason:

- **The name escaping.** `db` written anywhere but as the receiver of
  `db.member(...)` is a value going somewhere this pass does not follow, and an
  `exec` inside that somewhere would build a schema it cannot read. Passing the
  connection to a function is the ordinary way, and it is a drop rather than a
  guess.
- **An `exec`, `function` or `aggregate` whose argument is not written out.**
- **`deserialize` and `loadExtension`.** The first makes the database whatever
  the bytes hold and the second may bring functions and tables of its own.
  `sqlite.ts`'s `restored.deserialize(bytes)` is exactly this: the connection
  has no `CREATE` anywhere and every statement on it would have been `no such
  table: t`.

### What is applied out of an `exec`, and what is read past

`CREATE` and `ALTER`, in dependency order, and nothing else. `DROP` is
deliberately not applied: doing so in graph order would make `create, prepare,
drop` report a table the program has, and skipping it makes the schema the
union of everything created, where a table dropped and remade differently is
caught by its second `CREATE` colliding. An `INSERT` naming a table a later
`exec` creates fails to prepare here and is a perfectly good program, so a
statement this is not applying is not this pass's to judge and the rest of that
text is read past quietly. A `CREATE` that will not prepare **is** the
program's own error and is reported as one, which is `sql_bad_schema.ts`.

A function the program registers gets a stub of the same name and any arity,
because a statement calling one has to find one. What it computes is never
asked: nothing is stepped but the schema.

### The two things the section above got wrong about what a statement looks like

**SQL is written between backticks.** `written_name` reads a string literal and
nothing else, and every multi-line schema in this repository is a template. The
pass reads a template with no substitution in it as well, which is most of
them; a template with an expression is text this compiler does not have and is
checked by nobody, exactly as it was.

**The offset needs the literal to be plain.** sqlite counts bytes into the
statement it was given, and mapping that back means finding the text inside the
argument's own span. A string with an escape in it or a template with a
substitution has no such mapping, and there the whole argument is what the
reader is shown, which is also where `no such table` goes with its -1.

### Two shapes keep node's record, and both were found by running the gate

A statement with **no result columns** keeps it, because an `INSERT` has no row
and a layout with no fields is not what node hands one of those back.

**Two columns under one name** keep it, and that one is `SELECT * FROM t JOIN
s` where both tables have an `id`. Node's record holds the last of them under
the one key and a layout would have to invent which; the fallback is what node
does already.

### What is narrowed, and the trap that a narrowed type hides

A column is narrowed where `sqlite3_column_decltype` answers, the origin table
is `STRICT`, and the statement holds no `UNION`, `INTERSECT` or `EXCEPT`: a
compound select answers one set of columns out of two arms and the decltype
describes the first, so nothing here can hold the second to it. `NOT NULL` is
taken only where the statement holds no `LEFT`, `RIGHT` or `FULL` either, which
is the measurement this file already carries about `sqlite3_table_column_metadata`.

**A `STRICT INTEGER` and a `STRICT REAL` are both `number` here, and
`sqlite3_column_int64` on a float truncates it.** So which reader a row's field
takes cannot be read off its type, and it is folded into the layout's interning
key rather than filed beside it: two rows with the same names and the same
types and different readers are two layouts. That is the argument `null_proto`
already makes one step further down, and getting it wrong is silently wrong
values rather than a build failure.

`INTEGER` collapses to `number` where the program never writes
`setReadBigInts`, which is the whole-program half the decision above predicted:
the flag is a call made after the type is settled, and a program that cannot
write the name cannot reach it. `SELECT id, v, s` over a `STRICT` table then
emits three `sqlite3_column_*` calls and no `sqlite3_column_type` at all.

### What it costs a compile, and the one place that went wrong

Re-measured here, a thousand rounds each, and both reproduce what this file
already said:

    open a connection and apply a three-statement schema      23.4 us
    sqlite3_prepare_v2 of a SELECT with a WHERE and an ORDER   1.33 us

The second one was 6.9 microseconds first, and the cause is worth the sentence.
Whether a column's table is `STRICT` is a query, `pragma_table_list`, and a
statement asks it once per column; preparing that query per column is 5.5 of
those 6.9. It is prepared once per connection now and its answers are memoised,
a program having few tables and asking about them constantly. Nothing about the
answers changed, and a per-statement cost that is five times the statement is
the kind of thing that reads as "compiling got slower" a year later.

### The measurement, and the prediction it corrects

`benchmarks/sqlite/run.sh` has a fourth column now, the same statement over a
`STRICT` table, and both `all` columns walk the table twenty times inside the
program: one pass over a hundred thousand rows is about five milliseconds and
`Date.now()` ticks in whole ones, so the two columns used to differ by less
than the quantisation. Nine runs, ns/row:

    engine       select all   strict all
    C                    28           30
    tsllvm               52           47
    node                329          318
    bun                 142          138

The gap over the floor goes from 24 nanoseconds a row to 17. `STRICT` is 2
ns/row dearer in C because `t` declares an `INTEGER PRIMARY KEY` and reads its
`id` off the rowid where `s` stores one.

Per cell, minimum of nine runs of twenty passes over a hundred thousand rows:

                        five-member cell    narrowed
    one column                      22.0        19.5
    two columns                     32.0        26.0
    three columns                   54.0        45.0

**So a narrowed cell is worth 3.0 nanoseconds, not the 11.5 predicted above.**
That prediction came of reading the 11.5 between a one-cell and a two-cell row
as the dispatch, and most of it is the record's second field and the store into
it, which a known type does not remove. What it does remove is a
`sqlite3_column_type` call and the eight bytes `SumSlot::Box` puts a number in,
and against a bump allocator and a perfectly predicted five-way chain those
come to three.

Worth having and not worth what the third of this file that argued for it cost.
**The names are the prize and always were**: 237 nanoseconds to 70 on the
statement everyone writes first, for no type information whatever.

### `tsc` cannot type a narrowed row, and that is written down

`@types/node` types every column as `SQLOutputValue`, which is
`null | number | bigint | string | Uint8Array`, because a declaration cannot say
that `score` was declared `REAL NOT NULL` in a `STRICT` table.
`tests/conformance/sqlite_strict.ts` declares `tsc-diverges: TS2365 TS2339
TS18048 TS18049` and those are one cause: the arithmetic, the string method and
the two absent cases. Both engines run every line of it, so what this diverges
from is what a `.d.ts` can say rather than what node does, and it is the same
property sqlx's macros have.

A program written without it is unaffected. `sqlite_schema.ts` is clean under
`tsc --strict` and gets every name and every narrowed *read*; only reaching for
the narrowed *type* is a program `tsc` will not take.

## Item 2: the question it answers

TypeScript has four mechanisms and this compiler has to answer all four,
because a program that uses one is a program `tsc` accepts.

    interface merging      declare global { interface Array<T> { last(): T } }
    module augmentation    declare module "node:path" { export function x(): void }
    class + interface      class C {} + interface C { extra: number }
    namespace merging      namespace N {} + namespace N {}

The one of the four that works today is interface merging between two
interfaces a program writes. The annotation that used to sit on the third line
of that block said it was the class form, and it is not.

Read those four as one question: **a name declared twice is one thing with the
members of both.** That is not a runtime feature, it is a checker feature, and
this compiler's checker is where it belongs.

The three languages worth stealing from, and what each would cost here:

- **Swift extensions.** `extension Array { func last() -> Element? }` adds a
  method to a type you do not own, resolved statically, with no runtime
  dispatch and no object mutated. This is the closest fit to what this
  compiler already does: a member is a line in a table, and an extension is a
  line the *program* contributes rather than `crates/tsllvm/src/api/`. Its own two limits
  are this compiler's two constraints written in someone else's manual: an
  extension may not add a stored property, and it may not override existing
  functionality. A layout that is fixed and a table that wins a tie are the
  same two rules.
- **Rust traits with the orphan rule.** The rule exists to stop two crates
  adding the same method to the same type and disagreeing. Whole-program
  compilation makes that a smaller problem here than in Rust: every extension
  is visible at once, so a collision is a compile error naming both files
  rather than an unsound program. Say so in the design.
- **Kotlin and C# extension methods.** Both resolve statically and neither
  touches the receiver. Both also have the property that matters most here:
  an extension is *not* visible where it was not imported, which is what stops
  one file's `Array.prototype.last` from changing what every other file means.

The bar: `tsc --strict` and this compiler agree about every program in
`examples/`, a program that adds a member and calls it produces the same output
under node and bun, and two files adding the same member is a compile error
naming both.

## Item 2: built

**An extension is a declaration and an assignment together, both required and
neither on its own. Four targets: an instance surface, a static, the global
object, and a class or a module's interface. It is in effect wherever the file
carrying it is in the dependency graph, which is what `tsc` and node both
already mean. The table wins a tie. `crates/tsllvm/src/infer/extend.rs` is the mechanism and
`tests/types/merge_*.ts` is what pins it.**

Nine programs, each run under `tsc` 7.0.2 with `just conformance`'s flags, node
26.8.1 and bun 1.4.0. The last column is what this compiler did before any of
this was built and what it does now:

    interface + interface        11               11 -> 11
    declare global + the write   3                refused -> 3
    declare global, no write     TypeError        refused -> refused, by name
    declare global on a static   0                refused -> 0
    declare global var + write   demo demo        refused -> demo demo
    class + interface            1 5 undefined    refused -> 1 5 undefined
    declare module, an export    SyntaxError      refused -> refused, by name
    declare module, types only   / sashoush       refused -> / sashoush
    namespace + namespace        ERR_UNSUPPORTED  refused -> refused

Six of the nine build now and print what node prints. The three that do not are
the three node does not run either, which is what makes refusing them the
compatible answer rather than the convenient one.

### How a call is lowered

`[1, 2, 3].last()` is a direct call to a function whose first parameter is the
receiver. There is no prototype object here to hang a body on, the layout is
fixed, and the assignment that gave the member its body emits nothing at all.

**The speed argument this file used to carry does not survive being measured
and is not the reason.** Fifty million calls of `last()` on a three-element
array, ns per call:

                 through the prototype    as a free function
    node 26.8.1                  0.243                 0.246
    bun 1.4.0                    0.201                 0.222

A monomorphic prototype call is inlined by both engines and bun's is the faster
of its two. What a direct call buys here is not speed over a JIT, it is being
able to compile the program at all.

### One body per receiver, which is what a generic already is

`interface Array<T> { last(): T | undefined }` says `T` and the receiver says
what `T` is, so `[1,2,3].last()` and `["a","b"].last()` are two instantiations
with two signatures and two bodies, exactly as two calls to a generic function
are. Each gets a scope of its own from `fresh_scope`, and it is never zero: the
ordinary walks reach a body through a `function` declaration and an extension's
is an assignment, so no pass finds one by accident and there is no first
instantiation that could use the program's own node maps.

Getting that wrong is not a wrong answer, it is a build failure. Two receivers
typing into one map produced `store double %t26` on a pointer, and the
representation pass not walking the bodies produced `1.5e-323`, which is the
integer 3 read as a double.

### The table wins, and the collision rule

`api::method` is asked first everywhere the extension store is, so a built
member beats a program's. A `declare global` naming one that already exists is
a redeclaration of it and is ignored, which is what merging an interface means
and what every shipped polyfill's own `.d.ts` does for the members it patches;
the assignment beside it is refused where it is written unless its guard folded
it away. Two files declaring the same *new* member is a compile error naming
both, and so is one member with two bodies. That is what Rust's orphan rule
buys through coherence, without forbidding the useful case: whole-program
compilation can simply see every extension at once.

`api::Member` could not hold one. It is `'static` data whose signature is two
bare function pointers, `params: fn(&Ty) -> Vec<Ty>` and `ret: fn(&Ty) -> Ty`,
and a bare `fn` captures nothing, so a signature that exists for one
compilation has nowhere to live in it. There are two stores and one question:
`Analysis::extension` and `Analysis::static_extension` are asked wherever
`api::method` is, under `api::surfaces_for`'s order, which is the table's own.

### Where an extension is in effect

**Everywhere, if the file carrying it is in the graph.** That is what `tsc`
means by `declare global` and what node means by a module that has run its
patch, so this agrees with both and a program that imports a shim for its side
effect gets the member everywhere. Without that property the mechanism types
one file and no package written against node works.

This is where Kotlin and C# are deliberately not followed. Both make an
extension invisible outside the file that imported it, and in the abstract that
is the better rule: it stops one file's `last` from changing what every other
file means. It is not the rule `declare global` has, and the collision rule
covers the case the import rule was protecting against.

**A `lib/` module may contribute to the surface, and that is the useful case.**
`lib/global/temporal/index.ts` was given a `declare global { interface Array<T> {
firstOrNull(): T | undefined } }` and the write beside it; a program that names
`Temporal` and nothing else then has the member, because naming `Temporal` is
what puts that file in the graph. A program that does not name it is told
`number[]` has no method `firstOrNull`. The experiment was reverted, the point
being the mechanism rather than the member. The other direction works too: a
program augmenting `tsllvm:gfx/gui`'s `TextResult` with a field of its own
compiles and prints.

**The two halves may live anywhere in the graph, and usually do.** They are
paired over the whole graph before any body is typed, in two passes, so which
file each is in does not matter and neither does the order they are imported
in. Run and byte-identical to node:

    declaration, implementation and use in three files
    a `.d.ts` declaring what the `.js` beside it implements
    a node_modules package declaring and implementing both a member and a global
    `@types/acme` declaring what `acme` implements, which is DefinitelyTyped's split
    the implementation imported first, with neither file importing the other

Both dangling directions refuse. A declaration nothing implements is
`Array.prototype.promised is declared and nothing gives it a body`, reported
against the `.d.ts` line inside `node_modules` that wrote it, and node throws
`[1].promised is not a function` on the same program. An implementation in a
file nothing imports is not in the graph, so the call is `number[] has no
method orphan`.

`tests/modules/extension/` is the package shape under `just conformance` and
`tests/types/merge_split_*.ts` is the three-file one under `just types`,
where the declaration half compiled alone is a refusal that names itself.

A file reached only by `import type` is where the two sources could disagree,
`tsc` counting its `declare global` and node never running its assignment. The
pair rule settles it with no special case: a declaration with no assignment is
not an extension, so a `.d.ts` on its own registers nothing, and an assignment
lives in a file that runs, a file the value graph does not reach not being
compiled into the program at all.

### Registering a global is not bare; using one is

`globalThis.x = ...` is what gives a declared global its value, and every use
after that is the bare name: `registry.push(m)`, `conf.level = 9`,
`greet("world")`, `hits = hits + 1`, from a function, an arrow, a class method
or another file. The asymmetry is the engines' rather than this compiler's.
`declare global` appears nowhere but a module, TS2669 being what `tsc` answers
anywhere else, and a bare write to an undeclared name in a module is
`ReferenceError: appName is not defined` under node and bun both. So the write
that registers one has to name `globalThis`, and nothing after it does.

A global the program declared has no symbol in any file's scope, so six places
answer from `ext_globals` by name instead: `undefined`, `ident`, `ident_place`,
`member_place`, `global_name` and the builder's namespace dispatch. The last of
those is the one that made `registry.push` read as a member of a *surface*
called `registry` rather than a method on a value, while `hits = hits + 1`
beside it worked.

### Both halves are required

Measured: `declare global { interface Array<T> { last(): T } }` with **no**
assignment is clean under `tsc --strict`, and node and bun both throw
`TypeError: [1,2,3].last is not a function`. `tsc` neither requires the write
nor looks for it. So the declaration alone is refused, naming the assignment
that is missing, which is stricter than `tsc` and is the program node throws
on. A declared global with nothing writing it is refused the same way and for
the same measurement: node answers `undefined` for `globalThis.x` and throws a
`ReferenceError` for the bare name.

`this` inside the function expression is the receiver, contextually typed from
the interface member. `tsc --strict` accepts
`function () { return this[this.length - 1] }` with no `this` parameter even
with `noImplicitThis` on, so this compiler does not require one either: the
body is built like a method, with `this` as its first parameter, and the static
half has none because a static has no receiver.

### The guard, and what a polyfill does

A shipped polyfill guards its own writes, so the write is found wherever it is
written: inside `"m" in X.prototype || (X.prototype.m = f)`, inside the `if` a
minifier turned into that, inside a `?:` or a sequence. What the guard decides
is whether the assignment *runs*, and it emits nothing either way.

`"m" in X.prototype` and `"x" in globalThis` are answered from the resolved
surface rather than from the table alone, so a member the program declared two
lines up reads as present. Neither side of that is a value here, so it is read
before either is typed. `tests/modules/polyfill/` keeps working unchanged,
and `"push" in Array.prototype` answers `true` now, which it did not before:
that arm reached `Array` as a value and refused.

### What an audit of the parts nobody had tested found

Twelve programs across the surfaces, parameter forms and control shapes the
first pass never reached. Ten were right first time. Two were not, and both
were the same failure the traps already name, in a place the traps did not
reach:

**A numeric receiver arrived as an `i64` read as a `double`.** `(21).twice()`
printed `2.08e-322`, which is 42's bits. `this` is not a parameter of the
declaration, so there is nowhere in the signature for a receiver's
representation to be recorded and nothing for the fixpoint to settle. A number
crosses this boundary as a double both ways now, which is the trade the closure
ABI already makes, and the call site converts.

**A default in the body did not narrow an optional in the declaration.**
`tag(prefix?: string)` declared and `function (prefix = "#")` written is
`string` inside the body, which is what an overload signature and its
implementation already do; the two lists being in different files is the only
new thing, and the join is one loop.

Both are pinned: `merge_global_number.ts` and `merge_global_default.ts`.

### A coroutine body, a member's own type parameters, and a computed property

The three the first pass declared and did not build, built.

**A coroutine body.** `async function`, `function*` and `async function*` all
work. A coroutine's arguments travel in a frame that a spawner packs, and the
receiver takes slot zero, which is all a class method's spawner ever needed
from it: `build_coroutine` and `spawner_for` now take the receiver's *type*
rather than a class name, and an extension's is a `number[]` where a method's
is a `Ty::Class`. One parameter each, not a third spawner.

**A member's own type parameters.** `mapTo<U>(f: (x: T) => U): U[]` is one
instantiation per element type *and* per `U`, exactly as a generic method on a
class is. Two sets of parameters meet here from two places, the interface's
read off the receiver and the member's off the call, and both are in scope
while the signature resolves. `read_type_args` does the inference, the same
function a generic method's call uses, and `ext_targets` records which
instantiation a call reached because a member with type parameters has no one
signature under its name.

**A computed property.** `count: number` on a builtin surface, or the
`get count(): number` that declares the same thing, backed by
`Object.defineProperty(Array.prototype, "count", { get() { ... } })`. That is
the one shape JavaScript has for giving a prototype an accessor, so it is the
one a program writes; the read is a call to the getter with the receiver as its
only argument and the write a call to the setter. A getter with no setter
beside it refuses the write, which is what a module in strict mode throws on.

A *stored* property is still impossible and always will be: the layout is
fixed. Swift's rule in its own words is a computed property and never a stored
one, and that is now exactly the line here.

### The optional property and the coroutine accessor, built

Both were refused here with a reason, and both reasons were wrong. They are
written out because the *shape* of being wrong is the useful part: each argued
from a mechanism this compiler has rather than from what the program means.

**An optional computed property.** The refusal said "whether the getter answers
is not something a layout records here", which is true and beside the point: a
computed property has no slot, so nothing ever asks a layout. `p?: T` is a fact
about the type and `tsc` means by it what it means everywhere, `T | undefined`,
which is what the getter answers and what narrowing then takes apart.
`merge_global_optional.ts` reads `xs.last` as a `number | undefined` and
`empty.last` as `undefined`.

**An accessor that is a coroutine.** The refusal said "a property read is not a
call a program can await", which had it backwards: reading the property *is*
the call that makes the promise, and `await x.p` is how a program waits for one.
The declaration says `Promise<T>`, the body answers a `T`, and it is the same
`unwrap_async` a method's body goes through. A generator body is the same shape
and works too.

**The write half stays refused, and that one is about what an assignment is.**
`x.p = v` is a statement and answers nothing, so a promise a setter made would
have nowhere to go and nothing could wait for it.
`merge_global_async_setter.ts` pins it.

What the read of one is worth is not what its signature says, an `async`
getter's body answering a `T` where the read gives a `Promise<T>`, so
`extend::accessor_result` is the one function that says which and both the
checker and the builder read it. Two answers there would be a value read at the
wrong type.

### What a program still cannot add

An augmentation that **adds an export**, and a namespace carrying a value. Both
are refused because node and bun refuse them too, which makes them
compatibility answers rather than gaps.

One laxness rather than a refusal, and it goes the other way: `tsc` types
`this` on `Number` as the wrapper object and this compiler has no wrapper type,
so `this * 2` compiles here and is TS2362 there. `merge_global_number.ts`
writes `this.valueOf() * 2`, which both accept.

### Class and interface, and module augmentation

A `class C` beside an `interface C` is one thing with the members of both. The
interface's properties are laid out where the class's own are, promising
nothing about who writes them, which is what `x!: T` already means here; a
method it declares and the class has no body for is refused, there being
nowhere else for one to come from. The interface is kept out of the shape table
while this happens: registering it put a second `C` there, and `type_ref` reads
that before it reads the class, so every `C` in the program became the empty
interface.

`declare module "./lib.ts" { interface Request { user?: string } }` is the same
merge pointed at another file's shape, and it is the shape middleware in node
is typed with. It runs after every file's own types are defined, because the
layout being added to has to exist and hold its own fields first, and the
members are resolved in the augmenting file's scope, which is where their names
are written. An augmentation naming a module with no source here, or an
interface that module does not declare, is refused naming which.

## What is left, for whoever picks this up

**Item 1's second schema source is built, and it is not in `tsconfig.json`.**
`tsllvm.toml`, the first one at or above the entry, names it:

    [sql]
    sqlite = "./schema.sql"

`crates/tsllvm/src/config.rs` is the reader and `crates/tsllvm/src/infer/sql.rs::apply_sql` is where a
session takes its statements from. Naming one makes it the schema: the
program's own `CREATE TABLE` is then setup code and is read past, and the two
are never merged, because a schema file usually mirrors the setup code and
merging them is `table t already exists` reported as the program's own error.

It also changes which databases are checked at all. Without a file the schema
is the program's own, so only `new DatabaseSync(":memory:")` with a name that
never escapes qualifies; with one the schema does not come from the source, so
a `CREATE TABLE` the pass cannot see cannot make the catalogue wrong and a
database on disk is checked like any other. `deserialize` and `loadExtension`
still take one out, both being the program saying the database is something
else.

**The measurement this paragraph used to carry was right and answered the wrong
question.** It said a `"tsllvm"` key beside `compilerOptions` is free because
`tsc` 7.0.2 takes one and exits 0, which says the key is *possible*. It was
never ours. `CLAUDE.md`'s rule for module names is the same question one level
up and answers it the other way, and JSON has no comments for a key whose
reason matters more than its value. The `toml` crate cost nothing when that was
measured, `aube` already bringing it, and costs six crates of 121 now that
`aube` has gone. `NEXT-POSTGRES.md` has the rest of the decision.

**The three shapes item 1 declines are each a sentence and none is a gap.** A
database the program did not create, a connection whose name leaves
`db.member(...)`, and a statement whose text was not written out: each keeps
what it had before, which is names from the token walk where it can read them
and node's record where it cannot.

**Item 2 is built and one thing about it is a deliberate refusal**: an
augmentation that adds an export, which is node's own answer and should stay.
The two that were gaps are closed, an optional computed property and a
coroutine accessor, and the section above says why both reasons for refusing
them were wrong. A coroutine *setter* is refused and is not a gap: an
assignment is a statement and has nowhere to put a promise.

**One laxness in item 2 goes the other way.** `tsc` types `this` on `Number` as
the wrapper object and this compiler has no wrapper type, so `this * 2` inside
a `Number.prototype` extension compiles here and is TS2362 there. Closing it
means a wrapper type nothing else wants, so it is written down rather than
fixed.

**Three limits found while auditing this and belonging to nobody here.** Each
was reproduced with ordinary code before being blamed on anything: `const out =
[]` in an untyped `.js` needs an annotation, a tuple has no array methods so
`[string, number]` has no `join`, and `new Map()` inside a generic body needs
its type arguments written. All three are the same shape, a type inferred from
use rather than from an annotation, and none is about extensions.

## Rejected already, so it is not re-litigated

- **A prototype object at run time.** There is none, and adding one puts a
  hash lookup in front of every method call in every program. The whole
  argument of this compiler is that a member is resolved while compiling.
- **A dynamic tier for extended objects.** Same reason, and it would make the
  `unknown` machinery the default rather than the exception.
- **The claim that an extension is faster than a prototype method**, which
  this file used to make. Measured at 0.243 ns against 0.246 in node and 0.201
  against 0.222 in bun: a monomorphic prototype call is inlined and bun's is
  the faster of the two. Item 2 stands on there being no prototype object
  here, not on speed.
- **libffi-style run-time signature reading** for item 1's schema. Measured
  and rejected for `node:ffi` at 15.19 ns against 1.28; the same argument
  applies to reading a schema at run time that could have been read while
  compiling.
- **Requiring a live database to compile**, which is sqlx's default and its
  most complained-about property. A schema file or a `.db` on disk is the same
  information without the daemon.

## How it verifies

Run these, judge them by their exit codes, and do not pipe them through
`grep`:

```
just abi          # the helper each member names exists and takes those arguments
just test         # ./test.sh, byte-identical against node
just conformance  # ./conformance.sh, examples against bun, node and tsc --strict
just types        # one program per type-system construct
just rc           # ./rc-test.sh, the refcounting gate
just sanitize     # asan/ubsan over the runtime
just ready        # everything, once, on the final state
```

`./benchmarks/sqlite/run.sh` prints the C floor beside every engine and is
where item 1's number is. `tests/types/sql_*.ts` are its refusals and
`tests/conformance/sqlite_{schema,strict}.ts` are what it answers;
`tests/types/merge_*.ts` is item 2's. `just types` fails in both directions:
a refusal that stops firing is a line to delete rather than a silent pass.

## The traps

- **`just ready` is not re-entrant across worktrees.** Other sessions are live
  on this repo and the gate locks on a shared cache. Do not start one while
  another is running, and read `READY_EXIT` rather than the exit code of a
  backgrounded pipeline.
- **A runtime `.c` change needs `cargo build`, not `just warm`.**
- **A define that changes a vendored header has to reach every unit that
  includes it.** They are `sqlite_defines.rs` now and five things read it: the
  amalgamation a program links, `runtime/sqlite.c`, `crates/sqlcheck/build.rs`, and
  `just runtime` and `benchmarks/sqlite/run.sh` with grep. The
  benchmark was a fourth hand-written copy until item 1 moved the list.
- **The compiler forbids `unsafe` and a `forbid` cannot be lifted by an
  `allow`.** Anything the compiler has to call through C is a crate of its
  own; `sqlcheck` is the first and the pointers in it are all in its `.c`.
- **A narrowed row's reader cannot be read off its type.** A `STRICT INTEGER`
  and a `STRICT REAL` are both a `number` here and `sqlite3_column_int64` on a
  float truncates it, so the reader is part of the layout's interning key. A
  side table keyed on the shape would have answered one statement's readers for
  another's row, and silently.
- **A schema this compiler cannot see is worse than no schema at all.** Every
  drop-out in `crates/tsllvm/src/infer/sql.rs` is there because a table missing from the
  compiler's copy is `no such table` about a program that runs, which is the
  one failure mode this feature could have that is worse than not having it.
- **A question asked per column is asked per column.** `pragma_table_list` is
  what says whether a table is `STRICT`, and preparing it per column was 5.5 of
  the 6.9 microseconds a two-column `SELECT` cost. It is one prepared statement
  and a memo now, and 1.33.
- **A measurement taken while a gate is running measures the gate.** The same
  prepare read 17.5 microseconds with `just sanitize` on the box and 6.9
  without, which is 2.5 times, and the number that mattered was the 5.5 inside
  both.
- **`ts_obj_dup` is not every type's dup.** A count lives where the type says:
  `rc::counting_ops` is the answer, and an interned string literal has no
  header at all.
- **A member declared `Todo` that a program reaches is an error naming it.**
  That is the working loop, not a gap to hide: declare the whole surface of
  whatever is designed, including what is not built.
- **`tsc` is half the gate, and it is the half that cannot tell a program
  which works from one which throws.** Four of the nine programs in item 2's
  table are clean under `tsc --strict` and refused here, and two more are
  clean under `tsc` and throw under both engines. A mechanism this compiler
  accepts that `tsc` rejects is still a bug, and so is the reverse where the
  program runs; where `tsc` and the engines disagree, write down which one
  won. `@types/node` is pinned in `package.json` and is sometimes behind node
  itself; when it is, say so rather than working around it.
- **A refusal in `tc_stmt` is invisible to a program with an import error.**
  Imports are bound in the pass above the typecheck, and that pass returns on
  its first error, so a statement refusal never fires for a file whose import
  also failed. That is what made `declare module` look as though it were read
  and ignored for as long as it did. A refusal about a declaration belongs in
  the declaration pass, which is where `refuse_augmentations` is.
- **A write emits nothing whether or not anything calls the member.** The
  builder asks `ext_members`, which is the declarations, and not
  `ext_instances`, which is the calls. Asking the second compiled a shim on its
  own into a store through a prototype object that is not there.
- **An extension body is reached by no ordinary walk.** It is an assignment
  rather than a `function` declaration, so `repr_pass`, `build_functions` and
  the checker's own file walk all miss it: each has a companion that walks
  `a.ext_bodies` instead. Leaving the representation pass out of that set is
  not a wrong answer, it is `1.5e-323` where the program printed 3, which is
  the integer read as a double.
- **Two receivers are two bodies and two scopes.** `fresh_scope` per
  instantiation, never zero, because zero means the program's own node maps and
  two instantiations typing into one produced `store double` on a pointer. It
  is the same rule a generic function's instantiations follow and for the same
  reason.
- **A `declare global` interface naming a builtin is not a type.** Registered
  as a shape it put a second `Array` in the table, and `type_ref` reads shapes
  before builtins, so every `Array<number>` in the program became an empty
  interface. The same holds for an `interface C` beside a `class C`.
- **`Date.now()` cannot measure a row.** At a hundred thousand rows its
  millisecond tick is ten nanoseconds a row, so every number comes out a
  multiple of ten. Repeat the whole loop twenty times inside the program and
  take the minimum over nine runs of it; the box has other worktrees on it and
  a mean is a measurement of their build.

## The rules

Commit in logical units, whole files at a time. Do not push, do not open a
pull request, do not touch `main`, and do not check `main` out: it is checked
out at `~/Workspace/tsllvm` and this session works in its own worktree.

Write the two decisions into this file as you make them, with the
measurements beside them. A decision without its number is the thing the next
session will re-litigate.
