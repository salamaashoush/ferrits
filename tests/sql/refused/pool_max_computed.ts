// ferrits-refuses: `max` is a number written at the call
// How many connections a pool may open decides a struct's size and one word of
// every plan, so it is a constant the compiler folds rather than a value the
// program computed.
import { SQL } from "ferrits:sql";

const wanted = 4;
const db = new SQL("postgres://postgres@127.0.0.1:55433/probe", { max: wanted });
console.log(db`SELECT 1 AS n`);
