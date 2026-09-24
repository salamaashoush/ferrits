// A declaration makes no object, so the order it names its properties in is
// not the order a value of it enumerates in: `const t: T = { a, b }` lists `a`
// first under `type T = { b; a }`, as node does. Each literal's order is a
// constraint the others have to agree with, and two literals that write
// different optional properties agree about the ones they share, so neither
// is a second order for the layout.

type Pair = { b: number; a: number };
const pair: Pair = { a: 1, b: 2 };
console.log(pair, Object.keys(pair), JSON.stringify(pair));
function make(): Pair {
  return { a: 3, b: 4 };
}
console.log(make(), Object.entries(make()));

interface Point { y: number; x: number; label?: string }
const points: Point[] = [{ x: 1, y: 2 }, { x: 3, y: 4, label: "p" }];
for (const p of points) console.log(p, Object.keys(p), JSON.stringify(p));

interface Sparse { head?: number; middle?: number; last?: number; tail: number }
const sparse: Sparse[] = [{ head: 1, tail: 0 }, { middle: 2, tail: 0 }, { last: 3, tail: 0 }, { head: 1, last: 3, tail: 0 }];
for (const s of sparse) console.log(Object.keys(s).join(","), JSON.stringify(s));

interface Base { z: string }
interface Derived extends Base { w: string }
const derived: Derived = { w: "w", z: "z" };
console.log(derived, Object.keys(derived));
