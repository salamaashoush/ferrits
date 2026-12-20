// ferrits-refuses: postgres: syntax error at or near "ORDR"
// The same, past a substitution, which is what the offsets in
// `api::pg::template_offsets` are for: everything after a `${}` is at a
// different place in the statement than in the source.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
const id = 1;
console.log(db`SELECT id FROM people WHERE id = ${id} ORDR BY id`);
