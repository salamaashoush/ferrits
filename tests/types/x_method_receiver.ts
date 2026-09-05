// The three ways a program names a method and its receiver together. None of
// them makes a value out of the method: `c.m` on its own is the method with no
// receiver, and each of these puts one back before calling, so each is the call
// `recv.m(...)` written differently and lowers to it.
class Counter {
  n: number;
  constructor(n: number) { this.n = n; }
  add(k: number): number { return this.n + k; }
  label(): string { return `n=${this.n}`; }
}
const c = new Counter(3);
console.log(c.add.call(c, 4), c.label.call(c));
const args: [number] = [5];
console.log(c.add.apply(c, args));
const bound = c.add.bind(c);
console.log(bound(6));

// Through the vtable, where the receiver decides which body runs.
class Base { who(): string { return "base"; } }
class Sub extends Base { who(): string { return "sub"; } }
const each: Base[] = [new Base(), new Sub()];
for (const b of each) console.log(b.who.call(b));
