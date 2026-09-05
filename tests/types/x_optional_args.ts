// A parameter with a `?` or a default may be left off, and the count that
// actually arrived is what decides whether the default runs. That count is an
// argument of its own, appended by the caller, so every path that calls a body
// has to append it: a method that did not read whatever followed its arguments
// and answered as though the last one had been left off.
class C {
  n = 0;
  m(a: number, b?: string): string { return `${a}${b ?? "-"}`; }
  d(a: number, b: string = "="): string { return `${a}${b}`; }
  #g(a: number, b?: string): string { return `#${a}${b ?? "-"}`; }
  priv(): string { return `${this.#g(1)} ${this.#g(1, "x")}`; }
  static s(a: number, b?: string): string { return `s${a}${b ?? "-"}`; }
}
class D extends C {
  m(a: number, b?: string): string { return `D${super.m(a, b)}`; }
}
function f(a: number, b?: string): string { return `f${a}${b ?? "-"}`; }
function g(a: number, b: string = "="): string { return `g${a}${b}`; }

const c = new C();
console.log(c.m(1), c.m(1, "x"), c.d(1), c.d(1, "y"));
console.log(c.priv());
console.log(C.s(1), C.s(1, "z"));
console.log(f(1), f(1, "x"), g(1), g(1, "y"));
// Through the vtable, where the receiver decides which body runs.
const each: C[] = [new C(), new D()];
for (const x of each) console.log(x.m(2), x.m(2, "q"));
