// A class instance prints as node prints one, which this refused to compile:
// the class's name and its own fields, a base's before a subclass's and each
// class's in the order it declares them, a declared field never assigned as
// `undefined`, a private `#` field not at all, and the class the value is
// rather than the one its type names. Past the depth limit it is its name in
// brackets.
class Point {
  x = 1;
  y?: number;
  label: string;
  #secret = 5;
  constructor(label: string) {
    this.label = label;
  }
  get twice(): number { return this.x * 2 + this.#secret; }
}
class Point3 extends Point {
  z = [3];
}
class Empty {}
const base: Point = new Point3("c");
console.log(new Point("a"), base, new Empty());
console.log([new Point("b")], { p: new Point("d") });
console.log({ a: { b: { c: new Point("deep") } } });
const shapes: Point[] = [new Point("e"), new Point3("f")];
console.log(shapes);

// `AggregateError` constructed directly: the errors are copied into an array of
// its own, and the message and the cause are `Error`'s.
const errors = [new Error("a"), new TypeError("b")];
const agg = new AggregateError(errors, "agg", { cause: "why" });
errors.push(new RangeError("c"));
console.log(agg.message, agg.name, agg.errors.length, agg.errors[1] instanceof TypeError, agg instanceof Error);
console.log(agg.stack?.split("\n")[0], String(agg));
