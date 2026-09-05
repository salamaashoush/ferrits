// tsc-diverges: TS2532 -- `xs[0]++` under `--noUncheckedIndexedAccess`. tsc
// types every element read as `T | undefined` and so calls incrementing one an
// operation on a possibly-undefined value; this compiler proves the index
// inside the array and keeps the plain element type, which is the same
// disagreement `examples/conformance/array_growth.ts` documents for a store.
// Writing `xs[0]!++` is not the answer: a non-null assertion is not an
// assignment target in either language.
//
// `++` and `--` on everything they can be written on, and the representation a
// getter reads its field at.
//
// Two bugs live here, both silent and both found by writing a widget library
// against this compiler rather than by reading it.
//
// `this.#n++` was refused where `this.#n += 1` compiled, because the three
// walks that resolve a write target -- plain assignment, the compound
// operators, and `++`/`--` -- were three walks, and only two of them knew what
// a private field was. `a[i]++` and `b[i]++` were the same omission.
//
// The second is worse, because it compiled. A `number` field is held as an
// integer until something stores a fraction in it, and a getter's body was
// walked by the *checker* during the representation pass instead of by the
// representation pass: the field was demoted to a double and the getter over
// it kept answering at the integer representation, so it read the bits of
// 0.25 as an `i64` and answered 0. A method reading the same field was right,
// which is what made it look like a problem with getters rather than a pass
// that never ran.

// --- a private field that a fraction demotes, read back through a getter ---
class Pulse {
  #at: number = 0;
  #period: number;
  constructor(period: number) {
    this.#period = period;
  }
  tick(dt: number): number {
    this.#at = (this.#at + dt / this.#period) % 1;
    return this.value;
  }
  get value(): number {
    return this.#at;
  }
  read(): number {
    return this.#at;
  }
}
const p = new Pulse(1);
console.log(p.tick(0.25), p.value, p.read());
console.log(p.tick(0.25), p.value === p.read());

// --- `++` and `--` on a private field, instance and static ---
class Counter {
  #n: number = 0;
  step: number = 1;
  static #made: number = 0;

  constructor() {
    Counter.#made++;
  }
  bump(): number {
    this.#n++;
    ++this.#n;
    this.#n--;
    return this.#n;
  }
  post(): number {
    return this.#n++;
  }
  pre(): number {
    return ++this.#n;
  }
  fields(): number {
    this.step++;
    return this.step--;
  }
  static made(): number {
    return Counter.#made;
  }
}
const c = new Counter();
console.log(c.bump(), c.post(), c.pre(), c.fields());
new Counter();
console.log(Counter.made());

// --- on an array element, an object property and a typed array ---
const xs = [1, 2, 3];
xs[0]++;
++xs[1];
xs[2]--;
console.log(xs.join(","));

const obj = { v: 1, w: 1.5 };
obj.v++;
obj.w++;
console.log(obj.v, obj.w);

const bytes = new Uint8Array(3);
bytes[0]++;
++bytes[1];
bytes[2] = 255;
bytes[2]++;
console.log(bytes[0], bytes[1], bytes[2]);

// A typed array is fixed length, so a store outside it is dropped and the read
// is `undefined`: the arithmetic is on a NaN and the answer is one.
const small = new Int32Array(1);
console.log(small[9]++, small.length);

const floats = new Float64Array(2);
floats[0] = 1.5;
floats[0]++;
console.log(floats[0]);

// --- the postfix and prefix answers differ, which is the whole point ---
let n = 5;
console.log(n++, n, ++n, n--, n, --n);
