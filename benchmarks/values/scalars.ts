// The same arithmetic with no class at all: the floor, and what the two above
// are asked to match.
function sink(x: number, y: number): number { return x + y; }

const N = 5000000;
let acc = 0;
const start = Date.now();
for (let i = 0; i < N; i++) {
  const bx = (i + 2) * 0.5;
  const by = (i + 1 + 3) * 0.5;
  acc += sink(bx, by);
}
console.log("scalars:" + (Date.now() - start));
console.log("check:" + acc);
