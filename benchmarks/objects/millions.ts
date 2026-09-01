// Five million objects in an array, then a walk that touches two fields of
// each. The loop is trivial; what is being measured is the memory, so the
// array of pointers and the objects behind it are the whole cost.
class Particle {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}

const N = 5000000;
const ps: Particle[] = [];
for (let i = 0; i < N; i++) ps.push(new Particle(i, i + 1));

const start = Date.now();
let s = 0;
for (let pass = 0; pass < 4; pass++) {
  for (let i = 0; i < N; i++) { const p = ps[i]!; s += p.x + p.y; }
}
console.log("millions:" + (Date.now() - start));
console.log("check:" + s);
