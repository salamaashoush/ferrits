// tsllvm-refuses: needs a declared result type
import * as fs from "node:fs";
type Entries = ReturnType<typeof fs.readdirSync>;
const entries: Entries = [];
console.log(entries.length);
