// ferrits-refuses: sqlite: ambiguous column name: id
// A column name two tables of the join both have. Nothing about the text is
// wrong and nothing about either table is: it is the pair that is, which is
// why binding the statement rather than parsing it is what finds it.
import { DatabaseSync } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE t (id INTEGER, name TEXT)");
db.exec("CREATE TABLE s (id INTEGER, tag TEXT)");
console.log(db.prepare("SELECT id FROM t LEFT JOIN s ON 1").all().length);
