// The same allocation with the class in a hierarchy, so it carries a vtable
// pointer and its release is reached through one.
class Node2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}
class Tagged extends Node2 {}

const N = 50000000;
const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) { const p = new Node2(i, i + 1); s += p.x + p.y; }
console.log("alloc_poly:" + (Date.now() - start));
console.log("check:" + s);
