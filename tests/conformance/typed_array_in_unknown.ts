// An array of strings, numbers or booleans put in an `unknown` is the same
// array under the tag, slots and all. Read back through `unknown[]` its
// elements are asked of the array, and a store or a push hands the array a
// value it converts to what it holds, so the array that went in sees it.
const words: string[] = ["alpha", "beta"];
const u: unknown = words;

// Everything the tag alone can answer agrees with node.
console.log(Array.isArray(u), typeof u, u === words, u === undefined);

if (Array.isArray(u)) {
  console.log(u[0]);
}
const nums: number[] = [1.5, 2];
const flags: boolean[] = [true, false];
function stringList(value: unknown, at: string): string {
  if (value === undefined) return `${at}: none`;
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string")) return `${at}: not strings`;
  return `${at}: ${value.join("+")} ${value.length} ${value[0]}`;
}
console.log(stringList(words, "w"), stringList(nums, "n"), stringList(undefined, "u"));
const v: unknown = words;
if (Array.isArray(v)) {
  v.push("gamma");
  v[0] = "ALPHA";
  console.log(v.length, v.map((x) => typeof x), JSON.stringify(v));
}
console.log(words, JSON.stringify(nums as unknown), flags as unknown);
for (const x of nums as unknown as unknown[]) console.log(typeof x, x);
const doc: unknown = JSON.parse('["x", 1]');
if (Array.isArray(doc)) { doc.push(true); console.log(doc, doc[1]); }
export {};
