// An instance read out of an `unknown` into a layout keeps its methods as
// properties, the functions its prototype holds, and one called through the
// layout runs on the instance, as `o.m()` does in node. A view's undeclared
// property is answered the same way, and so is an optional method of one:
// `typeof` and `?.()` see whether the instance has it.
class W {
  n = 1;
  destroy(x: number): number { return this.n + x; }
  plain(x: number): number { return x * 2; }
}
class V extends W {
  override plain(x: number): number { return x * 3; }
}

function read(u: unknown): void {
  const o = u as { destroy?: (x: number) => number; plain?: (x: number) => number; n?: number };
  console.log(typeof o.destroy, o.n, o.destroy?.(2), o.plain?.(5));
  const f = o.plain;
  if (f) console.log(f(7));
}
read(new W());
read(new V());
read({ n: 5 });

interface Hooks {
  _write(n: number): void;
  _final?(cb: () => void): void;
}
class A {
  _write(n: number): void { console.log("write", n); }
  _final?(cb: () => void): void;
  constructor(f?: (cb: () => void) => void) { if (f) this._final = f; }
}
class B extends A {
  override _final(cb: () => void): void { console.log("B final"); cb(); }
}
function run(h: Hooks): void {
  h._write(1);
  console.log(typeof h._final);
  if (typeof h._final === "function") h._final?.(() => console.log("done"));
  h._final?.(() => console.log("done2"));
}
run(new A());
run(new A((cb) => { console.log("own final"); cb(); }));
run(new B());
