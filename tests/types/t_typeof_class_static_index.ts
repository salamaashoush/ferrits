// A class's static named through its constructor's type.
//
// `(typeof C)["from"]` is the static's own type, which is how a declaration
// file or a generated probe names a member that lives on the constructor.
// The constructor was a signature with nothing to index, so every such
// access was refused.
class Point {
  static readonly origin = 0;
  static from(x: number): Point { return new Point(x); }
  constructor(readonly x: number) {}
}

type From = (typeof Point)["from"];
type Origin = (typeof Point)["origin"];

const make: From = Point.from;
const zero: Origin = Point.origin;
console.log(make(3).x, zero);
export {};
