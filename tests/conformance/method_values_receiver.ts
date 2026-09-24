// A method read off an object as a value is the method with no receiver:
// `call`, `apply` and `bind` name one, and a call that names none runs the body
// with `this` undefined, which throws node's `TypeError` at the first read or
// write through it and not before, whatever the body did first. Which body
// runs is the one the object it was read off has, and the receiver it runs on
// is the one the call names. An ordinary method call pays for none of this.

class Counter {
  n = 3;
  add(k: number, times: number): number {
    this.n += k * times;
    return this.n;
  }
  get(): number {
    return this.n;
  }
  label(prefix: string): string {
    console.log("label runs before it reads");
    return `${prefix}:${this.n}`;
  }
}
class Double extends Counter {
  override get(): number {
    return this.n * 2;
  }
}
class Setter {
  v = 0;
  set(x: number): void {
    this.v = x;
  }
}

const c = new Counter();
const d: Counter = new Double();
const f = c.get;
const g = d.get;
console.log(f.call(c), g.call(d), g.call(c), f.call(d));
const add = c.add;
console.log(add.call(c, 2, 1), c.n, add.apply(d, [5, 1]), d.n);

const attempt = (run: () => unknown): unknown => {
  try {
    return run();
  } catch (e) {
    return `${(e as Error).name}: ${(e as Error).message}`;
  }
};
console.log(attempt(() => f()), attempt(c.get), attempt(d.get));
console.log(attempt(() => c.label.call(undefined, "x")));

const addTwice = c.add.bind(d, 1);
console.log(addTwice(2), d.n, c.n);
const add5 = c.add.bind(c, 5, 2);
console.log(add5(), c.n);
const sum = (a: number, b: number, s: string): string => `${s}${a + b}`;
console.log(sum.bind(null, 1)(2, "="), sum.bind(undefined, 3, 4)("->"));
const tag = c.label.bind(c);
console.log(tag("x"), [1, 2].map(() => tag("y")).join());
console.log(f.bind(d)(), g.bind(c)());

const s = new Setter();
const raw = s.set;
console.log(attempt(() => raw(4)));
raw.call(s, 7);
console.log(s.v);
console.log(d.get.call(c), c.get.call(d), d.get.apply(c, []));
