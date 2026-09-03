// bun-diverges: bun's own inspector breaks every object across lines, quotes a
// string with `"` and leaves a trailing comma, where node keeps a short object
// on one line. Every value below is the same in both.
// `node:sqlite`, and the two places this compiler does not do what node does
// to reach the same answer.
//
// A `SELECT` whose column list is written out has its arity and its names
// before the program runs, so a row is a record the compiler laid out and the
// reads are stores at known offsets. Node walks `sqlite3_column_name` and
// hashes a key per cell, which is 371 of the 424 nanoseconds a row costs
// there. And an argument's type is known where it is bound, so `run(i, s, v)`
// is three `sqlite3_bind_*` calls with nothing between them.
//
// What has to be the same is everything below: a row is an object with no
// prototype, a BLOB is a `Uint8Array`, an absent column metadata field is
// `null` rather than `undefined`, and an integer no double can hold throws
// rather than rounding.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
console.log("in memory, so no file:", db.location());

db.exec(`
  CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT, score REAL, tag BLOB);
`);

const insert = db.prepare("INSERT INTO people (id, name, score, tag) VALUES (?, ?, ?, ?)");
console.log(insert.run(1, "ada", 99.5, new Uint8Array([1, 2, 3])));
console.log(insert.run(2, "grace", 98, new Uint8Array([4])));
console.log(insert.run(3, "alan", 97.25, null));

// A row, printed. Node makes it without a prototype and says so.
const one = db.prepare("SELECT id, name, score FROM people WHERE id = ?").get(2);
console.log(one);

// Every row, and a field read off each. The column list is written out, so
// each of these is a load at an offset rather than a lookup by name.
const rows = db.prepare("SELECT id, name, score, tag FROM people").all();
console.log("rows:", rows.length);
for (const row of rows) {
  console.log(row.id, row.name, row.score, row.tag);
}

// An alias is the column's name, and a qualified reference is its last
// component, both of which sqlite decides and this has to agree with.
const aliased = db.prepare("SELECT people.name AS who, score * 2 AS doubled FROM people").all();
for (const r of aliased) console.log(r.who, r.doubled);

// The metadata, where four of the five are null for a column that is an
// expression rather than a table's.
console.log(db.prepare("SELECT id, name FROM people").columns());
console.log(db.prepare("SELECT count(id) AS n FROM people").columns());

// A statement is reset between calls, so a parameter nobody bound reads as
// null rather than as whatever the call before left there.
const pair = db.prepare("SELECT ?1 AS a, ?2 AS b");
console.log(pair.get(1, 2));
console.log(pair.get(9));
console.log(pair.get());

// The two error paths a program can actually hit.
try {
  db.exec("SELECT nope");
} catch (e) {
  console.log("bad sql:", e instanceof Error, e instanceof Error ? e.message : "");
}
try {
  db.prepare("SELECT 9223372036854775807 AS big").get();
} catch (e) {
  console.log("too large:", e instanceof Error ? e.message : "");
}

db.close();
