// tsllvm-refuses: `this is T` is not supported; name a parameter
// A type predicate over the receiver. Two things are missing and the second is
// the harder one: a `Predicate` here names a parameter by position and `this`
// is not one of them, and the type this narrows to is `Box & { v: string }`,
// which is the same class with one field at a narrower type. A class is a
// layout, so that is a second layout rather than a narrowing of the first.
// A predicate over a parameter is built and says the same thing.
class Box {
  v: string | number;
  constructor(v: string | number) { this.v = v; }
  isText(): this is Box & { v: string } { return typeof this.v === "string"; }
}
const b = new Box("hi");
console.log(b.isText() ? b.v.length : 0);
