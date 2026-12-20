// ferrits-refuses: postgres: syntax error at or near ";"
// `exec` takes several statements, which is what a schema is written as, and
// every one of them is parsed. The schema is the first thing a program runs
// and the last thing anybody checks.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
db.exec(`
  CREATE TABLE people (id integer PRIMARY KEY, name text NOT NULL);
  CREATE INDEX ON people (nam;
`);
