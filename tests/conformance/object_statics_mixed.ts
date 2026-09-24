// `Object.values` and `Object.entries` of a layout whose properties differ in
// type answer `any` elements, which is `tsc`'s answer for an interface; a
// layout's properties set on a record with `Object.assign` go in one at a time
// in the order the layout's value was made in; and a function's own
// properties are the ones a program set on it, `prototype` not being
// enumerable.

interface Point { x: number; y: string; z?: boolean }
const first: Point = { x: 1, y: "a" };
const second: Point = { z: false, y: "b", x: 2 };
for (const p of [first, second]) {
  const values = Object.values(p);
  console.log(values, Object.entries(p), values.length);
  for (const v of values) console.log(typeof v, String(v));
  const table: Record<string, unknown> = { w: 0 };
  const out = Object.assign(table, p);
  console.log(out, Object.keys(table), out === table);
}
console.log(Object.values({}), Object.entries({}));

const counts: Record<string, number> = {};
Object.assign(counts, { q: 1, r: 2 });
console.log(counts);

const tagged = Object.assign(() => 1, first);
console.log(Object.keys(tagged), Object.values(tagged), Object.entries(tagged), tagged());
function plain(): number {
  return 2;
}
console.log(Object.keys(plain), plain.prototype !== undefined, Object.keys(plain));
const named = Object.assign(function named() { return 3; }, { tag: "t" });
console.log(Object.keys(named), Object.values(named), named.tag, named());
