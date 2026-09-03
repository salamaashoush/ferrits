// The same three measurements through bun's own client, which is the one this
// is measured against: it speaks the protocol itself rather than going through
// libpq, and it builds a JavaScript object per row.
import { SQL } from "bun";

const url = process.env.PGURL ?? "postgres://postgres@127.0.0.1:55433/probe";
const sql = new SQL(url);
const N = 100000;
const R = 20;

let rows: any = await sql`SELECT id, name, v FROM t`;
let t = Date.now();
for (let r = 0; r < R; r++) rows = await sql`SELECT id, name, v FROM t`;
console.log("pg_all:" + (Date.now() - t));

// The same inserts, one await a row and then batched with `Promise.all`,
// which is how a bun program asks for concurrency. Both inside a transaction.
await sql`DROP TABLE IF EXISTS wb`;
await sql`CREATE TABLE wb (id integer NOT NULL, name text NOT NULL, v double precision NOT NULL)`;
t = Date.now();
await sql.begin(async (tx: any) => {
  for (let i = 0; i < N; i++) await tx`INSERT INTO wb (id, name, v) VALUES (${i}, ${"row-" + i}, ${i * 1.5})`;
});
console.log("pg_insert:" + (Date.now() - t));

await sql`TRUNCATE wb`;
t = Date.now();
let put = 0;
await sql.begin(async (tx: any) => {
  for (let b = 0; b < N; b += 1000) {
    const batch = [];
    for (let i = b; i < b + 1000; i++)
      batch.push(tx`INSERT INTO wb (id, name, v) VALUES (${i}, ${"row-" + i}, ${i * 1.5})`);
    await Promise.all(batch);
    put = put + batch.length;
  }
});
console.log("pg_pipe:" + (Date.now() - t));
// bun has no `COPY`, so the column it would go in is empty.
console.log("pg_copy:-");
await sql`DROP TABLE wb`;

for (let w = 0; w < 20000; w++) await sql`SELECT name, v FROM t WHERE id = ${w % N}`;
t = Date.now();
let acc = 0;
for (let i = 0; i < N; i++) {
  const r: any = await sql`SELECT name, v FROM t WHERE id = ${i}`;
  if (r.length === 1) acc = acc + r[0].v;
}
console.log("pg_get:" + (Date.now() - t));
console.log("check:" + acc + " " + rows.length + " " + put + " -");
await sql.close();
