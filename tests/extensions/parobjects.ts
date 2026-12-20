// `ferrits:parallel` over an array the runtime counts, rather than a width.
//
// A data-parallel call used to need a typed array, with `parMap` over a
// `string[]` the one exception. What every one of them needs is that the array
// and everything under it can be *handed to the threads*: the count of a value
// two threads hold has to move into the reference-count encoding's negative
// half before the pool wakes, and that walk is the emitter's, one function per
// layout beside the release and the structured clone it already writes.
//
// So an array of records goes through, and so does an array of arrays, an
// array of class instances and an ordinary `number[]`. What a `parMap` answers
// follows the *body* rather than the array, which a width cannot do: mapping a
// `Row[]` to a `string[]` is one call here and was a refusal.
//
// Paired with `parobjects.reference.ts`, which is the same program with every
// parallel step written out as the loop it is, run under node. That is what
// pins the semantics against a real engine rather than against a golden file
// this repository wrote for itself.
import {
  parAll,
  parAny,
  parCount,
  parFilter,
  parFindIndex,
  parMap,
  parReduce,
  parSort,
} from "ferrits:parallel";

interface Row {
  id: number;
  name: string;
  tags: string[];
}

class Point {
  x: number;
  y: number;
  // Written out rather than as parameter properties: node's strip-only mode
  // refuses those, and the reference beside this file has to run under node.
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}

const N = 6000;

const rows: Row[] = [];
for (let i = 0; i < N; i++) {
  const k = i % 7;
  rows.push({ id: k, name: "row-" + k, tags: k % 2 === 0 ? ["even"] : ["odd", "x"] });
}

// A record in, a string out: the element type changes across the call.
const labels = parMap(rows, (r) => r.name + "/" + r.tags.length);
console.log("labels " + labels.length + " " + labels[0] + " " + labels[N - 1]);

// An ordinary `number[]`, which is eight bytes an element and no width at all.
const nums: number[] = [];
for (let i = 0; i < N; i++) nums.push((i % 13) + 1);
const tripled = parMap(nums, (n) => n * 3);
console.log("tripled " + tripled[0] + " " + tripled[N - 1] + " " + tripled.length);

// An array of arrays, whose element walk is the same question one level down.
const nested: number[][] = [];
for (let i = 0; i < 64; i++) {
  const row: number[] = [];
  for (let j = 0; j <= i % 5; j++) row.push(j);
  nested.push(row);
}
console.log("nested " + parMap(nested, (xs) => xs.length).join(","));

// A class instance, whose layout the walk reads off the class rather than off
// a shape. Only where nothing extends it: the walk is written from the fields
// the static type declares, and a subclass has fields it would not reach.
const pts: Point[] = [];
for (let i = 0; i < 32; i++) pts.push(new Point(i, i * 2));
const moved = parMap(pts, (p) => new Point(p.x + 1, p.y + 1));
console.log("points " + moved[0]!.x + "," + moved[0]!.y + " " + moved[31]!.x + "," + moved[31]!.y);

// A fold whose partials cannot be a `Float64Array`: what a counted fold needs
// is an array of the element type seeded with the identity.
const names: string[] = [];
for (let i = 0; i < 200; i++) names.push("n" + (i % 10));
console.log("joined " + parReduce(names, "", (a, b) => a + b).length);
console.log("summed " + parReduce(nums, 0, (a, b) => a + b));

// The predicates, whose body takes the element and answers a boolean. Their
// result is a constant and their parameter is not, which is what the hint
// beside their rule is for.
console.log("count " + parCount(rows, (r) => r.id === 3));
console.log("any " + parAny(rows, (r) => r.tags.length === 2));
console.log("all " + parAll(rows, (r) => r.id < 7));
console.log("find " + parFindIndex(rows, (r) => r.id === 4));

// A sort with the order the program wrote. What is sorted is the array's
// *indices*, which is what lets one sort serve a width and a pointer both: the
// parallel merge sort here is over doubles and an index is one. It is stable,
// so rows with the same `id` keep the order they were in, and the numeric sort
// beside it is untouched, its comparison being chosen once per run rather than
// once per element.
const byId = parSort(rows.slice(0, 64), (a, b) => a.id - b.id);
console.log("sorted " + byId.map((r) => r.id).join(","));
console.log("stable " + byId.map((r) => r.name).slice(0, 6).join(","));

const widths = new Float64Array(8);
for (let i = 0; i < 8; i++) widths[i] = (i * 5) % 8;
console.log("desc " + Array.from(parSort(widths, (a, b) => b - a)).join(","));

// Two passes, and the second writes each slice's run at the offset the first
// left it. The order is the input's, which is what a program expects.
const kept = parFilter(rows, (r) => r.id % 3 === 0);
console.log("filtered " + kept.length + " " + kept[0]!.name + " " + kept[kept.length - 1]!.name);
