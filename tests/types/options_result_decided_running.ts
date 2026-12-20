// tsc-rejects: TS2769
// ferrits-refuses: `readdirSync` needs `withFileTypes` as `true` or `false` where this is compiled
//
// Whether a listing answers names or `Dirent`s is its result type, so the
// option that decides it has to be known where the call is compiled: written
// out, or a literal type in the options' own. `@types/node` has an overload
// for each literal and none for a `boolean`, so `tsc` refuses this too.
import * as fs from "node:fs";

const options = { withFileTypes: process.argv.length > 2 };
console.log(fs.readdirSync(".", options).length);
