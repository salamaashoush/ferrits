// ferrits-refuses: `Object.values` of a `{ x: number }` into a `number[]` would write a `{ x: number; y: string }`
// `tsc` types `Object.values` of a `P` by its own fields, and a slot of `P`
// may hold a wider value whose other properties are in node's answer; a
// `number[]` cannot hold the `y` a wider value has.
type P = { x: number };
function values(p: P): number[] {
  return Object.values(p);
}
const wide = { x: 1, y: "two" };
console.log(values(wide).length);
