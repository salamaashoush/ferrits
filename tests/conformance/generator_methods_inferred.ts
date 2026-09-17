class Bag {
  items: string[] = ["x", "y"];
  *[Symbol.iterator]() { for (const i of this.items) yield i; }
  *indexed() { let n = 0; for (const i of this.items) yield { i, n: n++ }; }
  static *count(to: number) { for (let k = 0; k < to; k++) yield k; }
}
const bag = new Bag();
console.log([...bag], [...bag.indexed()].map((p) => p.i + p.n), [...Bag.count(3)]);
for (const item of bag) console.log(item.toUpperCase());
async function* ticks(n: number) { for (let i = 0; i < n; i++) yield i * 2; }
(async () => { const out: number[] = []; for await (const t of ticks(3)) out.push(t); console.log(out); })();
