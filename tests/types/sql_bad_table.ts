// ferrits-refuses: sqlite: no such table: nosuch
// A table the schema does not have, which sqlite finds while this compiles.
//
// `tsc` accepts this program and node throws on it, which is the whole reason
// the check exists: nothing in a `.d.ts` knows what tables a database has, and
// this program's own `CREATE TABLE` says exactly which.
//
// It is the one error in the set with no offset. `sqlite3_error_offset`
// answers -1 for a missing table, so the message is reported against the
// string literal's own span rather than a character invented for it.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE t (id INTEGER, name TEXT)");
console.log(db.prepare("SELECT id, name FROM nosuch").all().length);
