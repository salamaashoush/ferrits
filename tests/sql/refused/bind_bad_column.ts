// ferrits-refuses: postgres: column "nosuch" does not exist
// The binder resolves a statement against the `CREATE TABLE` the program's own
// source carries. A column of a table that source creates outright is a column
// this compiler knows about, so naming one it has not got stops the build
// where it is written.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
db.exec("CREATE TABLE people (id integer PRIMARY KEY, name text NOT NULL)");
console.log(db.prepare("SELECT nosuch FROM people").all());
