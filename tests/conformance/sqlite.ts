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
import { constants, DatabaseSync } from "node:sqlite";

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


// `SELECT *`, whose names are the table's rather than the source's. The token
// walk over the text cannot read them and sqlite can, so with this program's
// own `CREATE TABLE` applied while compiling this is a record the compiler
// laid out too. `sqlite_schema.ts` is what that is about; what matters here is
// that the printed row is node's either way.
const star = db.prepare("SELECT * FROM people WHERE id = ?").get(1);
console.log(star);

// The lazy half of `all`. A `break` leaves the rest of the result unread, and
// the walk starts again from the top the next time.
for (const row of db.prepare("SELECT id, name FROM people").iterate()) {
  if (row.id === 3) break;
  console.log("iterate:", row.id, row.name);
}
for (const row of db.prepare("SELECT id FROM people").iterate()) console.log("again:", row.id);

// Named parameters, which node takes with the prefix and without, and mixed
// with anonymous ones: the object binds by name and what is left fills the
// parameters sqlite gave no name to, in order.
const named = db.prepare("SELECT $a AS a, :b AS b");
console.log(named.get({ a: 1, b: "two" }));
console.log(named.get({ $a: 3, ":b": "four" }));
console.log(db.prepare("SELECT ? AS p, $n AS n").get({ n: 5 }, 7));
try {
  named.get({ nope: 1 });
} catch (e) {
  console.log("unknown parameter:", e instanceof Error ? e.message : "");
}

// A TypeScript closure sqlite calls back into. There is a place to put it,
// which is what `sqlite3_create_function_v2`'s own `void *` is for, so no
// trampoline is needed and no memory has to be both writable and executable.
db.function("plus_one", (v) => (typeof v === "number" ? v + 1 : null));
console.log(db.prepare("SELECT plus_one(41) AS n").get());
db.function("shape", (v) => {
  if (v === null) return "null";
  if (typeof v === "bigint") return "bigint";
  if (typeof v === "number") return "number";
  if (typeof v === "string") return "string";
  return "bytes:" + v.length;
});
console.log(db.prepare("SELECT shape(1) AS a, shape('s') AS b, shape(NULL) AS c, shape(x'0102') AS d").get());

// An integer no double holds is a `RangeError` naming it rather than a rounded
// answer, in an argument as in a column, unless the registration asked for
// BigInts.
db.function("wide", { useBigIntArguments: true }, (v) => String(v));
console.log(db.prepare("SELECT wide(9007199254740993) AS w").get());

// The authorizer, which is the one callback whose signature does not vary.
db.setAuthorizer((action, table) =>
  action === constants.SQLITE_READ && table === "people"
    ? constants.SQLITE_DENY
    : constants.SQLITE_OK,
);
try {
  db.prepare("SELECT name FROM people").get();
} catch (e) {
  console.log("authorizer:", e instanceof Error ? e.message : "");
}
db.setAuthorizer(() => constants.SQLITE_OK);
console.log("allowed again:", db.prepare("SELECT 1 AS n").get());

// An aggregate, whose accumulator is the program's own type rather than a
// column value: `T` is what `start` settles, which is what makes
// `(acc, v) => acc + v` compile at all. It crosses into sqlite as one machine
// word, a double where it is a number and a pointer otherwise.
//
// The type argument is written because node's declaration has two overloads
// and the first takes `T` as the whole of `SQLInputValue`: `tsc` reads
// `start: 0` as a union without it, and a program this compiler accepts that
// `tsc` rejects is a bug in the same way the reverse is.
db.aggregate<number>("total", {
  start: 0,
  step: (acc, v) => acc + (typeof v === "number" ? v : 0),
});
console.log(db.prepare("SELECT total(score) AS t FROM people").get());
db.aggregate<string>("names", {
  start: "",
  step: (acc, v) => (acc === "" ? String(v) : acc + "," + String(v)),
  result: (acc) => "[" + acc + "]",
});
console.log(db.prepare("SELECT names(name) AS n FROM people").get());
// An aggregation over no rows still starts and still answers, which is what
// `sqlite3_aggregate_context` returning nothing has to be read as.
console.log(db.prepare("SELECT names(name) AS n FROM people WHERE id > 99").get());

// The session extension, which is compiled in: `SQLITE_ENABLE_SESSION` and
// `SQLITE_ENABLE_PREUPDATE_HOOK` together, the second being what the first is
// built on.
const watched = new DatabaseSync(":memory:");
watched.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT)");
const session = watched.createSession();
watched.exec("INSERT INTO t VALUES (1, 'x')");
watched.exec("INSERT INTO t VALUES (2, 'y')");
const changes = session.changeset();
console.log("changeset has bytes:", changes.length > 0);
console.log("patchset has bytes:", session.patchset().length > 0);
session.close();

const replica = new DatabaseSync(":memory:");
replica.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT)");
console.log("applied:", replica.applyChangeset(changes));
console.log(replica.prepare("SELECT id, v FROM t").all());

// The whole database as bytes and back, which is `sqlite3_serialize` and its
// inverse. The bytes are copied into sqlite's own allocator on the way in, so
// the array a program holds is its own the moment the call returns.
const bytes = watched.serialize();
const restored = new DatabaseSync(":memory:");
restored.deserialize(bytes);
console.log("restored:", restored.prepare("SELECT id, v FROM t").all().length);

// `stat` and `resetStats` are built and are not here: node 26.8.1 has them and
// `@types/node@26.4.0` does not declare them yet, and this gate holds every
// example to `tsc --strict` as well as to node. They are exercised by hand
// against node in the same way everything above is.

console.log("in a transaction:", db.isTransaction);

db.close();
