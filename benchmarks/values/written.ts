// The shapes a value API is actually written in, once it is more than two
// links: a branch in the answer, a method that hands on to another, a static
// with no receiver, an answer that may be absent, and a chain inside a lambda.
//
// `chained.ts` is the shape the escape analysis was built for. This is the
// rest of what a geometry library looks like, and it has to cost the same.
class V {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
  add(o: V): V { return new V(this.x + o.x, this.y + o.y); }
  scale(k: number): V { return new V(this.x * k, this.y * k); }
  // Hands on rather than building.
  twice(): V { return this.scale(2); }
  // A branch in the answer.
  clamp(k: number): V { return this.x > k ? new V(k, this.y) : new V(this.x, this.y); }
  // No receiver.
  static of(k: number): V { return new V(k, k + 1); }
  // May answer with nothing.
  static above(k: number, floor: number): V | undefined {
    return k > floor ? new V(k, k) : undefined;
  }
  get sum(): number { return this.x + this.y; }
}

function sink(x: number, y: number): number { return x + y; }

const N = 5000000;
let acc = 0;
const start = Date.now();
for (let i = 0; i < N; i++) {
  const b = V.of(i).twice().clamp(1000).add(new V(2, 3));
  const m = V.above(i, 10);
  acc += sink(b.x, b.y) + b.sum + (m === undefined ? 0 : m.x);
}
console.log("written:" + (Date.now() - start));
console.log("check:" + acc);
