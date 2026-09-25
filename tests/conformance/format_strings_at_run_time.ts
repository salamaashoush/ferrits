// A format string that is not a literal, or one whose arguments arrive
// through a spread, which this printed as plain text and node formats: the
// runtime scans it as node does, and each argument is written the way the
// placeholder it meets asks.
import { format } from "node:util";
const f = "%s! %d%%";
console.log(f, "hi", 42);
const parts = ["%s-%s", "a", "b"];
console.log(...parts);
let g: string = Math.random() > 2 ? "x" : "%i|%j";
console.log(g, 3.7, { a: 1 });

console.log(format(f, "yo", 7));
console.log("%%", 1);
console.log("100%");
const pair: [string, number] = ["x", 4];
console.log("%s=%d", ...pair);
const nums = [1, 2.5, 3];
console.log("%d and %i then", ...nums, "tail");
console.log("%s|%s", "a", ...["b", "c"], 9);
const empty = "";
console.log(empty, 5);
console.log(format("%s", ...["only"]));
const lone = "%s %% %d";
console.log(lone);
console.log(lone, "a");
import { inspect } from "node:util";
const one: [string] = ["s"];
const nested: [number[]] = [[1, 2]];
console.log(inspect(...one), inspect(...nested));
console.log(format("%s", { a: { b: 1 } }), format("%s", [1, [2, [3]]]), format("%s", undefined, null, true));
const maybe: boolean | undefined = Math.random() > 2 ? true : undefined;
console.log(one[0], maybe, "%s");
