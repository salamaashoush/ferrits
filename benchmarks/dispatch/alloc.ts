// `new` in a loop, with the object kept long enough that it cannot fold away.
// Each turn allocates one, stores it over the one 64 turns ago and releases
// that, so the allocator sees a steady stream rather than a growing heap.
class Node2 {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}

const N = 50000000;
const ring: Node2[] = [];
for (let i = 0; i < 64; i++) ring.push(new Node2(0, 0));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) {
  const p = new Node2(i, i + 1);
  ring[i & 63] = p;
  s += p.x;
}
console.log("alloc:" + (Date.now() - start));
console.log("check:" + s);
