// `JSON.stringify` of an `unknown` holding a value the program boxed: a
// layout, a class instance with and without `toJSON`, at the top and inside a
// record or an array of `unknown`s. The walk of the `unknown` hands each box
// back to a writer emitted over the types the program boxes.

const p = { b: 1, a: "x", n: null as number | null, list: [1, 2], inner: { q: true } };
const top: unknown = p;
console.log(JSON.stringify(top));
class K { x = 1; y = "two"; toJSON() { return { k: this.x }; } }
class L { a = 1; b = [1, 2]; }
const r: Record<string, unknown> = {};
r.p = { z: 1, a: 2 };
r.k = new K();
r.l = new L();
r.n = 5;
console.log(JSON.stringify(r));
const list: unknown[] = [{ q: 1 }, new L(), "s"];
console.log(JSON.stringify(list));
console.log(JSON.stringify(list, null, 2));
const nested: unknown = [{ q: 1 }];
console.log(JSON.stringify(nested));
