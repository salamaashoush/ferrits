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

for (let w = 0; w < 20000; w++) await sql`SELECT name, v FROM t WHERE id = ${w % N}`;
t = Date.now();
let acc = 0;
for (let i = 0; i < N; i++) {
  const r: any = await sql`SELECT name, v FROM t WHERE id = ${i}`;
  if (r.length === 1) acc = acc + r[0].v;
}
console.log("pg_get:" + (Date.now() - t));
console.log("check:" + acc + " " + rows.length);
await sql.close();
