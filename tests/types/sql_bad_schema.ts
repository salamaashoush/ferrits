// ferrits-refuses: sqlite: near "TABL": syntax error
// The schema is checked by the same parser the queries are. A `CREATE` that
// will not parse is a program that throws at its first `exec`, so it stops the
// build where it is written rather than where it runs.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABL t (id INTEGER)");
console.log(db.prepare("SELECT 1 AS n").get());
