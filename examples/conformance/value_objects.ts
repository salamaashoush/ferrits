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
