// Subclassing the synthesised `Error`.
//
// `Error` is only synthesised when the program does not declare one, and its
// constructor is written out by hand rather than compiled from a class body.
// Extending it makes it polymorphic, which puts the vtable pointer in slot
// zero and moves `message` one slot along; the hand-written constructor still
// stored through the bare `this` and wrote the message over the vtable. The
// first virtual call after that jumped into a string, so this whole file used
// to be a segfault.

class MyError extends Error {
  code: number;
  constructor(m: string, c: number) {
    super(m);
    this.code = c;
  }
  describe(): string {
    return this.message + "/" + this.code;
  }
}

// A second level, so `super.describe()` dispatches through a vtable that the
// base constructor had already run over.
class Deeper extends MyError {
  detail: string;
  constructor(m: string, d: string) {
    super(m, 99);
    this.detail = d;
  }
  describe(): string {
    return "deep(" + this.detail + "):" + super.describe();
  }
}

// A subclass with no fields of its own, so its layout is the base's and the
// only thing distinguishing it is the vtable.
class Tagged extends Error {}

function classify(e: Error): string {
  if (e instanceof Deeper) return "deeper " + e.detail;
  if (e instanceof MyError) return "mine " + e.code;
  if (e instanceof Tagged) return "tagged";
  return "plain";
}

function boom(n: number): number {
  if (n > 2) throw new Deeper("too big: " + n, "limit");
  if (n > 0) throw new MyError("positive", n);
  return n;
}

const a = new MyError("bad", 7);
console.log(a.message, a.code, a.describe());

const d = new Deeper("dd", "inner");
console.log(d.message, d.code, d.detail, d.describe());

// Held at the base type, so every access dispatches.
const base: MyError = d;
console.log(base.describe(), base.code);

console.log(d instanceof MyError, d instanceof Error, a instanceof Deeper);
console.log(new Tagged("t").message, new Tagged("t") instanceof Error);

for (const n of [0, 1, 3]) {
  try {
    console.log("ok " + boom(n));
  } catch (e) {
    if (e instanceof Error) console.log("caught: " + e.message + " -> " + classify(e));
  }
}

// An array of the base type holding a mix, released through the base's drop.
const es: Error[] = [a, d, new Error("plain"), new Tagged("tag")];
for (const e of es) console.log(classify(e), e.message);

// Rebuilt in a loop so the release path runs many times over.
let seen = 0;
for (let i = 0; i < 200; i++) {
  const e = i % 2 === 0 ? new MyError("m" + i, i) : new Deeper("d" + i, "x" + i);
  seen = seen + e.describe().length;
}
console.log("seen:", seen);
