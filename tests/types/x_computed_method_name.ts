// A method whose name a computed key gave it, which is the same rule a
// computed property already followed: four well-known symbols were the only
// names read here, so a class declaring `[Equal.symbol](that) { ... }` was
// refused outright. Effect declares five of them.
//
// Six passes read the name and all six read it from one place, `key_names`:
// the checker files the member, the builder emits it, and the fixpoint decides
// how a number comes back. Missing the last is not a slow answer but a wrong
// one, the callee settling on an integer return while the call site reads a
// double.
const eq = "~app/Equal" as const;
const hash = "~app/Hash" as const;
const later = "~app/Equal/async" as const;

class Point {
  constructor(
    readonly x: number,
    readonly y: number,
  ) {}
  [eq](that: Point): boolean {
    return this.x === that.x && this.y === that.y;
  }
  [hash](): number {
    return this.x * 31 + this.y;
  }
  static [eq](a: Point, b: Point): boolean {
    return a[eq](b);
  }
  async [later](that: Point): Promise<boolean> {
    return this[eq](that);
  }
}

const a = new Point(1, 2);
const b = new Point(1, 2);

console.log(a[eq](b), a[hash](), Point[eq](a, b));
a[later](b).then((v: boolean) => console.log(v));
