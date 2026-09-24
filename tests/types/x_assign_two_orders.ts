// tsllvm-refuses: `Object.assign` into a new object from a value whose layout was made in more than one property order is not built
// The new object takes the source's new properties in whichever order the
// source was made in, and its own layout has one order for them.
interface Row { a: number; b: number }
const one: Row = { a: 1, b: 2 };
const two: Row = { b: 3, a: 4 };
for (const r of [one, two]) console.log(Object.assign({}, r));
