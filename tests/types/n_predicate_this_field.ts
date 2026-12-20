// ferrits-refuses: `&` joins object types
// The other shape of a receiver predicate: `this is Box & { v: string }` is the
// same class with one field at a narrower type. A class is a layout here, so
// that is a second layout rather than a narrowing of the first, and there is
// nothing for the value to become. `this is Subclass` narrows to a type that
// exists and is built.
class Box {
  v: string | number;
  constructor(v: string | number) { this.v = v; }
  isText(): this is Box & { v: string } { return typeof this.v === "string"; }
}
const b = new Box("hi");
console.log(b.isText() ? b.v.length : 0);
