# Two things a program cannot say yet, and one of them TypeScript already can

Both are the same question asked twice: **what may a program add to a surface
the compiler laid out, and when is it checked?** One asks it of a database
schema and one asks it of a type. Neither has an answer here today, and
TypeScript has an answer to the second already, which is what makes it a
divergence rather than a gap.

This is a research brief before it is an implementation brief. Item 0 is
reading, item 1 is a written decision, and nothing should be built before that
decision is in this file with its measurements beside it.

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
3. `src/api/sqlite.rs::result_columns`, which is the whole of what the compiler
   currently knows about SQL: a conservative token walk that answers the
   result column names or `None`. It knows no types and no schema. Read
   `column_name` and the `DENY`-shaped refusals around it, and read
   `runtime/sqlite.c::ts_sqlite_pin_columns`, which is what makes trusting it
   sound.
4. `src/infer/expr.rs::extension_write` (about line 1701). This is the
   refusal item 2 is about, and it is already written, already precise, and
   already names the file a member would go in. Whatever replaces it has to be
   at least as good at saying no.
5. `src/api/mod.rs` from the top through `members!`, `MODULES`, `LIBRARIES`
   and `PREFIX_ONLY`. `LIBRARIES` is the mechanism nobody has connected to
   item 2 yet: a surface that is TypeScript rather than a table, compiled with
   the program that imports it. `lib/tui/` and `lib/test/` are what it looks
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

Re-run anything you intend to design against.

- `db.prepare("SELECT id, name FROM t")` answers a statement whose row is a
  **record laid out by the compiler**, with `id` and `name` at known offsets.
  The cell type is one interned union, `null | number | bigint | string |
  Uint8Array`, for every column: sqlite is dynamically typed and nothing here
  knows a column is an `INTEGER`.
- `SELECT *`, a compound select and a computed string each answer node's own
  `Record<string, SQLOutputValue>` instead, which is a hash table and a
  `sqlite3_column_name` per cell.
- A column name the compiler read wrongly is caught at `prepare` by
  `ts_sqlite_pin_columns`, once per statement. Nothing checks that the table
  exists, that the column exists, or that the SQL parses, until the program
  runs.
- `declare global { interface Array<T> { last(): T } }` plus
  `Array.prototype.last = ...` is **refused by name** with the message in
  `extension_write`, which names `src/api/array.rs` as where the line goes.
- `declare module "node:path" { function twice(p: string): string }` is
  accepted as a declaration and then `import { twice } from "node:path"` says
  `twice` is not exported by `node:path`. The augmentation is read and
  ignored, which is the worst of the three possible answers.
- `class Point { x = 1 }` beside `interface Point { y: number }` **compiles**.
  Class-and-interface merging already works, which is a useful floor: part of
  declaration merging is here and nobody wrote it down.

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

**Decide, and write the decision here with what it cost:**

1. **Where the schema comes from.** A `.sql` file named in `tsconfig` or
   beside the source; the migrations directory; an actual `.db` file; or a
   `CREATE TABLE` the program itself runs and the compiler reads out of its
   own source. The last is the most interesting and the least general.
2. **What is checked.** Parsing is free and is the floor: `sqlite3_prepare_v2`
   against an in-memory database with the schema applied answers every syntax
   error and every missing table or column, with sqlite's own message. That
   alone is most of sqlx's value and needs no type system work at all.
3. **What is typed.** `sqlite3_column_decltype` gives the declared type of a
   result column, which for a plain `SELECT a FROM t` is the column's own.
   Narrowing the cell union from five members to one on that basis is where
   the speed is: a `number` column stops being a boxed tagged value and the
   row becomes a record of doubles. Measure it against the 200 ns/row a point
   `get` costs now.
4. **Whether a wrong hint is a bug.** sqlite will happily store a string in an
   `INTEGER` column. If the compiler types that column `number` and the
   database holds a string, what happens? A run-time check that throws is
   honest and costs a branch per cell; trusting it is fast and is a
   divergence; `STRICT` tables make the hint a guarantee and are a sqlite
   feature the schema can opt into. **This is the decision the whole item
   turns on.** Write down which, and why, before writing code.
5. **What a program without a schema gets.** Today's answer, unchanged, is a
   perfectly good one: names from the source, types from the union. Whatever
   is built must not make the schema mandatory.

The bar: a wrong table name, a wrong column name and a syntax error are each a
compile error naming the thing, with sqlite's own message and the offset in
the source string. A `SELECT` over a `STRICT` table binds and reads a column
at its declared type with no tag and no box, and `benchmarks/sqlite/run.sh`
shows the difference against the C floor it already prints.

## Item 2: what a program may add to a surface

TypeScript has four mechanisms and this compiler has to answer all four,
because a program that uses one is a program `tsc` accepts.

    interface merging      declare global { interface Array<T> { last(): T } }
    module augmentation    declare module "node:path" { export function x(): void }
    class + interface      class C {} + interface C { extra: number }     works today
    namespace merging      namespace N {} + namespace N {}

Read those four as one question: **a name declared twice is one thing with the
members of both.** That is not a runtime feature, it is a checker feature, and
this compiler's checker is where it belongs.

The three languages worth stealing from, and what each would cost here:

- **Swift extensions.** `extension Array { func last() -> Element? }` adds a
  method to a type you do not own, resolved statically, with no runtime
  dispatch and no object mutated. This is the closest fit to what this
  compiler already does: a member is a line in a table, and an extension is a
  line the *program* contributes rather than `src/api/`. `LIBRARIES` is
  already the mechanism for a surface written in TypeScript.
- **Rust traits with the orphan rule.** The rule exists to stop two crates
  adding the same method to the same type and disagreeing. Whole-program
  compilation makes that a smaller problem here than in Rust: every extension
  is visible at once, so a collision is a compile error naming both files
  rather than an unsound program. Say so in the design.
- **Kotlin and C# extension methods.** Both resolve statically and neither
  touches the receiver. Both also have the property that matters most here:
  an extension is *not* visible where it was not imported, which is what stops
  one file's `Array.prototype.last` from changing what every other file means.

**Decide, and write the decision here:**

1. **Whether the surface stays one table.** `src/api/` is the inventory of
   everything, and `abi-check` holds it against the runtime. An extension the
   program declares is a member in that table for one compilation. Either the
   table grows a per-program layer, or extensions live somewhere else and the
   lookup asks two places. The second is a second source of truth, which is
   the thing `src/api/mod.rs`'s own header argues against.
2. **What the body is.** A TypeScript function compiled with the program is
   the obvious answer and is what `LIBRARIES` already does. Then
   `[1,2,3].last()` is a direct call to a known function, which is faster than
   node's property lookup and is the same argument as everything else here.
3. **Whether the value is mutated.** It must not be. `Array.prototype.last =
   f` cannot work: the layout is fixed, there is no prototype object at run
   time, and a program that reads `"last" in Array.prototype` is asking a
   question the compiler answers. So the *declaration* is what registers the
   extension and the assignment stays refused. Check that against what `tsc`
   requires: a `declare global` with no assignment beside it is a lie in
   TypeScript, so decide what this compiler accepts and make
   `conformance.sh`'s `tsc --strict` half agree.
4. **What a polyfill does.** `examples/modules/polyfill/` is the shape that
   works today: a feature test that folds. An extension mechanism must not
   break it, and ideally makes `if (!("last" in Array.prototype)) { ... }`
   fold the same way.
5. **Module augmentation.** `declare module "node:path"` adding a member to a
   builtin is the same mechanism pointed at `MODULES` instead of at a
   prototype. It is currently read and ignored, which is the one behaviour
   that is indefensible: make it either work or refuse by name, and refusing
   is a one-line change that should land first whatever else is decided.

The bar: `tsc --strict` and this compiler agree about every program in
`examples/`, a program that adds a member and calls it produces the same output
under node and bun, and two files adding the same member is a compile error
naming both.

## Rejected already, so it is not re-litigated

- **A prototype object at run time.** There is none, and adding one puts a
  hash lookup in front of every method call in every program. The whole
  argument of this compiler is that a member is resolved while compiling.
- **A dynamic tier for extended objects.** Same reason, and it would make the
  `unknown` machinery the default rather than the exception.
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
where item 1's number goes.

## The traps

- **`just ready` is not re-entrant across worktrees.** Other sessions are live
  on this repo and the gate locks on a shared cache. Do not start one while
  another is running, and read `READY_EXIT` rather than the exit code of a
  backgrounded pipeline.
- **A runtime `.c` change needs `cargo build`, not `just warm`.**
- **A define that changes a vendored header has to reach every unit that
  includes it.** `SQLITE_DEFINES` in `src/main.rs` is the one place they are
  written and four things read it, including `runtime/tests/run.sh` with
  `sed`. Adding a schema reader to the compiler means the *compiler* links
  sqlite too, which it does not today: that is a build change, not a code
  change, and `build.rs`'s header comment is where the argument lives.
- **`ts_obj_dup` is not every type's dup.** A count lives where the type says:
  `rc::counting_ops` is the answer, and an interned string literal has no
  header at all.
- **A member declared `Todo` that a program reaches is an error naming it.**
  That is the working loop, not a gap to hide: declare the whole surface of
  whatever is designed, including what is not built.
- **`tsc` is half the gate.** A mechanism this compiler accepts that `tsc`
  rejects is a bug in the same way the reverse is, and both items here are
  squarely in that territory. `@types/node` is pinned in `package.json` and is
  sometimes behind node itself; when it is, say so rather than working around
  it.

## The rules

Commit in logical units, whole files at a time. Do not push, do not open a
pull request, do not touch `main`, and do not check `main` out: it is checked
out at `~/Workspace/tsllvm` and this session works in its own worktree.

Write the two decisions into this file as you make them, with the
measurements beside them. A decision without its number is the thing the next
session will re-litigate.
