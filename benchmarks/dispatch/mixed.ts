// Two live targets, alternating. This is the dispatch a program actually
// wrote, rather than the one an assumption about extension would impose on
// every program: what `poly.ts` costs over `mono.ts` is the tax, and what this
// costs over `poly.ts` is the branch predictor meeting a real second target.
class Shape {
  n: number;
  constructor(n: number) { this.n = n; }
  area(): number { return this.n * 2; }
}
class Square extends Shape {
  area(): number { return this.n * 3; }
}

const N = 200000000;
const xs: Shape[] = [];
for (let i = 0; i < 64; i++) xs.push(i % 2 === 0 ? new Shape(i) : new Square(i));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += xs[i & 63]!.area();
console.log("mixed:" + (Date.now() - start));
console.log("check:" + s);
