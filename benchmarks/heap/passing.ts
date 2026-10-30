// Small records built by one function and read by the next, the value style
// geometry code is written in. Nothing here needs the heap.

interface Point { x: number; y: number }
function add(a: Point, b: Point): Point { return { x: a.x + b.x, y: a.y + b.y }; }
function scale(p: Point, k: number): Point { return { x: p.x * k, y: p.y * k }; }
function len2(p: Point): number { return p.x * p.x + p.y * p.y; }
const pts: Point[] = [];
for (let i = 0; i < 1000; i++) pts.push({ x: i, y: i * 2 });
let acc = 0;
for (let r = 0; r < 3000; r++) {
  let s: Point = { x: 0, y: 0 };
  for (const p of pts) s = add(s, scale(p, 0.5));
  acc += len2(s);
}
console.log(acc);
