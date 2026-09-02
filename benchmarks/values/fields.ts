// The same arithmetic with one object and no methods, which is the shape the
// escape analysis has answered since it was written.
class Vector2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}
function sink(x: number, y: number): number { return x + y; }

const N = 5000000;
let acc = 0;
const start = Date.now();
for (let i = 0; i < N; i++) {
  const a = new Vector2(i, i + 1);
  const bx = (a.x + 2) * 0.5;
  const by = (a.y + 3) * 0.5;
  acc += sink(bx, by);
}
console.log("fields:" + (Date.now() - start));
console.log("check:" + acc);
