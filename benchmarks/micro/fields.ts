class P { x: number; y: number; constructor(x: number, y: number) { this.x = x; this.y = y; } }
const N = 20000000;
const ps: P[] = [];
for (let i = 0; i < 64; i++) ps.push(new P(i, i));
const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) { const p = ps[i & 63]!; p.x = p.x + 1; s += p.y; }
console.log("fields:" + (Date.now() - start));
console.log("check:" + s);
