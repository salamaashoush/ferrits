// A namespace inside a module, imported by name rather than reached through
// the module: `posix` from `node:path`, `report` from `node:process`.
//
// A member whose result is a record answers through a rule, and the call
// through a name used to read the line's declared result instead, which is
// nothing: `posix.parse(p)` built the record as a `void` and the first read
// of it was a read of whatever was there.

import { posix } from "node:path";
import { report } from "node:process";

const parsed = posix.parse("/home/salama/notes.txt");
console.log(parsed.dir, parsed.base, parsed.ext, parsed.name);
console.log(Object.keys(parsed).join(","));
console.log(posix.join("home", "salama"), posix.basename("/home/salama/notes.txt", ".txt"));

const header = (report.getReport() as { header: { event: string; trigger: string } }).header;
console.log(header.event, header.trigger);
