// A spread among the segments `path.join` and `path.resolve` are given.
//
// Each takes any number of segments, and a spread is as many as the array
// turns out to hold, so they are gathered as the program runs.
import * as path from "node:path";
function under(dir: string, kind: string, ...segments: string[]): string {
  return path.join(dir, ...segments, `_${kind}`);
}
const parts = ["a", "..", "b"];
console.log(under("/root", "idx"), under("/root", "idx", "x", "y"), path.join(...parts), path.resolve("/base", ...parts, "c"));
export {};
