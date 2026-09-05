// tsc-diverges: TS2365 -- the arithmetic on a column declared `REAL NOT NULL`
// tsc-diverges: TS2339 -- the string method on one declared `TEXT NOT NULL`
// tsc-diverges: TS18049 -- `null` in a union a `NOT NULL` column cannot hold
// tsc-diverges: TS18048 -- and `undefined` in the same place
// A column of a `STRICT` table, read at the type sqlite guarantees.
//
// Every read below is a straight `sqlite3_column_*` with no
// `sqlite3_column_type` in front of it and no box under it, because `STRICT`
// is the one thing that makes a declared type a promise rather than a comment:
// a write of the wrong type to one is `SQLITE_CONSTRAINT` where the same write
// to any other table succeeds and the read then answers `SQLITE_TEXT`.
//
// The four `tsc` codes are all one cause and it is the point of the file.
// `@types/node` types every column as `SQLOutputValue`, which is
// `null | number | bigint | string | Uint8Array`, because a declaration cannot
// know that `score` was declared `REAL NOT NULL` in a `STRICT` table. So the
// arithmetic is TS2365 there, the string method TS2339, and the two absent
// cases TS18048 and TS18049. Both engines run every line of it: what this
// diverges from is what a `.d.ts` can say, not what node does.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec(`
  CREATE TABLE people (
    id INTEGER NOT NULL,
    name TEXT NOT NULL,
    score REAL NOT NULL,
    note TEXT
  ) STRICT;
`);
const add = db.prepare("INSERT INTO people (id, name, score, note) VALUES (?, ?, ?, ?)");
add.run(1, "ada", 99.5, "first");
add.run(2, "grace", 98, null);
add.run(3, "alan", 97.25, null);

// `NOT NULL` and `STRICT` together are the column's own type and nothing else.
let total = 0;
let initials = "";
for (const row of db.prepare("SELECT id, name, score FROM people ORDER BY id").all()) {
  total = total + row.score;
  initials = initials + row.name.slice(0, 1);
}
console.log("total:", total, "initials:", initials);

// `STRICT` without `NOT NULL` is that type or `null`, which is one test.
for (const row of db.prepare("SELECT id, note FROM people ORDER BY id").all()) {
  console.log("note:", row.id, row.note === null ? "-" : row.note.toUpperCase());
}

db.close();
