// A function reached through a value is handed whatever number the caller
// has: a fraction passed through `map`, a record of functions, `bind`, `call`
// or an interface is the fraction, whatever the function's direct callers
// pass it.
function half(n: number): number {
  return n / 2;
}
function twice(n: number): number {
  return n * 2;
}
function sum3(a: number, b: number, c = 1): number {
  return a + b + c;
}
console.log(twice(3), sum3(1, 2));
console.log([1.5, 2.5].map(twice), [0.5].map(half));

const g = twice;
console.log(g(2.5));
const fs = [twice, half];
console.log(fs.map((h) => h(1.5)));

const bound = twice.bind(null);
console.log(bound(1.25), twice.call(null, 1.25), twice.apply(null, [1.25]));

const table: Record<string, (n: number) => number> = { twice, half };
console.log(table.twice!(0.75), table.half!(0.5));
console.log([0.5, 1.5].reduce(sum3, 0.25), [[0.5, 0.25]].map(([a, b]) => sum3(a!, b!, 0.125)));

interface Scaler {
  scale(n: number): number;
  grow?(n: number, by: number): number;
}
class Twice implements Scaler {
  scale(n: number): number {
    return n * 2;
  }
  grow(n: number, by: number): number {
    return n + by;
  }
}
const t = new Twice();
console.log(t.scale(1), t.grow(1, 2));
const s: Scaler = t;
console.log(s.scale(2.5), s.grow?.(0.5, 0.25));
const scale = t.scale.bind(t);
console.log(scale(0.75));

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  static of(x: number, y: number): Point {
    return new Point(x, y);
  }
  sum(): number {
    return this.x + this.y;
  }
}
console.log(new Point(1, 2).sum(), Point.of(3, 4).sum());
const K = Point;
const make = Point.of;
console.log(new K(1.5, 2.25).sum(), make(0.5, 0.25).sum());
