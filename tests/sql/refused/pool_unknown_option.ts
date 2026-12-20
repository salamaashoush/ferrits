// ferrits-refuses: `new SQL` has no option `idleTimeout`
// The options are read at the call, so a misspelling is an error naming it
// rather than a setting that quietly does nothing.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe", { idleTimeout: 30 });
console.log(db`SELECT 1 AS n`);
