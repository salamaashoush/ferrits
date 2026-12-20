// A hundred thousand rows out of postgres, against the wire underneath it.
//
// The floor column is the point of this one. `floor.c` speaks the same
// protocol, walks the same message framing and builds nothing at all, so it is
// what the transport and the server cost together and no client can go below
// it. What the row column adds to that is one record per row with its fields
// at offsets the compiler chose, which is the whole of what this compiler does
// differently: postgres names every result column in its `RowDescription` and
// a `SELECT` whose column list is written in the source has those names before
// the program runs, so a field read is a load rather than a hash lookup.
import { SQL } from "ferrits:sql";

const url = process.env.PGURL ?? "postgres://postgres@127.0.0.1:55433/probe";
const db = new SQL(url);
const N = 100000;
const R = 20;

// Twenty passes rather than one: a pass over a hundred thousand rows is about
// nine milliseconds and `Date.now()` ticks in whole ones.
const all = db.prepare("SELECT id, name, v FROM t");
let rows = all.all();
let t = Date.now();
for (let r = 0; r < R; r++) rows = all.all();
console.log("pg_all:" + (Date.now() - t));

// A hundred thousand inserts, one round trip at a time and then pipelined.
// This is the only large number left in a postgres client: at 18.3
// microseconds a round trip, the serial loop is the round trip and nothing
// else, and `runMany` puts every `Bind` and `Execute` on the wire before it
// reads an answer. Both inside one transaction, so what is measured is the
// client rather than the write-ahead log.
db.exec("DROP TABLE IF EXISTS w");
db.exec("CREATE TABLE w (id integer NOT NULL, name text NOT NULL, v double precision NOT NULL)");
const ins = db.prepare("INSERT INTO w (id, name, v) VALUES ($1, $2, $3)");
const batch: [number, string, number][] = [];
for (let i = 0; i < N; i++) batch.push([i, "row-" + i, i * 1.5]);

db.exec("BEGIN");
t = Date.now();
for (let i = 0; i < N; i++) ins.run(i, "row-" + i, i * 1.5);
console.log("pg_insert:" + (Date.now() - t));
db.exec("COMMIT");

db.exec("TRUNCATE w");
db.exec("BEGIN");
t = Date.now();
const put = ins.runMany(batch);
console.log("pg_pipe:" + (Date.now() - t));
db.exec("COMMIT");
// `COPY t (a, b) FROM STDIN`, which is the fastest way rows go into postgres:
// no `Bind`, no plan and no round trip a row, because the server reads a
// stream and puts it straight into the table's pages. bun has no COPY at all.
db.exec("TRUNCATE w");
t = Date.now();
const copied = db.copy("w", ["id", "name", "v"], batch);
console.log("pg_copy:" + (Date.now() - t));
db.exec("DROP TABLE w");

// A point read, which is a round trip and an index lookup and almost nothing
// else: what it measures is how much a client puts in front of the socket.
const get = db.prepare("SELECT name, v FROM t WHERE id = $1");
for (let w = 0; w < 20000; w++) get.get(w % N);
t = Date.now();
let acc = 0;
for (let i = 0; i < N; i++) {
  const r = get.get(i);
  if (r !== undefined && typeof r.v === "number") acc = acc + r.v;
}
console.log("pg_get:" + (Date.now() - t));
console.log("check:" + acc + " " + rows.length + " " + put.changes + " " + copied.changes);
db.close();
