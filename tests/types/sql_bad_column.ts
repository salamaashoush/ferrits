// ferrits-refuses: sqlite: no such column: nosuchcol
// A column the table does not have, reported at the character sqlite points
// at rather than at the call.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE t (id INTEGER, name TEXT)");
console.log(db.prepare("SELECT nosuchcol FROM t").all().length);
