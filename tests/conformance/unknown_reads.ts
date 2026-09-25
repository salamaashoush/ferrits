// An `unknown` read at an object type: a class instance or a wider layout in
// it is read field by field into the one the assertion names, as a record is,
// and `"k" in u` asks the value, so a record without the key answers false
// and a class that declares it answers true.
class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
}
class Other { z = 1; }

const held: unknown = new Point(1, 2);
console.log((held as { x: number }).x);

function read(v: unknown): number {
  if (typeof v === "object" && v !== null && "x" in v) return (v as { x: number }).x;
  return -1;
}
console.log(read(new Point(3, 4)), read(JSON.parse('{"x":9}')), read(null), read("s"), read(new Other()));

function has(u: unknown): boolean {
  return typeof u === "object" && u !== null && "a" in u;
}
console.log(has({ b: 1 }), has({ a: 1 }), has([1]), has(null), has(JSON.parse('{"b":2}')));

const wide: unknown = { x: 5, y: 6, z: 7 };
console.log((wide as { x: number; y?: number }).y);
console.log("y" in (held as object), "z" in (held as object));

// After `"k" in u` the member is read off whatever `u` holds, a record's key
// or a boxed class's field, as the `unknown` `tsc` types it.
function field(v: unknown): unknown {
  if (typeof v === "object" && v !== null && !Array.isArray(v) && "x" in v) return v.x;
  return "none";
}
console.log(field(new Point(7, 8)), field(new Other()), field(JSON.parse('{"x":5}')), field({ x: "lit" }), field(3));
