// The same allocation with the class in a hierarchy, so every instance carries
// a vtable pointer and its release is reached through one. What this costs
// over `alloc.ts` is what the header word costs where it is actually written,
// which is once per object rather than once per read.
class Node2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}
class Tagged extends Node2 {}

const N = 50000000;
const ring: Node2[] = [];
for (let i = 0; i < 64; i++) ring.push(new Node2(0, 0));
if (ring.length < 0) ring.push(new Tagged(0, 0));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) {
  const p = new Node2(i, i + 1);
  ring[i & 63] = p;
  s += p.x;
}
console.log("alloc_poly:" + (Date.now() - start));
console.log("check:" + s);
