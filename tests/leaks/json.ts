// A document written every turn, and everything it touched given back.
//
//   ./target/release/tsllvm build --stats examples/leaks/json.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. `JSON.stringify`
// is the shape where a leak would be quiet: the walk is emitted at the call,
// so every field read is a reference the release pass has to place, and there
// are as many of those as the layout has fields. One that goes missing costs a
// string per property per call rather than one string.
//
// The writer itself is the other half. It is not a counted object, so the only
// thing that frees it is `ts_json_end`, and a walk that threw part way through
// would strand it. Nothing here throws; what this checks is the ordinary path,
// which is the one that runs a million times.
//
// Six shapes, and each is a different set of references:
//
//   a layout of scalars, which reads a string field and a number field.
//   a layout with an optional, so the branch that skips a name is walked as
//     often as the branch that writes one.
//   an array of layouts, which is a loop whose body reads out of the payload.
//   an array of arrays, so the nesting is more than one deep.
//   a typed array, whose keys are built rather than constants.
//   a class, whose fields come from the hierarchy rather than from a literal.

const TURNS = Number(process.argv[2] ?? "500");

interface Row { id: number; name: string; tags: string[] }
interface Sparse { a: number; b?: string }

class Base {
  kind: string = "base";
  n: number = 1;
}
class Kid extends Base {
  extra: boolean = true;
}

const rows: Row[] = [
  { id: 1, name: "first", tags: ["x", "y"] },
  { id: 2, name: "second", tags: [] },
];
const jagged: { deep: number[][] } = { deep: [[1], [2, 3], []] };
const bytes = new Uint8Array(4);
bytes[0] = 1;
bytes[1] = 2;
bytes[2] = 3;
bytes[3] = 255;

let total = 0;

for (let turn = 0; turn < TURNS; turn++) {
  // Scalars, and a string built per turn so the walk reads something the
  // release pass has to place rather than a literal it never counts.
  const point: { x: number; y: string } = { x: turn, y: "row-" + turn };
  total += JSON.stringify(point).length;

  // The two branches of an optional, both of them every turn.
  const full: Sparse = { a: turn, b: "here" };
  const bare: Sparse = { a: turn };
  total += JSON.stringify(full).length + JSON.stringify(bare).length;

  // A loop whose body reads out of a payload, nested one deeper each way.
  total += JSON.stringify(rows).length;
  total += JSON.stringify(jagged).length;

  // Keys built rather than constants, which is the one place the writer
  // allocates a name of its own.
  total += JSON.stringify(bytes).length;

  // A hierarchy, whose fields come from two class bodies.
  total += JSON.stringify(new Kid()).length;

  // Indented, which is the path that writes the most and holds the most.
  total += JSON.stringify(rows, null, 2).length;
}

console.log(total);

export {};
