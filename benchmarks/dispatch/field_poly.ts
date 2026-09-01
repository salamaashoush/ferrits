// The same fields, with one empty subclass declared. Nothing else about the
// program changes and no `Marked` is ever made: the class is polymorphic now,
// so `%C.Point` gains a vtable pointer in front and every field index shifts
// by one. What this costs over `field_mono.ts` is what a header word on every
// object costs, separately from what a call through it costs.
class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}
class Marked extends Point {}

const N = 200000000;
const ps: Point[] = [];
for (let i = 0; i < 64; i++) ps.push(new Point(i, i));
if (ps.length < 0) ps.push(new Marked(0, 0));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) { const p = ps[i & 63]!; p.x = p.x + 1; s += p.y; }
console.log("field_poly:" + (Date.now() - start));
console.log("check:" + s);
