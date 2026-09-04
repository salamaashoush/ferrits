// A postgres program with no `CREATE TABLE` in it at all, which is what one
// normally looks like: the server is older than the source and was made by
// somebody else. Before `tsllvm.toml` such a program got nothing from the
// compile-time checking, the catalogue being built out of the source's own
// `CREATE TABLE` and there being none.
//
//   docker run -d --name pg -e POSTGRES_HOST_AUTH_METHOD=trust \
//     -e POSTGRES_DB=probe -p 55433:5432 postgres:17-alpine
//   psql postgres://postgres@127.0.0.1:55433/probe -f examples/sql/schema/schema.sql
//   ./target/release/tsllvm run examples/sql/schema/main.ts
import { SQL } from "tsllvm:sql";

const db = new SQL(process.env.PGURL ?? "postgres://postgres@127.0.0.1:55433/probe");

// `SELECT *` has no column list in its text, so what says what the row holds
// is `schema.sql`. The row is a record the compiler laid out and each cell is
// one member rather than five: the arithmetic and the string method need no
// `typeof` in front of them.
for (const row of db.prepare("SELECT * FROM people ORDER BY id").all()) {
  console.log(row.id + 1, row.name.toUpperCase(), row.score * 2, row.note);
}

// A join, whose names are in neither the text nor the source.
const wanted = 1;
for (const row of db`SELECT p.name, t.tag FROM people p JOIN tags t ON p.id = t.person WHERE p.id = ${wanted}`) {
  console.log(row.name.length, row.tag.toUpperCase());
}

// The last use of the connection being a query is the shape that used to be a
// use-after-free: a cached statement's count is persistent and does not hold
// the connection, so liveness released the socket before the binds ran. The
// lowering reads the connection again at the end of the walk now.
console.log(db`SELECT count(*) AS n FROM people`);
