// The reference for `parobjects.ts`. The same program with every parallel step
// written out as the loop it is, which is what node runs.
//
// A `parMap` over a pure body is a `map` that happens on several threads, and
// a `parReduce` over an associative step with its identity is a `reduce`: the
// answers have to agree element for element, and that agreement is the whole
// of what `ferrits:parallel` promises.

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

const labels = rows.map((r) => r.name + "/" + r.tags.length);
console.log("labels " + labels.length + " " + labels[0] + " " + labels[N - 1]);

const nums: number[] = [];
for (let i = 0; i < N; i++) nums.push((i % 13) + 1);
const tripled = nums.map((n) => n * 3);
console.log("tripled " + tripled[0] + " " + tripled[N - 1] + " " + tripled.length);

const nested: number[][] = [];
for (let i = 0; i < 64; i++) {
  const row: number[] = [];
  for (let j = 0; j <= i % 5; j++) row.push(j);
  nested.push(row);
}
console.log("nested " + nested.map((xs) => xs.length).join(","));

const pts: Point[] = [];
for (let i = 0; i < 32; i++) pts.push(new Point(i, i * 2));
const moved = pts.map((p) => new Point(p.x + 1, p.y + 1));
console.log("points " + moved[0]!.x + "," + moved[0]!.y + " " + moved[31]!.x + "," + moved[31]!.y);

const names: string[] = [];
for (let i = 0; i < 200; i++) names.push("n" + (i % 10));
console.log("joined " + names.reduce((a, b) => a + b, "").length);
console.log("summed " + nums.reduce((a, b) => a + b, 0));

console.log("count " + rows.filter((r) => r.id === 3).length);
console.log("any " + rows.some((r) => r.tags.length === 2));
console.log("all " + rows.every((r) => r.id < 7));
console.log("find " + rows.findIndex((r) => r.id === 4));

const byId = rows.slice(0, 64).sort((a, b) => a.id - b.id);
console.log("sorted " + byId.map((r) => r.id).join(","));
console.log("stable " + byId.map((r) => r.name).slice(0, 6).join(","));

const widths = new Float64Array(8);
for (let i = 0; i < 8; i++) widths[i] = (i * 5) % 8;
console.log("desc " + Array.from(widths.sort((a, b) => b - a)).join(","));

const kept = rows.filter((r) => r.id % 3 === 0);
console.log("filtered " + kept.length + " " + kept[0]!.name + " " + kept[kept.length - 1]!.name);
