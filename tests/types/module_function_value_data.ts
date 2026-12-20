// ferrits-refuses: `writeFile` writes a string or a typed array, and this is a `unknown`
//
// A module's function held as a value takes what the table says the member
// takes, and for a write's data the table has no spelling: a string or any
// typed array is a union this program would have to intern, so the value's
// parameter is `unknown`. Which of the two the data is picks the helper
// while compiling, so the value is refused where it is read. Behind an
// interface whose method types the data it is built, which
// `tests/conformance/module_as_interface.ts` holds to node.
import * as fsp from "node:fs/promises";

const write = fsp.writeFile;
await write("./module-function-value-data", "text");
