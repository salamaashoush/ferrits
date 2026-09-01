// `new` in a loop, with the object dying immediately. The allocator, the
// constructor and the release, and nothing else.
class Node2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}

const N = 50000000;
const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) { const p = new Node2(i, i + 1); s += p.x + p.y; }
console.log("alloc:" + (Date.now() - start));
console.log("check:" + s);
