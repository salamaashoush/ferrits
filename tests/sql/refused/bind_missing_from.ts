// ferrits-refuses: postgres: missing FROM-clause entry for table "z"
// A qualified name whose table is not in the `FROM` at all, which is
// postgres's own message for it.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
db.exec("CREATE TABLE people (id integer PRIMARY KEY, name text NOT NULL)");
console.log(db.prepare("SELECT z.id FROM people").all());
