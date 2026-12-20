// ferrits-refuses: postgres: column "score" does not exist
// A query is resolved against the same catalogue, and it has to be resolved
// where its text is built: `${id}` is a `$1` in the statement, so the
// statement does not exist until the substitutions have been typed.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
db.exec("CREATE TABLE people (id integer PRIMARY KEY, scor double precision NOT NULL)");
const id = 1;
console.log(db`SELECT score FROM people WHERE id = ${id}`);
