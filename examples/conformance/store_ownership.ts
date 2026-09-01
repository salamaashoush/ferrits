// Storing a value into a container hands over the reference the local held,
// and every way that can be wrong.
//
// `c[i] = p` used to take a second reference and release the first when `p`
// died, which is the same reference going in and coming out. Where the only
// reads of `p` after the store are fields of it, the container keeps it alive
// across all of them and neither is written. What decides whether that is safe
// is aliasing and escape, so this file is one case per way of breaking it. The
// answers are node's; what is really being held is that the values are still
// there to read at all, which `--rc-check` and the sanitisers say from the
// other side.

class Cell {
  v: number;
  constructor(v: number) { this.v = v; }
}

// The value stored is already what the slot holds. The old occupant's release
// runs after the store, so the count has to survive being the same object.
const a: Cell[] = [new Cell(1), new Cell(2)];
const same = a[0]!;
a[0] = same;
console.log(a[0]!.v, same.v);

// A fresh object stored and then read back through the local. This is the
// shape the whole thing is for.
let total = 0;
for (let i = 0; i < 1000; i++) {
  const c = new Cell(i);
  a[i % 2] = c;
  total += c.v;
}
console.log(total, a[0]!.v, a[1]!.v);

// The same into a field rather than an element.
class Box {
  held: Cell;
  constructor(h: Cell) { this.held = h; }
}
const b = new Box(new Cell(9));
for (let i = 0; i < 1000; i++) {
  const c = new Cell(i * 2);
  b.held = c;
  total += c.v;
}
console.log(total, b.held.v);

// Storing back what the array already holds, in a loop, where the local is a
// borrow rather than an owner and has nothing to hand over.
for (let i = 0; i < 100; i++) {
  // Annotated because `a[0]` under `noUncheckedIndexedAccess` and the store
  // back into `a` are a cycle tsc declines to resolve on its own.
  const c: Cell = a[0]!;
  a[0] = c;
  total += c.v;
}
console.log(total, a[0]!.v);

// The value escapes after the store, so the container is not the only thing
// keeping it and the reference cannot be given away.
const keep: Cell[] = [];
for (let i = 0; i < 10; i++) {
  const c = new Cell(i);
  a[i % 2] = c;
  keep.push(c);
}
console.log(keep.length, keep[9]!.v, a[1]!.v);

// A counted field read after the store, which takes a reference of its own.
class Named {
  n: string;
  constructor(n: string) { this.n = n; }
}
const ns: Named[] = [new Named("x"), new Named("y")];
let joined = "";
for (let i = 0; i < 100; i++) {
  const m = new Named("n" + i);
  ns[i % 2] = m;
  joined = m.n;
}
console.log(joined, ns[0]!.n, ns[1]!.n);

// A method call after the store, which is an unwind edge: on it the frame
// releases what it holds, and a value that has already been handed over is not
// one of them.
class Counted {
  hits: number = 0;
  bump(): number { this.hits += 1; return this.hits; }
}
const cs: Counted[] = [new Counted(), new Counted()];
let hits = 0;
for (let i = 0; i < 50; i++) {
  const c = new Counted();
  cs[i % 2] = c;
  hits += c.bump();
}
console.log(hits, cs[0]!.hits, cs[1]!.hits);

// Stored into a container that is then replaced, so what kept it alive is
// gone before the read.
let holder: Cell[] = [new Cell(0)];
let last = 0;
for (let i = 0; i < 20; i++) {
  const c = new Cell(i + 100);
  holder[0] = c;
  holder = [c];
  last = c.v;
}
console.log(last, holder[0]!.v);
