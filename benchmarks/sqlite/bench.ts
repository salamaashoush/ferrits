// A hundred thousand rows, four ways, against the C underneath all of them.
//
// The C column is the floor and it is what the interesting numbers are
// measured against. `insert` and `point get` are the same work in every row of
// the table: bind, step, read. The last two are not, and that is the point of
// having them here: C reads the columns into locals and builds nothing, while
// every engine below builds an object per row. Node spends 371 of its 424
// nanoseconds there walking `sqlite3_column_name` and hashing a key per cell,
// which is the loop this compiler does not have.
//
// `strict all` is the same statement over a `STRICT` table, which changes
// nothing for C and nothing for either engine: sqlite is dynamically typed and
// a row is still built a cell at a time by asking each what it is. What it
// changes here is that the declared type is a promise sqlite enforces at every
// write, so each cell is one `sqlite3_column_*` with no `sqlite3_column_type`
// in front of it and no box under it.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, v REAL)");
db.exec("CREATE TABLE s (id INTEGER NOT NULL, name TEXT NOT NULL, v REAL NOT NULL) STRICT");
const ins = db.prepare("INSERT INTO t (id, name, v) VALUES (?, ?, ?)");
const N = 100000;

let t = Date.now();
db.exec("BEGIN");
for (let i = 0; i < N; i++) ins.run(i, "row-" + i, i * 1.5);
db.exec("COMMIT");
console.log("sqlite_insert:" + (Date.now() - t));

const get = db.prepare("SELECT name, v FROM t WHERE id = ?");
// A warmup, so a JIT is measured warm and this compiler is measured the same.
for (let w = 0; w < 20000; w++) get.get(w % N);
t = Date.now();
let acc = 0;
for (let i = 0; i < N; i++) {
  const r = get.get(i);
  if (r !== undefined && typeof r.v === "number") acc += r.v;
}
console.log("sqlite_get:" + (Date.now() - t));

// Twenty passes rather than one. A hundred thousand rows of this cost about
// five milliseconds, and `Date.now()` ticks in whole ones, so a single pass
// quantises to ten nanoseconds a row and the two columns below differ by less
// than that.
const R = 20;
const all = db.prepare("SELECT id, name, v FROM t");
let rows = all.all();
t = Date.now();
for (let r = 0; r < R; r++) rows = all.all();
console.log("sqlite_all:" + (Date.now() - t));

// The same rows in a table whose types sqlite enforces.
db.exec("INSERT INTO s SELECT id, name, v FROM t");
const strict = db.prepare("SELECT id, name, v FROM s");
let srows = strict.all();
t = Date.now();
for (let r = 0; r < R; r++) srows = strict.all();
console.log("sqlite_strict:" + (Date.now() - t));
console.log("check:" + acc + " " + rows.length + " " + srows.length);
