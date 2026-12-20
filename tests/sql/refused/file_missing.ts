// ferrits-refuses: has to be there now rather than when the program runs
// `db.file` reads its `.sql` while compiling, which is where it differs from
// bun's: read here it travels inside the binary, postgres's own parser checks
// it, and a `CREATE TABLE` in it is a table the binder knows about. The cost
// is that the file has to exist now, and a program is told so where it wrote
// the name.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
db.file("./nothing-is-here.sql");
