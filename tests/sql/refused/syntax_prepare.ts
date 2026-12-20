// ferrits-refuses: postgres: syntax error at or near "FROM"
// A statement written out at `prepare` is read before the typecheck, which is
// where `crates/ferrits/src/infer/pgsql.rs` runs: a syntax error is a fact about the text and
// needs no type at all.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
console.log(db.prepare("SELECT id, FROM people").all());
