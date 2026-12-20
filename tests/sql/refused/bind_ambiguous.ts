// ferrits-refuses: postgres: column reference "id" is ambiguous
// Two tables in scope with an `id` each, and a bare `id` that says nothing
// about which. Postgres refuses this and so does the binder.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
db.exec("CREATE TABLE people (id integer PRIMARY KEY, name text NOT NULL)");
db.exec("CREATE TABLE tags (id integer PRIMARY KEY, tag text NOT NULL)");
console.log(db.prepare("SELECT id FROM people JOIN tags ON people.id = tags.id").all());
