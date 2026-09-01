// A field read and write, on a class nothing extends. `%C.Point` is two
// doubles and `p.x` is a GEP at offset zero.
class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}

const N = 200000000;
const ps: Point[] = [];
for (let i = 0; i < 64; i++) ps.push(new Point(i, i));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) { const p = ps[i & 63]!; p.x = p.x + 1; s += p.y; }
console.log("field_mono:" + (Date.now() - start));
console.log("check:" + s);
