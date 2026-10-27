// A function an instance is given under a method a base declares, the way
// a stream's constructor takes `read` from its options: a call and a
// `typeof` through the base see the instance's own, and an override below
// still yields to it.
class Base {
  name = "base";
  hook?(n: number): string;
  run(n: number): string { return typeof this.hook === "function" ? this.hook(n) : "no hook"; }
  greet(): string { return "proto greet " + this.name; }
}
interface Opts { hook?(this: Base, n: number): string; greet?(this: Base): string }
class Mid extends Base {
  constructor(o?: Opts) {
    super();
    this.name = "mid";
    if (o?.hook !== undefined) this.hook = o.hook;
    if (o?.greet !== undefined) this.greet = o.greet;
  }
}
class Leaf extends Mid {
  override greet(): string { return "leaf greet " + this.name; }
}
function callAll(b: Base): string { return `${b.run(2)} | ${b.greet()} | ${typeof b.hook}`; }
console.log(callAll(new Base()));
console.log(callAll(new Mid()));
console.log(callAll(new Mid({ hook(n) { return "hooked " + n + " " + this.name; }, greet() { return "own greet"; } })));
console.log(callAll(new Leaf()));
console.log(callAll(new Leaf({ greet() { return "own leaf greet"; } })));
