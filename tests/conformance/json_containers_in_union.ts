// A union member a document holds differently from how the union does, a
// `string[]` it holds as cells or a record of numbers, read out of a parsed
// document: through a type guard, and through `x as T`. A container of cells
// stays the document's own, so a write through it is a write to the document.
interface P { files: Record<string, string[] | boolean>; nums: Record<string, number[] | string>; recs: Record<string, Record<string, number> | null> }
function isP(v: unknown): v is P {
  const p = v as P | null;
  return typeof p === "object" && p !== null;
}
const raw = JSON.stringify({ files: { a: ["x", "y"], b: true }, nums: { a: [1, 2.5], b: "s" }, recs: { a: { k: 3 }, b: null } });
const u: unknown = JSON.parse(raw);
if (isP(u)) {
  const a = u.files["a"]!;
  console.log(typeof a === "boolean" ? a : a.join("+"), Array.isArray(a));
  const n = u.nums["a"]!;
  console.log(typeof n === "string" ? n : n.reduce((s, x) => s + x, 0));
  const r = u.recs["a"];
  console.log(r ? r["k"]! + 1 : "none");
  const kept: Record<string, string[] | boolean> = {};
  for (const [k, v] of Object.entries(u.files)) kept[k] = v;
  console.log(JSON.stringify(kept));
}

const u2: unknown = JSON.parse('{"list":[1,"a"],"rec":{"k":1},"n":[[1,2],[3]],"t":["a",1]}');
const doc = u2 as { list: unknown[] | string; rec: Record<string, unknown> | number; n: number[][] | null; t: [string, number] | undefined };
const l = doc.list;
if (typeof l !== "string") { l.push(true); }
console.log(JSON.stringify(doc.list), JSON.stringify(u2));
const r = doc.rec;
if (typeof r !== "number") r["z"] = 2;
console.log(JSON.stringify(u2));
console.log(doc.n?.map((x) => x.length).join(","), doc.t?.[1]);
const v = JSON.parse('[[1,2],true,"s"]') as unknown[];
for (const item of v) {
  const w = item as number[] | boolean | string;
  console.log(typeof w === "object" ? w.reduce((a, b) => a + b, 0) : w);
}
