// No annotations anywhere: this is JavaScript. What types it is `lib.d.ts`
// beside it, which is how a published package ships.
export function add(a, b) {
  return a + b;
}

export function greet(who) {
  return "hi " + who;
}

export const VERSION = "1.2.3";

// A class is declared next door the same way a function is, and its members
// are described nowhere else: `count` has no annotation to have, and neither
// does `constructor(start)`.
export class Counter {
  constructor(start) {
    this.count = start;
  }

  bump(by) {
    this.count = this.count + by;
    return this.count;
  }

  get doubled() {
    return this.count * 2;
  }
}

// `tsc` erases `<T>` along with everything else, so this reads as a plain
// function here and the whole of its generic signature is next door.
export function pair(a, b) {
  return [a, b];
}

// A parameter whose layout the caller's value merely contains: the body is
// compiled again against the layout it was handed, and the signature it is
// compiled against still has to come from the declaration.
export function readA(s) {
  return s.a;
}
