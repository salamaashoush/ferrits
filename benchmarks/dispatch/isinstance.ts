// `instanceof` over a hierarchy, which is an identity test against the
// vtables of every class that answers yes.
class Base2 { n: number; constructor(n: number) { this.n = n; } }
class Left extends Base2 {}
class Right extends Base2 {}

const N = 100000000;
const xs: Base2[] = [];
for (let i = 0; i < 64; i++) {
  if (i % 2 === 0) xs.push(new Left(i));
  else xs.push(new Right(i));
}
const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) if (xs[i & 63]! instanceof Left) s += 1;
console.log("isinstance:" + (Date.now() - start));
console.log("check:" + s);
