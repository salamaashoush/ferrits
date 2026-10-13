// `this` in a static member is the class: a method, an accessor, an
// initialiser and a static block each read and write the class's statics
// through it, call its other statics, hand it on as a value and construct
// it with `new this(...)`.
export {};

class Counter {
  static count = 0;
  static step = 2;
  static label = "counter";
  static ratio = 1;
  static log: string[] = [];
  static doubled = this.step * 2;
  static {
    this.log.push("block:" + this.label);
    this.count = 10;
  }
  n: number;
  constructor(n: number) {
    this.n = n;
  }
  static bump(): number {
    this.count += this.step;
    return this.count;
  }
  static next(): number {
    return this.count++;
  }
  static halve(): number {
    this.ratio = this.ratio / 2;
    return this.ratio;
  }
  static make(n: number): Counter {
    return new this(n);
  }
  static get described(): string {
    return this.label + ":" + this.count;
  }
  static set described(v: string) {
    this.label = v;
  }
  static self(): typeof Counter {
    return this;
  }
  static twice(): number {
    return this.bump() + this.bump();
  }
  static later(): () => number {
    return () => this.count + 1;
  }
  static each(xs: number[]): number[] {
    return xs.map((x) => x * this.step);
  }
  static async soon(): Promise<string> {
    await Promise.resolve();
    return this.label + "!";
  }
  static *steps(): Generator<number> {
    yield this.step;
    yield this.step * 2;
  }
  static orStep(by?: number): number {
    return by ?? this.step;
  }
}

console.log(Counter.doubled, Counter.count, Counter.log.join(","));
console.log(Counter.bump(), Counter.bump(), Counter.next(), Counter.count);
console.log(Counter.halve(), Counter.halve(), Counter.ratio);
console.log(Counter.make(7).n, Counter.make(8) instanceof Counter);
console.log(Counter.described);
Counter.described = "renamed";
console.log(Counter.described, Counter.label);
console.log(Counter.self() === Counter, Counter.self().count === Counter.count);
console.log(Counter.twice());
console.log(Counter.later()());
console.log(Counter.each([1, 2, 3]).join(","));
console.log([...Counter.steps()].join(","));
console.log(Counter.orStep(), Counter.orStep(9));
Counter.soon().then((s) => console.log(s));

// A private static is the class's own, named through the class, and a
// static that makes instances keeps them where every call finds them.
class Registry {
  static #seen = 0;
  static entries: Registry[] = [];
  static register(): Registry {
    const made = new this();
    this.entries.push(made);
    Registry.#seen += 1;
    return made;
  }
  static get seen(): number {
    return Registry.#seen;
  }
}
Registry.register();
Registry.register();
console.log(Registry.seen, Registry.entries.length);
