// ferrits-refuses: `values` answers each row as a tuple, so it needs the column list
// A tuple is positional, so it needs an arity, and an arity is what a
// statement whose column list nothing could read has not got. `all` answers
// the hash table there, which is what every postgres client answers for every
// statement.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
console.log(db.prepare("SELECT * FROM elsewhere").values());
