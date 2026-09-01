// One class, no subclass anywhere. `virtual_slot` answers `None`, so the call
// is `Static("@ts.Shape.area")` and LLVM inlines it.
class Shape {
  n: number;
  constructor(n: number) { this.n = n; }
  area(): number { return this.n * 2; }
}

const N = 200000000;
const xs: Shape[] = [];
for (let i = 0; i < 64; i++) xs.push(new Shape(i));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += xs[i & 63]!.area();
console.log("mono:" + (Date.now() - start));
console.log("check:" + s);
