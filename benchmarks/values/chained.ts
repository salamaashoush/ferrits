// Value-style arithmetic: every operation answers a new object, and the
// intermediates are read once and dropped.
//
// This is how every graphics, geometry and linear-algebra API is written, so
// what it costs decides whether one can be fast here at all. Against
// `fields.ts` and `scalars.ts` it is the same arithmetic with the objects
// taken away, and the three are meant to measure the same.
class Vector2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
  add(o: Vector2): Vector2 { return new Vector2(this.x + o.x, this.y + o.y); }
  scale(k: number): Vector2 { return new Vector2(this.x * k, this.y * k); }
}

// Stands in for a binding's boundary, which takes the flattened scalars the
// way `ts_ray_draw_circle_v(double, double, double, int64)` does.
function sink(x: number, y: number): number { return x + y; }

const N = 5000000;
let acc = 0;
const start = Date.now();
for (let i = 0; i < N; i++) {
  const a = new Vector2(i, i + 1);
  const b = a.add(new Vector2(2, 3)).scale(0.5);
  acc += sink(b.x, b.y);
}
console.log("chained:" + (Date.now() - start));
console.log("check:" + acc);
