// `new Set` and `new Map` take any iterable: a table's views, a generator,
// and a class that answers one, each drained the way a spread drains it.
const wanted = new Map<string, { key: string; n: number }>([
  ["a", { key: "k1", n: 1 }],
  ["b", { key: "k2", n: 2 }],
]);
const ids = new Set(wanted.keys());
const sizes = new Set<number>([...wanted.values()].map((e) => e.n));
console.log([...ids], [...sizes], ids.has("b"));
const copy = new Map(wanted.entries());
console.log(copy.size, copy.get("a")?.key);
function* numbers(): Generator<number> {
  yield 3;
  yield 1;
  yield 3;
}
console.log([...new Set(numbers())]);
function* pairs(): Generator<[string, number]> {
  yield ["x", 1];
  yield ["y", 2];
}
const fromGen = new Map(pairs());
console.log(fromGen.get("y"), fromGen.size);
class Range {
  readonly n: number;
  constructor(n: number) {
    this.n = n;
  }
  *[Symbol.iterator](): Generator<number> {
    for (let i = 0; i < this.n; i++) yield i % 2;
  }
}
console.log([...new Set(new Range(5))]);
const keys = new Set<string>(new Map([["p", 1]]).keys());
console.log([...keys]);
