// A package's declarations name what this compiler has no surface for, in
// declarations this program never reaches: an import of a name `node:stream`
// does not export here, a file whose own import fails the same way, and a
// static on a generic class. `tsc` reads none of it under `skipLibCheck`,
// which every large project sets. What a declaration file cannot resolve is
// held against the declaration it is written in, so the one this program does
// reach is all it is held to.
import { greet } from "acme-greet";

console.log(greet("you"));
