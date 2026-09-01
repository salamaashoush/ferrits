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

// --- one slot straight into another, which had no retain at all ---
//
// `p.a = p.b` stored the value with the shape the counting pass could not
// name: it writes a retain against an operand or a load from a local, and a
// load from another slot is neither. Both fields then held one reference
// between them, so the first release freed what the second still pointed at.
// Through a temporary the shape is the ordinary one and the slotPair cancels, so
// the emitted code is the slotSame store it always was.
class SlotPair {
  a: string[] = [];
  b: string[] = [];
  #x: number[] = [];
  #y: number[] = [];
  #z: string[] = [];

  swap(): void {
    this.a = this.b;
    this.b = [];
  }
  swapPrivate(): void {
    this.#x = this.#y;
    this.#y = [];
  }
  // A private field taking a public one's value, which is the slotSame store
  // through the slotOther of the two spellings.
  mixed(): void {
    this.#z = this.a;
    this.a = [];
  }
  seed(): void {
    this.b.push("kept");
    this.#y.push(7);
  }
  get sizes(): string {
    return `${this.a.length},${this.b.length},${this.#x.length},${this.#y.length},${this.#z.length}`;
  }
}

const slotPair = new SlotPair();
for (let i = 0; i < 4; i++) {
  slotPair.seed();
  slotPair.swap();
  slotPair.swapPrivate();
}
console.log("slotPair:", slotPair.sizes, slotPair.a.join("+"));
slotPair.mixed();
console.log("mixed:", slotPair.sizes);

// The slotSame between two elements of the slotSame array, and between an array's
// element and an object's field, which are the slotOther two slots that can be
// either end of it.
const slotRows: string[][] = [["one"], ["two"], ["three"]];
slotRows[0] = slotRows[2]!;
slotRows[2] = [];
console.log("slotRows:", slotRows[0]!.join(""), slotRows[1]!.join(""), slotRows[2]!.length);

const slotHolder = { left: ["l"], right: ["r"] };
slotHolder.left = slotHolder.right;
slotHolder.right = [];
console.log("slotHolder:", slotHolder.left.join(""), slotHolder.right.length);

// A slot into itself, which must not release what it is about to keep.
const slotSame = { v: ["v"] };
slotSame.v = slotSame.v;
console.log("slotSame:", slotSame.v.join(""));

// And through a cell, which is what a slotCaptured variable is.
let slotCaptured: string[] = ["c"];
const slotReadIt = (): number => slotCaptured.length;
const slotOther: string[] = ["o"];
slotCaptured = slotOther;
console.log("cell:", slotReadIt(), slotCaptured.join(""), slotOther.join(""));
