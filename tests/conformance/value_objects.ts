// Where an object may live, which is the escape analysis answering the same
// question in eight shapes.
//
// Every line here has one right answer and two ways to get it wrong. Putting a
// value in the frame that outlives the frame is a dangling pointer, and the
// program usually still prints the right number because the dead frame has not
// been overwritten yet. So this file is written so that each wrong answer is a
// wrong *number*: something reads the value after the frame that held it is
// gone, and the value it reads is the one printed.

class V {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  add(o: V): V {
    return new V(this.x + o.x, this.y + o.y);
  }
  scale(k: number): V {
    return new V(this.x * k, this.y * k);
  }
  self(): V {
    return this;
  }
}

// The chain. Nothing here outlives the iteration, and the argument written at
// the call is seen by nothing but `add`.
let acc = 0;
for (let i = 0; i < 4; i++) {
  const a = new V(i, i + 1);
  const b = a.add(new V(2, 3)).scale(0.5);
  acc += b.x + b.y;
}
console.log("chain", acc);

// The same method, kept. The array holds the result after the loop, so it has
// to be a heap object however the one above was placed.
const kept: V[] = [];
for (let i = 0; i < 4; i++) {
  kept.push(new V(i, 0).add(new V(1, 1)));
}
console.log("kept", kept.map((v) => v.x).join(","));

// A method that answers with its receiver rather than a fresh object. The
// receiver then outlives the frame that made it.
let held: V | null = null;
function keepSelf(): number {
  const p = new V(7, 8);
  held = p.self();
  return p.x;
}
console.log("self", keepSelf(), held === null ? -1 : (held as V).y);

// Free functions, which is how a C-shaped binding is usually wrapped.
function add(a: V, b: V): V {
  return new V(a.x + b.x, a.y + b.y);
}
function scale(a: V, k: number): V {
  return new V(a.x * k, a.y * k);
}
let facc = 0;
for (let i = 0; i < 4; i++) {
  const b = scale(add(new V(i, i + 1), new V(2, 3)), 0.5);
  facc += b.x + b.y;
}
console.log("free", facc);

// A hierarchy. Which body runs is the object's answer, so nothing about the
// static type decides where the result goes.
class B {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
  twice(): B {
    return new B(this.x * 2);
  }
}
class D extends B {
  twice(): B {
    return new D(this.x * 3);
  }
}
const both: B[] = [new B(1), new D(2)];
let poly = 0;
for (const v of both) poly += v.twice().x;
console.log("poly", poly);

// A counted field. A frame object still owns what it holds, and releases it
// where it dies.
class Named {
  s: string;
  constructor(s: string) {
    this.s = s;
  }
  plus(t: string): Named {
    return new Named(this.s + t);
  }
}
let chars = 0;
for (let i = 0; i < 4; i++) {
  chars += new Named("x").plus(String(i)).plus("!").s.length;
}
console.log("counted", chars);

// A throw out of the middle of a chain, which is an unwind edge through the
// frame that holds the intermediates.
function risky(n: number): number {
  try {
    const v = new V(n, n).add(new V(1, 1)).scale(2);
    if (v.x > 8) throw new Error("big " + v.x);
    return v.x;
  } catch (e) {
    return -1;
  }
}
console.log("throw", risky(1), risky(9));

// The four statement forms a walk that stops at `if` and `while` never sees.
// Each one hands the value to something that outlives the function.
let g0: V | null = null;
let g1: V | null = null;
let g2: V | null = null;
function viaTry(): number {
  const p = new V(11, 12);
  try {
    g0 = p;
  } catch (e) {}
  return p.x;
}
function viaSwitch(n: number): number {
  const p = new V(21, 22);
  switch (n) {
    case 1:
      g1 = p;
      break;
    default:
      break;
  }
  return p.x;
}
function viaDoWhile(): number {
  const p = new V(31, 32);
  let i = 0;
  do {
    g2 = p;
    i++;
  } while (i < 1);
  return p.x;
}
function viaClosure(): () => number {
  const p = new V(41, 42);
  return () => p.y;
}
const c0 = viaTry();
const c1 = viaSwitch(1);
const c2 = viaDoWhile();
const c3 = viaClosure();
// Frames of the same shape, run in between, so a value that was left on the
// stack is read back through memory something else has since written.
let churn = 0;
for (let i = 0; i < 64; i++) {
  const q = new V(i, i);
  churn += q.x + q.y;
}
console.log("try", c0, g0 === null ? -1 : (g0 as V).y);
console.log("switch", c1, g1 === null ? -1 : (g1 as V).y);
console.log("dowhile", c2, g2 === null ? -1 : (g2 as V).y);
console.log("closure", c3(), churn);

// A coroutine's locals are a heap frame, and the stack it resumes on is not
// the one it left.
async function suspended(): Promise<number> {
  const p = new V(51, 52);
  await new Promise<void>((r) => {
    setTimeout(r, 1);
  });
  return p.x + p.y;
}
suspended().then((v) => console.log("await", v));

// The shapes a chain is written in once it is more than two links.

// A branch in the answer, written both ways round. Both arms build, so both
// build into whatever storage the caller offered.
class Clamped {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
  byIf(k: number): Clamped {
    if (this.x > k) {
      return new Clamped(k);
    }
    return new Clamped(this.x);
  }
  byTernary(k: number): Clamped {
    return this.x > k ? new Clamped(k) : new Clamped(this.x);
  }
}
let clamped = "";
for (let i = 0; i < 6; i++) {
  clamped += new Clamped(i).byIf(3).x + "/" + new Clamped(i).byTernary(3).x + ",";
}
console.log("branch", clamped);

// An answer handed on from another body, three deep. The innermost is the only
// one that builds anything.
class Step {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
  add(k: number): Step {
    return new Step(this.x + k);
  }
  twice(): Step {
    return this.add(this.x);
  }
  quad(): Step {
    return this.twice().twice();
  }
}
let deep = 0;
for (let i = 0; i < 5; i++) deep += new Step(i).quad().x;
console.log("delegate", deep);

// A static, which has no receiver, and a free function that hands on to one.
class Pt {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
  static of(k: number): Pt {
    return new Pt(k);
  }
  static maybe(k: number): Pt | undefined {
    return k > 0 ? new Pt(k * 10) : undefined;
  }
}
function doubled(k: number): Pt {
  return Pt.of(k * 2);
}
let statics = "";
for (let i = -1; i < 3; i++) {
  const m = Pt.maybe(i);
  statics += (m === undefined ? "-" : String(m.x)) + ":" + doubled(i).x + ",";
}
console.log("static", statics);

// An answer that may be absent, kept rather than read, so the caller's storage
// is not where it can live.
const keptMaybe: (Pt | undefined)[] = [];
for (let i = -1; i < 3; i++) keptMaybe.push(Pt.maybe(i));
console.log("optional", keptMaybe.map((p) => (p === undefined ? -1 : p.x)).join(","));

// A getter that keeps its receiver, next to one that does not. Reading the
// first has to put the object somewhere the array can still reach.
const seen: Held[] = [];
class Held {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
  get kept(): number {
    seen.push(this);
    return this.x;
  }
  get plain(): number {
    return this.x * 2;
  }
}
function readBoth(): number {
  const a = new Held(3);
  const b = new Held(4);
  return a.kept + b.plain;
}
console.log("accessor", readBoth(), seen.map((h) => h.x).join(","));

// Inside a lambda, which is a frame of its own. The block form declares its
// own local and the concise form answers with a field of what it built.
const src: Step[] = [];
for (let i = 0; i < 5; i++) src.push(new Step(i));
let folded = 0;
src.forEach((p) => {
  const t = p.add(1);
  folded += t.x;
});
console.log("lambda", folded, src.map((p) => p.twice().x).join(","));

// The mutating builder, where each step answers `this`. A chain names one
// object however long it is, so the chain belongs in the frame.
//
// The fields here are strings on purpose. Handing the receiver back leaves two
// locals naming one object, and if the receiver's release is placed from its
// own last read rather than from the chain's, the strings are let go while the
// chain is still reading them. That is a wrong answer rather than a crash,
// which is why it is spelled out and printed.
class Panel {
  title: string;
  body: string;
  width: number;
  constructor(title: string) {
    this.title = title;
    this.body = "";
    this.width = 0;
  }
  static of(title: string): Panel {
    return new Panel(title);
  }
  withBody(text: string): Panel {
    this.body = text;
    return this;
  }
  withWidth(n: number): Panel {
    this.width = n < 0 ? 0 : n;
    return this;
  }
  draw(): string {
    return this.title + "/" + this.body + "/" + this.width;
  }
}

let drawn = "";
for (let i = 0; i < 4; i++) {
  drawn += Panel.of("t" + i).withBody("b" + i).withWidth(i * 3).draw() + ";";
}
console.log("builder", drawn);

// The same chain whose answer is kept, so the object outlives the frame that
// built it and cannot be in it.
const keptPanels: Panel[] = [];
for (let i = 0; i < 3; i++) {
  keptPanels.push(Panel.of("k" + i).withBody("v" + i).withWidth(i));
}
console.log("builder kept", keptPanels.map((r) => r.draw()).join(";"));

// A chain read through a field of its answer rather than a method, and one
// whose receiver came out of an array.
const pool: Panel[] = [Panel.of("a"), Panel.of("b")];
let widths = "";
for (let i = 0; i < 4; i++) {
  widths += pool[i % 2]!.withWidth(i).width + ",";
}
console.log("builder field", widths, pool.map((r) => r.title).join(""));

// One frame object, one release of what it holds.
//
// A value the frame owns is named by more than one local the moment it is
// passed to anything: the builder routes it through a temporary for the call.
// The release of its fields is placed from a local, so two of them let the
// same fields go twice, and the count drifts negative rather than the program
// crashing. Nothing reached this while an argument always escaped, because the
// object was on the heap and the heap release is by count.
//
// `--rc-check` is the only thing that sees it, which is why this is here and
// not in `benchmarks/`.
class Tagged {
  tag: string;
  constructor(tag: string) {
    this.tag = tag;
  }
}
class Keeper {
  held: Tagged;
  constructor(held: Tagged) {
    this.held = held;
  }
}
class Bump {
  n: number;
  constructor(n: number) {
    this.n = n;
  }
}

function reads(o: Keeper, y: number, p: Bump): number {
  return o.held.tag.length + y + p.n;
}

function aliased(): number {
  const owner = new Keeper(new Tagged("abc"));
  let n = 0;
  // The loop is what makes it show: the alias dies once an iteration and the
  // owner once at the end, so the fields go four times for one reference.
  for (let y = 0; y < 3; y++) {
    n += reads(owner, y, new Bump(y));
  }
  return n + owner.held.tag.length;
}
console.log("aliased", aliased());

// The same object handed to two different readers, and read again after both.
function twice(): string {
  const owner = new Keeper(new Tagged("xy"));
  const a = reads(owner, 1, new Bump(1));
  const b = reads(owner, 2, new Bump(2));
  return owner.held.tag + a + b;
}
console.log("aliased twice", twice());
