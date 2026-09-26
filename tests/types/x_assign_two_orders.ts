// The new object takes the source's new properties in whichever order the
// source was made in, which only the source knows, so the new object keeps
// that order as a list of its own.
interface Row { a: number; b: number }
const one: Row = { a: 1, b: 2 };
const two: Row = { b: 3, a: 4 };
for (const r of [one, two]) console.log(JSON.stringify(Object.assign({}, r)));
