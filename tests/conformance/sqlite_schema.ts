// bun-diverges: bun's own inspector breaks every object across lines, quotes a
// string with `"` and leaves a trailing comma, where node keeps a short object
// on one line. Every value below is the same in both.
// SQL checked while this program compiled, against the schema the program
// itself carries.
//
// Every statement below was prepared by sqlite before this file was built,
// against a `:memory:` database with these `CREATE TABLE`s applied, which is
// the one schema that cannot be stale: the program makes the database it then
// queries. A wrong table, a wrong column, a syntax error and an ambiguous
// column each stop the build with sqlite's own message and the offset it
// points at, which `examples/types/sql_*.ts` pin one at a time.
//
// What that buys here is the names. `SELECT *`, a join and an aggregate say
// nothing about what they answer, so each used to be node's own record, which
// is a hash table and a `sqlite3_column_name` per cell; with the schema
// applied `sqlite3_column_name` answers for all of them while compiling and
// the row is a record this compiler laid out. `ts_sqlite_pin_columns` still
// holds the prediction against sqlite's own at `prepare`, and it is easier to
// trust now: the prediction comes from the same library that confirms it.
//
// The other half, a column read at the type a `STRICT` table guarantees, is
// `sqlite_strict.ts`, which is a program `tsc` cannot type.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");

db.exec(`
  CREATE TABLE people (
    id INTEGER NOT NULL,
    name TEXT NOT NULL,
    score REAL NOT NULL,
    note TEXT
  ) STRICT;
  CREATE TABLE loose (id INTEGER, tag TEXT);
`);

const add = db.prepare("INSERT INTO people (id, name, score, note) VALUES (?, ?, ?, ?)");
add.run(1, "ada", 99.5, "first");
add.run(2, "grace", 98, null);
add.run(3, "alan", 97.25, null);
db.prepare("INSERT INTO loose (id, tag) VALUES (?, ?)").run(1, "x");

// A star, whose names are the table's rather than the source's.
for (const row of db.prepare("SELECT * FROM people WHERE id = 1").all()) {
  console.log("star:", row.id, row.name, row.score, row.note);
}

// A join and an aggregate, neither of which a walk over the text could name.
const joined = db
  .prepare("SELECT people.name AS who, loose.tag AS tag FROM people JOIN loose ON people.id = loose.id")
  .all();
for (const r of joined) console.log("joined:", r.who, r.tag);
console.log(db.prepare("SELECT count(*) AS n, max(score) AS best FROM people").get());

// An expression with no alias, whose name is sqlite's own rendering of the
// source text. Guessing that was exactly what the token walk refused to do,
// and it is not a guess now.
console.log(db.prepare("SELECT score * 2 FROM people WHERE id = 1").get());

// The right side of an outer join reads null however the column was declared.
for (const r of db
  .prepare("SELECT people.id, loose.tag FROM people LEFT JOIN loose ON people.id = loose.id ORDER BY people.id")
  .all()) {
  console.log("outer:", r.id, r.tag);
}

// A table that is not `STRICT` promises nothing: its declared type is a hint
// sqlite will contradict on request, so the cell stays the union it was.
const one = db.prepare("SELECT id, tag FROM loose").get();
console.log("loose:", typeof one?.id, typeof one?.tag);

// A function the program registers exists for the statement that calls it, so
// this prepares while compiling rather than failing on a name sqlite has never
// heard of.
db.function("shout", (v) => (typeof v === "string" ? v.toUpperCase() : null));
console.log(db.prepare("SELECT shout(name) AS loud FROM people WHERE id = 1").get());

// A database this compiler cannot have seen keeps what it always had: the
// bytes decide the schema, so nothing here is checked against one and the
// statement answers node's own record.
const restored = new DatabaseSync(":memory:");
restored.deserialize(db.serialize());
console.log("restored:", restored.prepare("SELECT id, name FROM people").all().length);

db.close();
