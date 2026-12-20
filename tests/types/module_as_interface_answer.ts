// tsc-rejects: TS2322
// ferrits-refuses: `fs.readFileSync` answers a `Buffer` called that way, and the method a `string`
//
// A module where an interface is wanted has to answer each method the way
// the interface declares it, and what a function of `node:fs` answers follows
// from what it is handed: with no encoding a read is a `Buffer`. The refusal
// names the member and what it answers, which is the part of
// "`typeof import` is not this interface" a reader can act on.
import * as fs from "node:fs";

interface Reads {
  readFileSync(path: string): string;
}
const reads: Reads = fs;
console.log(typeof reads);
