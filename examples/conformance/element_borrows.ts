// `const p = ps[i]` names an object the array already holds, so counting it
// buys nothing while the array is alive and still holds that element. What
// makes that false is the array losing the element while the borrow is live,
// and every shape below is one way that happens. Each has to keep its count.
//
// A borrow that outlived its element reads a block the allocator has taken
// back, so `--rc-check` is the other half of this file: `rc-test.sh` compiles
// it with the poison on and a wrong answer here is an abort rather than a
// plausible number.

class P { x: number; constructor(x: number) { this.x = x; } }
class Box { v: P; constructor(v: P) { this.v = v; } }

// The shape the elision is for: the borrow is read and nothing else.
const plain: P[] = [new P(1), new P(2)];
const only = plain[0]!;
console.log("plain:", only.x + only.x);

// The element is replaced while the borrow is live.
const a: P[] = [new P(1), new P(2)];
const p = a[0]!;
a[0] = new P(99);
console.log("replaced:", p.x, a[0]!.x);

// The container is shortened while the borrow is live.
const b: P[] = [new P(3), new P(4)];
const q = b[1]!;
b.pop();
console.log("popped:", q.x, b.length);

// The container itself is rebound, which releases the array it held.
let c: P[] = [new P(5)];
const r = c[0]!;
c = [new P(6)];
console.log("rebound:", r.x, c[0]!.x);

// The borrow is handed to a function that keeps it, and then the array lets go.
const d: P[] = [new P(7)];
const kept: P[] = [];
const keep = (v: P): void => { kept.push(v); };
const s = d[0]!;
keep(s);
d.pop();
console.log("kept:", kept[0]!.x, s.x);

// The borrow is stored into an object that outlives the array's hold on it.
const e: P[] = [new P(8)];
const t = e[0]!;
const boxed = new Box(t);
e.pop();
console.log("boxed:", boxed.v.x, t.x);

// The borrow is copied along a chain before the element goes.
const h: P[] = [new P(12)];
const v1 = h[0]!;
const v2 = v1;
h[0] = new P(13);
console.log("chain:", v2.x, h[0]!.x);

// The borrow leaves the function that made it.
function first(arr: P[]): P { const w = arr[0]!; return w; }
const k: P[] = [new P(14)];
const got = first(k);
k.pop();
console.log("returned:", got.x);

// The loop the whole thing is for: read a field, write a field, per turn.
const g: P[] = [new P(10), new P(11), new P(12)];
let acc = 0;
for (let i = 0; i < g.length; i++) {
  const u = g[i]!;
  u.x = u.x + 1;
  acc = acc + u.x;
}
console.log("loop:", acc, g[0]!.x, g[2]!.x);
