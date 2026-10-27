// An optional method a class declares without a body is a function only where
// the instance or a class under it supplies one: `typeof` says so, a test
// before the call reads it, and a call through nothing throws node's TypeError.
interface Opts { final?(this: Base, cb: (e?: Error | null) => void): void }
class Base {
  name = "base";
  constructor(o?: Opts) {
    if (o?.final !== undefined) this._final = o.final;
  }
  _final?(cb: (e?: Error | null) => void): void;
  go(): void {
    if (typeof this._final === "function") this._final((e) => console.log(this.name, "final done", e?.message ?? null));
    else console.log(this.name, "no final");
  }
}
class Sub extends Base {
  override name = "sub";
  override _final(cb: (e?: Error | null) => void): void { cb(null); }
}
class Leaf extends Sub {}
class Other extends Base { override name = "other"; }
new Base().go();
new Sub().go();
new Leaf().go();
new Other().go();
new Base({ final(cb) { cb(new Error("x")); } }).go();
new Other({ final(cb) { cb(null); } }).go();
const list: Base[] = [new Base(), new Sub(), new Other()];
console.log(list.map((b) => typeof b._final).join(","));
try {
  (new Base() as unknown as { _final(cb: () => void): void })._final(() => {});
} catch (e) {
  console.log((e as Error).name);
}
