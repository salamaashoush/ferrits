// postgres, over the protocol rather than over libpq.
//
// Not under `tests/conformance/` and not in `just conformance`'s lists, for the
// reason `examples/raylib/` is not: it needs something the gate cannot have, and
// here that is a server. `benchmarks/postgres/run.sh` starts one in docker and
// is where this is exercised.
//
//   docker run -d --name pg -e POSTGRES_HOST_AUTH_METHOD=trust \
//     -e POSTGRES_DB=probe -p 55433:5432 postgres:17-alpine
//   ./target/release/ferrits run tests/sql/hello.ts
//
// What to look at is the row. `SELECT id, name, v` has its column list written
// out, so the row is a record this compiler laid out and each field is a load
// at an offset it chose; `SELECT *` answers a hash table instead, which is what
// every other client answers for every statement there is. Measured on a
// hundred thousand rows, that is 98 nanoseconds a row against a floor of 92 for
// a client that builds nothing at all, and 122 for bun's. The bigger number is
// `runMany` at the bottom.
import { SQL, SQLConnection } from "ferrits:sql";

const url = process.env.PGURL ?? "postgres://postgres@127.0.0.1:55433/probe";

// `sslmode` is libpq's own word and its own meaning: `prefer` is the default
// and asks for TLS without checking the certificate, `require` insists on the
// record layer and still does not check, and `verify-full` is the one that
// authenticates the server. Every managed postgres wants one of the last two.
//
// `max` is how many connections this may open and defaults to one, so what
// this line makes is a pool of exactly one socket and everything below it
// behaves as it did before there was a pool. The bottom of the file is what
// the other number buys.
const db = new SQL(url);

db.exec("DROP TABLE IF EXISTS people");
db.exec(`
  CREATE TABLE people (
    id integer PRIMARY KEY,
    name text NOT NULL,
    score double precision NOT NULL,
    note text,
    seen timestamptz NOT NULL DEFAULT now(),
    exact numeric NOT NULL DEFAULT 0
  )
`);

// A parameter's type is known where it is bound, so each of these is one
// `ts_pg_bind_*` call and nothing between them. Every parameter goes over as
// text and postgres casts it from the type it declared for that position,
// which `Describe` read at `prepare`.
const add = db.prepare("INSERT INTO people (id, name, score, note) VALUES ($1, $2, $3, $4)");
console.log(add.run(1, "ada", 99.5, "first"));
console.log(add.run(2, "grace", 98, null));
console.log(add.run(3, "alan", 97.25, null));

// A laid-out row: `id`, `name` and `score` are at offsets the compiler chose
// and `ts_pg_pin_columns` held the prediction against what postgres named,
// once, at `prepare`.
for (const row of db.prepare("SELECT id, name, score FROM people ORDER BY id").all()) {
  console.log(row.id, row.name, row.score);
}

// A parameter, and the row that answers or does not.
const one = db.prepare("SELECT name, note FROM people WHERE id = $1");
console.log(one.get(2));
console.log(one.get(99));

// A `SELECT *` is a record the compiler laid out too, and that is the binder
// rather than the token walk: the column list is not in the text at all, so
// what says what the row holds is the `CREATE TABLE` above, read while
// compiling by postgres's own parser. Measured on a hundred thousand rows,
// that is 91 nanoseconds a row against 180 for the hash table a statement
// nobody could read still answers, and the floor is 90.
//
// The cell of each field is one member rather than five, so the arithmetic and
// the string method below need no `typeof` in front of them. What the compiler
// predicted is held against what postgres described, names and types both, so
// a database that is not the one this source describes stops the program by
// name rather than reading one column's bytes as another column's type.
const star = db.prepare("SELECT * FROM people WHERE id = 1").get();
if (star !== undefined) {
  console.log(star.id + 1, star.name.toUpperCase(), star.score * 2, star.note);
  // A `timestamptz` is a `Date`, which is the one narrowing that changes what
  // goes on the wire: the column is asked for binary, so what arrives is a
  // count of microseconds rather than whatever `DateStyle` would have printed.
  // A `numeric` deliberately stays a `string` beside it, because the digits
  // postgres printed are exact and a double is not.
  console.log(star.seen instanceof Date, typeof star.exact);
}

console.log(db.prepare("UPDATE people SET score = score + 1 WHERE id > $1").run(1));

// The same statement over many rows, with every `Bind` and `Execute` on the
// wire before any answer is read. This is where a postgres client has an order
// of magnitude in it and a `SELECT` does not: measured on a hundred thousand
// rows in one transaction, 12.8 microseconds a row for the loop above and 1.9
// for this, against 6.3 for bun's fastest form.
//
// The rows are tuples rather than arrays because a tuple says which parameter
// is which type, so the binds are the same straight line `run` emits. An
// `Array<(string | number)[]>` is a compile error naming what it wants.
// bun's own spelling, and the reason the API is a template rather than a
// string: the static strings are the statement and the substitutions are the
// values, so `${}` is a `$1` in the text and a bind beside it. An injection is
// unwritable rather than discouraged.
//
// The text is a constant, so the statement is prepared once for the whole
// program and kept on the connection: a loop of these costs 16.9 microseconds
// a row, which is what the same query through `prepare` costs and 22.3 is what
// bun costs. `await` on one works and answers the same rows, so a program
// written against bun's asynchronous shape compiles here unchanged.
const wanted = 2;
for (const row of db`SELECT id, name FROM people WHERE id = ${wanted}`) {
  console.log("template:", row.id, row.name);
}
const dodgy = "1; DROP TABLE people";
console.log(db`SELECT count(*) AS n FROM people WHERE name = ${dodgy}`);

// bun's `sql(obj)` and `sql(array)`, which are the two places the *statement*
// still has to say something about a substitution. The object's properties are
// known while compiling, so the columns are, and an array goes over as one
// parameter: `id = ANY($1)` is one statement whatever it holds where the
// `IN ($1, $2, $3)` bun writes is a different one for every length.
db`INSERT INTO people ${db({ id: 7, name: "edsger", score: 93, note: null })}`;
db`UPDATE people SET ${db({ score: 94 })} WHERE id = ${7}`;
console.log(db`SELECT id, name, score FROM people WHERE id IN ${db([1, 7])} ORDER BY id`);

const more: [number, string, number, string | null][] = [
  [4, "edsger", 96, "queued"],
  [5, "barbara", 95, null],
  [6, "katherine", 94, null],
];
console.log(add.runMany(more));

// And the fastest of the three, which is what postgres can actually do: no
// `Bind`, no plan and no round trip a row, because the server reads a stream
// and puts it straight into the table's pages. On a hundred thousand rows,
// 0.27 microseconds a row against `runMany`'s 1.9 and bun's 6.6, and bun has
// no `COPY` at all.
//
// The table and the columns are written out because a `COPY` takes no
// parameters: a name that came from a value would go into the statement
// itself, which is the one thing every other member here makes unwritable.
const bulk: [number, string, number, string | null][] = [
  [8, "tony", 92, null],
  [9, "john", 91, "last"],
];
console.log(db.copy("people", ["id", "name", "score", "note"], bulk));
console.log(db.prepare("SELECT count(*) AS n FROM people").get());

// The same rows read positionally: a tuple per row rather than a record, so a
// program that wants the columns and not their names pays for neither. It is a
// member with its own result type rather than bun's `setReturnArrays` mode,
// because what a statement answers is its *type* here and a call cannot change
// one a program is already compiled against. Position 0 is a number and
// position 1 a string, so neither needs narrowing.
for (const row of db.prepare("SELECT id, name FROM people ORDER BY id").values()) {
  console.log(row[0] + 1000, row[1].toUpperCase());
}

// A transaction, committed where the body returns and rolled back where it
// throws. The rollback is a landing pad of the lowering's own, which is why
// this is a member rather than three `exec`s somebody remembers to write: a
// transaction that does not roll back on the way out is worse than none.
db.begin((tx) => {
  tx`UPDATE people SET score = score + ${1} WHERE id = ${1}`;
});
try {
  db.begin((tx) => {
    tx`UPDATE people SET score = ${0}`;
    throw new Error("changed my mind");
  });
} catch (e) {
  console.log("rolled back:", e instanceof Error ? e.message : "");
}
console.log(db`SELECT id, score FROM people WHERE id = ${1}`);

// A query in a body that can suspend goes to the pool and yields the loop, and
// the same query in a script blocks on its caller. One expression, two shapes,
// and the program writes neither: no type changes, so `await` on a query and a
// `for...of` over one both mean what they did.
//
// Measured, a 200-millisecond query awaited here lets a ten-millisecond timer
// through and the same query in a script lets none through.
async function busy(): Promise<number> {
  const rows = await db`SELECT count(*) AS n FROM people`;
  const one = rows[0];
  return one !== undefined && typeof one.n === "number" ? one.n : -1;
}
console.log("awaited:", await busy());

db.exec("DROP TABLE people");
db.close();

// The pool, which is the answer to the one thing a single connection cannot
// do. One connection is one conversation, and that is the protocol's rule
// rather than this client's: a second `Bind` while the first `Execute` is
// unanswered has nowhere for its rows to go. So a server with two requests in
// flight needs two connections, and `max` is how many there may be.
//
// A query borrows one for exactly as long as its conversation lasts and gives
// it back at the `ReadyForQuery` that ends it, which `runtime/pg.c` does
// rather than a landing pad here: the release has to happen where the query
// throws as well, and C is what knows where a conversation ends.
const pool = new SQL(url, { max: 4 });

async function sleeper(): Promise<number> {
  const rows = await pool`SELECT pg_sleep(0.2) IS NULL AS ok`;
  return rows.length;
}

// Four two-hundred-millisecond queries against four connections take one round
// rather than four. Measured on this machine, the same four take 4 rounds at
// `{ max: 1 }`, 2 at `{ max: 2 }` and 1 at `{ max: 4 }`: a body that finds the
// pool full waits for a connection rather than being refused, which is what
// the pool is for.
const began = Date.now();
const four = await Promise.all([sleeper(), sleeper(), sleeper(), sleeper()]);
console.log("rounds:", Math.round((Date.now() - began) / 200), "of", four.length);

// A transaction pins one connection for its whole body, because several
// statements have to reach the same session; the pool goes on handing the
// others out meanwhile. That is what the second type is: `tx` is a
// `SQLConnection` and `pool` is the set, so which of the two a query is
// written on decides whether it borrows or uses what it was given.
function inside(tx: SQLConnection): void {
  tx.exec("CREATE TEMP TABLE scratch (v integer)");
  tx.exec("INSERT INTO scratch VALUES (1)");
  console.log("in the transaction:", tx`SELECT count(*) AS n FROM scratch`);
  console.log("and meanwhile:", pool`SELECT 1 AS elsewhere`);
}
pool.begin(inside);

// `reserve` is the same thing unscoped, and `begin` is the one to reach for: a
// connection reserved and never released stays out of the pool until the pool
// closes, there being no finaliser here that runs at the end of a scope.
const held = pool.reserve();
console.log("reserved:", held`SELECT 2 AS n`);
held.release();

// `LISTEN`, which is the one thing here that no query answers: postgres sends
// a notification down a session that asked for one, at any time and outside
// any answer, so what receives it is the event loop. One connection out of the
// pool carries every channel a program listens on, which is what a session is
// for, and it is never a connection a query runs on; `max` is what leaves room
// for it. `NOTIFY` is an `exec` and needs nothing of its own.
//
// The channel is a value rather than a literal, unlike `copy`'s table name,
// because quoting an identifier is a total escape: there is nothing a name
// could carry that would leave it and reach the statement.
let heard = 0;
pool.listen("hello", (payload) => {
  heard++;
  console.log("heard:", payload, heard);
  // The last `unlisten` takes the descriptor off the loop and gives the
  // connection back, which is what lets a program that has stopped listening
  // exit at all: a watched descriptor is work the loop counts.
  //
  // The pool closes here rather than at the end of the file, and that is the
  // ordering being shown: a notification is delivered by the loop, and the
  // loop runs after this body has returned. Closing below would have stopped
  // listening before the first one arrived.
  if (heard === 2) {
    pool.unlisten("hello");
    pool.close();
  }
});
pool.exec("NOTIFY hello, 'first'");
pool.exec("NOTIFY hello, 'second'");
