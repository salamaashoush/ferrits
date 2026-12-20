// ferrits-refuses: `SQLConnection.prototype.begin` is declared and not built yet
// A `BEGIN` inside a transaction is not a second transaction in postgres, and
// what bun answers for one is a `SAVEPOINT` and a `ROLLBACK TO`. Declared
// rather than absent, so a program that writes it is told which member is
// missing rather than that a connection has no `begin`.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe", { max: 2 });
db.begin((tx) => {
  tx.begin(() => {});
});
