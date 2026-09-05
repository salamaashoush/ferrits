// `structuredClone`, by the shape of what is copied.
//
// Node serialises to a byte stream and reads it back; here the walk is a
// function the compiler wrote for that layout, so a copy is an allocation, a
// `memcpy` and a memo entry per node. The per-shape nanoseconds below are the
// point of the file: which shapes are allocator-bound and which are memory
// bound is what says where the next nanosecond is.
interface Inner {
  a: number;
  b: number;
}
interface Nested {
  id: number;
  name: string;
  tags: string[];
  inner: Inner;
}
interface Pair {
  left: Inner;
  right: Inner;
}

const plain = { id: 1, n: 2 };
const withStr = { id: 1, name: "a name of some length" };
const nested: Nested = { id: 1, name: "n", tags: ["x", "y"], inner: { a: 1, b: 2 } };
const one: Inner = { a: 1, b: 2 };
const pair: Pair = { left: one, right: one };
const nums: number[] = [];
for (let i = 0; i < 1000; i++) nums.push(i);
const doubles = new Float64Array(8000);
for (let i = 0; i < 8000; i++) doubles[i] = i;
const rows: Inner[] = [];
for (let i = 0; i < 1000; i++) rows.push({ a: i, b: i });
const words: string[] = [];
for (let i = 0; i < 1000; i++) words.push("w" + i);
const table = new Map<string, number>();
for (let i = 0; i < 1000; i++) table.set("k" + i, i);

let sink = 0;
const names: string[] = [];
const each: number[] = [];

function report(name: string, ms: number, n: number, per: number): void {
  names.push(name);
  each.push(Math.round((ms * 1e6) / (n * per)));
}

const total = Date.now();

let t = performance.now();
for (let i = 0; i < 500000; i++) sink += structuredClone(plain).n;
report("{ id, n }", performance.now() - t, 500000, 1);

t = performance.now();
for (let i = 0; i < 500000; i++) sink += structuredClone(withStr).id;
report("{ id, name }", performance.now() - t, 500000, 1);

t = performance.now();
for (let i = 0; i < 200000; i++) sink += structuredClone(nested).inner.a;
report("{ id, name, tags, inner }", performance.now() - t, 200000, 1);

t = performance.now();
for (let i = 0; i < 500000; i++) sink += structuredClone(pair).left.a;
report("two fields, one object", performance.now() - t, 500000, 1);

t = performance.now();
for (let i = 0; i < 20000; i++) sink += structuredClone(nums).length;
report("number[] x1000", performance.now() - t, 20000, 1);

t = performance.now();
for (let i = 0; i < 5000; i++) sink += structuredClone(doubles).length;
report("Float64Array x8000", performance.now() - t, 5000, 1);

t = performance.now();
for (let i = 0; i < 200; i++) sink += structuredClone(rows).length;
report("{ a, b }[] x1000", performance.now() - t, 200, 1);

t = performance.now();
for (let i = 0; i < 200; i++) sink += structuredClone(words).length;
report("string[] x1000", performance.now() - t, 200, 1);

t = performance.now();
for (let i = 0; i < 100; i++) sink += structuredClone(table).size;
report("Map<string, number> x1000", performance.now() - t, 100, 1);

console.log("clone:" + (Date.now() - total));
for (let i = 0; i < names.length; i++) {
  console.log("  " + names[i]!.padEnd(28) + String(each[i]!).padStart(7) + " ns");
}
console.log("check:" + sink);
