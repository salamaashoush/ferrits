interface P { x: number; y: number; label: string; }
const p: P = { x: 1, y: 2, label: "pt" };

const { x, y, label } = p;
console.log(x, y, label);

const { x: a, y: b } = p;
console.log(a + b);

const arr = [10, 20, 30];
const [first, second] = arr;
console.log(first, second, first === undefined);

const [only] = [42];
const [missing] = [] as number[];
console.log(only, missing, missing === undefined);

const { x: xx = 99 } = p;
console.log("with default:", xx);

function dist({ x, y }: P): number { return Math.sqrt(x * x + y * y); }
console.log(dist(p).toFixed(4));

function head([h]: number[]): number | undefined { return h; }
console.log(head([7]), head([]));

// A fraction destructured out of an object is still a fraction.
//
// The representation pass matched a plain identifier and skipped every other
// pattern, so a destructured name kept the integer it defaults to and every
// fractional field read through one was truncated. `const { x } = p` on a
// `0.5` answered `0`, in a class, in an object literal and in a function
// alike, and nothing said so. It hid because the obvious test of destructuring
// uses whole numbers.
class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}
const pt = new Point(0.5, 1.5);
const { x: px, y: py } = pt;
console.log(px, py, px + py);

const bag = { fa: 0.25, fb: 0.75 };
const { fa, fb } = bag;
console.log(fa, fb, fa + fb);

interface Named { scale: number }
const named: Named = { scale: 1.5 };
const { scale } = named;
console.log(scale, scale * 2);

function unpack(p: Point): number {
  const { x, y } = p;
  return x * y;
}
console.log(unpack(new Point(0.5, 0.5)));

// Renamed, and with a default that is never taken.
const { x: renamed } = new Point(2.5, 0);
console.log(renamed);

// Nested, which is the same rule one level down.
const outer = { inner: { v: 0.125 } };
const { inner } = outer;
console.log(inner.v);

// And a parameter destructured in the signature.
function area({ x: ax, y: ay }: Point): number {
  return ax * ay;
}
console.log(area(new Point(1.5, 2)));
