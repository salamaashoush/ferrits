// A function an instance holds under a method's name is called in place of
// the method, with the instance as `this`, in a class hierarchy as well:
// over a subclass's override, and through a base-typed list.
interface Opts { read?(this: Base, n: number): void }
class Base {
  name = "base";
  constructor(o?: Opts) {
    if (o?.read !== undefined) this._read = o.read;
  }
  _read(n: number): void { console.log("base read", n, this.name); }
  go(n: number): void { this._read(n); }
}
class Sub extends Base {
  override name = "sub";
  override _read(n: number): void { console.log("sub read", n, this.name); }
}
class Leaf extends Sub {}
new Base().go(1);
new Base({ read(n) { console.log("opt read", n, this.name); } }).go(2);
new Sub().go(3);
new Sub({ read(n) { console.log("opt over sub", n, this.name); } }).go(4);
new Leaf().go(5);
const all: Base[] = [new Base(), new Sub(), new Leaf({ read(n) { console.log("leaf opt", n); } })];
for (const b of all) b._read(6);
