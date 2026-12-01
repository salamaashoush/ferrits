const o = { a: 1, b: undefined as number | undefined };
console.log(
  o.hasOwnProperty("a"),
  o.hasOwnProperty("b"),
  o.hasOwnProperty("c"),
  o.hasOwnProperty("toString"),
);
console.log(o.propertyIsEnumerable("a"), o.propertyIsEnumerable("c"));
console.log(o.toString(), o.valueOf() === o);

const custom = {
  x: 10,
  toString(): string {
    return "custom:" + this.x;
  },
};
console.log(custom.toString(), custom.hasOwnProperty("x"));

const arr = [10, 20];
console.log(
  arr.hasOwnProperty("0"),
  arr.hasOwnProperty("length"),
  arr.propertyIsEnumerable("0"),
  arr.propertyIsEnumerable("length"),
);

class Box {
  x = 1;
}
const box = new Box();
console.log(
  box.hasOwnProperty("x"),
  box.hasOwnProperty("y"),
  box.propertyIsEnumerable("x"),
  box.toString(),
  box.valueOf() === box,
);

const err = new Error("boom");
console.log(err.hasOwnProperty("message"), err.propertyIsEnumerable("message"));

const m = new Map<string, number>();
const s = new Set<number>();
console.log(m.toString(), s.toString());
