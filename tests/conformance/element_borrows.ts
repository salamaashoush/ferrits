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

// The same question about a module-level binding, which is the half no body
// can answer on its own: the binding is reachable from everywhere, so what may
// take an element out of the array it holds is the whole program rather than
// the statements between the read and the last use. A function reading one is
// what makes it a global; a binding only the top level reads is a local, which
// is every shape above.

let counted = 0;
function touch(): void { counted = counted + 1; }

// Nothing in the program takes an element out of this one, so the array holds
// what it was given until the program ends and the read across the call needs
// no reference of its own.
const FROZEN: P[] = [new P(20), new P(21)];
function readFrozen(i: number): number {
  const w = FROZEN[i]!;
  touch();
  return w.x + w.x;
}
console.log("frozen:", readFrozen(0), readFrozen(1), counted);

// Shortened through the binding's own name.
const POPPED: P[] = [new P(30), new P(31)];
function popIt(): number {
  const w = POPPED[1]!;
  POPPED.pop();
  return w.x;
}
console.log("popped global:", popIt(), POPPED.length);

// Shortened through a name the binding never had.
const ALIASED: P[] = [new P(40), new P(41)];
function popAlias(): number {
  const w = ALIASED[1]!;
  const other = ALIASED;
  other.pop();
  return w.x;
}
console.log("aliased global:", popAlias(), ALIASED.length);

// Shortened by a function the array was handed to, out of sight of the body
// holding the borrow.
const HANDED: P[] = [new P(50), new P(51)];
function shorten(xs: P[]): void { xs.pop(); }
function popCallee(): number {
  const w = HANDED[1]!;
  shorten(HANDED);
  return w.x;
}
console.log("handed global:", popCallee(), HANDED.length);

// Replaced through an index, which releases what the slot held.
const STORED: P[] = [new P(60), new P(61)];
function replace(): number {
  const w = STORED[0]!;
  STORED[0] = new P(62);
  return w.x;
}
console.log("stored global:", replace(), STORED[0]!.x);

// The binding itself assigned again, which releases the whole array.
let REBOUND: P[] = [new P(70)];
function rebind(): number {
  const w = REBOUND[0]!;
  REBOUND = [new P(71)];
  return w.x;
}
console.log("rebound global:", rebind(), REBOUND[0]!.x);

// The array is never touched and the borrow out of it is kept, which is the
// other half: a reference the holder will release and nobody took.
const KEPT: P[] = [new P(80)];
const heldGlobal: P[] = [];
function keepFromGlobal(): void { heldGlobal.push(KEPT[0]!); }
keepFromGlobal();
keepFromGlobal();
console.log("kept global:", heldGlobal.length, heldGlobal[0]!.x, KEPT[0]!.x);

// A parameter assigned the frozen binding, which is not a way the element read
// before it came out of the frozen array. What arrives in a parameter is not
// an assignment, so reading the assignments alone said the array was FROZEN's
// throughout and borrowed an element of the caller's, which the caller here
// then takes away.
const OWN: P[] = [new P(90), new P(91)];
function shrink(): void { OWN.pop(); }
function reassigned(xs: P[]): number {
  const w = xs[0]!;
  xs = FROZEN;
  shrink();
  return w.x + xs.length;
}
console.log("reassigned param:", reassigned(OWN), OWN.length);
