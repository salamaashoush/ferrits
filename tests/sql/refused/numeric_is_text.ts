// ferrits-refuses: has no method `getFullYear`
// A `numeric` is a `string` and stays one. The digits postgres printed are
// exact and a double is not, so converting it would lose precision on a column
// whose whole purpose is not to; a `timestamptz` beside it *is* a `Date`,
// which is what makes this a decision rather than an omission.
import { SQL } from "ferrits:sql";

const db = new SQL("postgres://postgres@127.0.0.1:55433/probe");
db.exec("CREATE TABLE money (id integer PRIMARY KEY, amount numeric NOT NULL)");
const row = db.prepare("SELECT amount FROM money").get();
if (row !== undefined) {
  console.log(row.amount.getFullYear());
}
