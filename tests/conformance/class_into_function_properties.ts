// A class goes where an interface names its methods as properties of
// function type, as `tsc` takes it: the view calls the method on the
// object, a write to one of its fields is seen through it, and a method
// read off it with no receiver throws where node's does.
class D {
  x = 1;
  m(): number { return this.x; }
  n(k: number): number { return this.x + k; }
}
interface P { m: () => number }
interface Q { m: () => number; n: (k: number) => number }
const d = new D();
const p: P = d;
console.log(p.m());
const q: Q = d;
d.x = 5;
console.log(q.m(), q.n(2));
const f = q.m;
try { f(); } catch (e) { console.log((e as Error).message); }
function run(v: P): number { return v.m(); }
console.log(run(d), run({ m: () => 42 }));
const lit: Q = { m: () => 7, n: (k) => k * 2 };
console.log(lit.m(), lit.n(4));
