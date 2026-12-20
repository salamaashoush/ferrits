// ferrits-refuses: `mkdirSync` reads `recursive` off its options, and a `{ mode: number }` here may be a `{ mode: number; recursive: boolean }` held in its place
//
// Options held in a value are read off the value's type, and a slot of one
// layout may hold a wider one by the prefix rule. Node reads `recursive` off
// whatever object arrives, so here it would make both directories; the type
// this call is compiled against names no such member, and answering with the
// default would make neither and report `ENOENT`. The read is refused where
// the program has such a value, by the name of the option.
//
// `tests/conformance/options_as_values.ts` is the other half: every read a
// type does describe, held to node.
import * as fs from "node:fs";

type Narrow = { mode: number };
function make(dir: string, options: Narrow): void {
  fs.mkdirSync(dir, options);
}
const wide = { mode: 0o700, recursive: true };
make("./options-wider-layout/a/b", wide);
