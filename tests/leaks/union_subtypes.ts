// A value that goes into a union under a member it is not, but is a subtype of.
//
//   ./target/release/tsllvm build --stats examples/leaks/union_subtypes.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// A union holds its tag in the low three bits of the pointer, and tag zero is
// reserved for the values that are not there, so a member the builder cannot
// name puts the value in the cell as a bare pointer and the sum's release then
// has no arm for it. Nothing crashes and nothing counts wrong: the block is
// simply never freed, which is why `--rc-check` was green over this for as
// long as it existed and only `--sanitize` and `--stats` ever saw it.
//
// Three ways a value is a member of a union without being that member's type,
// each a rule `Infer::compatible` has and `Ty::assignable_to` does not:
//
//   - a node `Buffer` under a `Uint8Array`, which is what
//     `node:stream/consumers` hands a `string | Uint8Array` and is the shape
//     that found this;
//   - a subclass under its base, whose release goes through the vtable;
//   - a `CustomEvent` under an `Event`, five surfaces over one `TsEvent`.
const TURNS = Number(process.argv[2] ?? "500");

class Shape {
  name: string;
  constructor(name: string) {
    this.name = name;
  }
}

class Circle extends Shape {
  radius: number;
  constructor(radius: number) {
    super("circle");
    this.radius = radius;
  }
}

function widthOf(v: string | Uint8Array): number {
  return typeof v === "string" ? v.length : v.byteLength;
}

function nameOf(v: number | Shape): string {
  return typeof v === "number" ? "n" + v : v.name;
}

function kindOf(v: string | Event): string {
  return typeof v === "string" ? v : v.type;
}

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  // The one `node:stream/consumers` reaches, and the only case here with a
  // payload big enough that a leak shows in bytes rather than in headers.
  const buf = Buffer.alloc(11);
  buf.writeUInt32BE(i >>> 0, 0);
  sink += widthOf(buf);

  sink += nameOf(new Circle(i)).length;
  sink += kindOf(new CustomEvent("tick", { detail: i })).length;
}

console.log("sink=" + sink);
