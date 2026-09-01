// The same program with one subclass declared and never instantiated. Every
// receiver is still a `Shape`, every answer is the same, and the call now goes
// through the vtable: a subclass anywhere in the program is what
// `virtual_slot` tests, and the base gains its header word with it.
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
for (let i = 0; i < 64; i++) xs.push(new Shape(i));
if (xs.length < 0) xs.push(new Square(0));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += xs[i & 63]!.area();
console.log("poly:" + (Date.now() - start));
console.log("check:" + s);
