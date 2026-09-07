// Node deepEqual treats null and undefined as equal; Bun 1.4.0 diverges.
import { deepEqual, deepStrictEqual, notDeepStrictEqual } from "node:assert";
import { isDeepStrictEqual } from "node:util";
function compare(a: number | null | undefined, b: string | null | undefined): void {
  console.log(isDeepStrictEqual(a, b));
}
compare(undefined, undefined);
compare(null, null);
compare(null, undefined);
compare(1, "1");
deepStrictEqual(undefined, undefined);
deepStrictEqual(null, null);
notDeepStrictEqual(null, undefined);
deepEqual(null, undefined);
const a: [number?] = [undefined];
const b: [number?] = [undefined];
deepStrictEqual(a, b);
console.log("optional equal");
