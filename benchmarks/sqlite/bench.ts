// A hundred thousand rows, three ways, against the C underneath all of them.
//
// The C column is the floor and it is what the two interesting numbers are
// measured against. `insert` and `point get` are the same work in every row of
// the table: bind, step, read. `select all` is not, and that is the point of
// having it here: C reads two columns into two locals and builds nothing,
// while every engine below builds an object per row. Node spends 371 of its
// 424 nanoseconds there walking `sqlite3_column_name` and hashing a key per
// cell, which is the loop this compiler does not have.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, v REAL)");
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

const all = db.prepare("SELECT id, name, v FROM t");
all.all();
t = Date.now();
const rows = all.all();
console.log("sqlite_all:" + (Date.now() - t));
console.log("check:" + acc + " " + rows.length);
