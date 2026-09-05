// 100x the iterations of 07_object_create. If the loop was folded to a closed
// form the time stays at 0; if it is really executing, it scales.
const ITERATIONS = 100000000;
class Point { x: number; y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; } }
let sum = 0;
const start = Date.now();
for (let i = 0; i < ITERATIONS; i++) {
  const p = new Point(i, i + 1);
  sum = sum + p.x + p.y;
}
console.log("folded_check:" + (Date.now() - start));
console.log("sum:" + sum);
