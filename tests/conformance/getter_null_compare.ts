// A test against `null` reads the type a path was declared with, and a
// getter's declared type is its return type: a store before it narrows the
// path, and the comparison is still one `tsc` accepts and node answers.
class Box {
  v = 1;
}
class Holder {
  kept: Box | null = null;
  get box(): Box | null { return this.kept; }
  set box(b: Box | null) { this.kept = b; }
}
const h = new Holder();
const clear = (): void => { h.box = null; };
h.box = new Box();
console.log(h.box === null, h.box !== null);
clear();
console.log(h.box === null);
