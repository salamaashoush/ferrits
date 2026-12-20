// ferrits-refuses: sqlite: near "FROM": syntax error
// A statement that does not parse. sqlite's own parser is what says so, which
// is a great deal more than a token walk could: the compiler links the same
// amalgamation the program will.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE t (id INTEGER, name TEXT)");
console.log(db.prepare("SELECT id, FROM t").all().length);
