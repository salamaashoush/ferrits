// ferrits-refuses: postgres: syntax error at or near "SELEC"
// A query is held against postgres's own parser while the program compiles,
// and postgres's own message and its own cursor are what come back. The cursor
// is mapped through the quasi that holds it, so it points at the word rather
// than at the whole template: a `${x}` is a `$1` in the statement and is not
// text the program wrote.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
const id = 1;
console.log(db`SELEC id, name FROM people WHERE id = ${id}`);
