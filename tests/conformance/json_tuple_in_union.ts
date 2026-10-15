// A tuple only a union names, read out of a parsed document through a type
// guard: the document holds it as an array and the union as a layout, so the
// value has to be read into the tuple rather than kept as the array.
type Stamp = [size: string, mtime: string, ctime: string, ino: string];
interface Proof {
  patterns: string;
  files: Record<string, Stamp | boolean>;
}
function isProof(v: unknown): v is Proof {
  const p = v as Proof | null;
  return typeof p === "object" && p !== null && typeof p.patterns === "string";
}
const raw = JSON.stringify({
  patterns: "packages/*",
  files: { "a/package.json": ["119", "17920", "17921", "8637"], "b/package.json": true, "c/package.json": false },
});
for (let i = 0; i < 3; i++) {
  const parsed: unknown = JSON.parse(raw);
  if (!isProof(parsed)) continue;
  const kept: Record<string, Stamp | boolean> = {};
  for (const [name, stamp] of Object.entries(parsed.files)) kept[name] = stamp;
  const a = kept["a/package.json"]!;
  console.log(JSON.stringify(kept), Array.isArray(a), typeof a === "boolean" ? a : a[3]);
}

const t: Stamp = ["1", "2", "3", "4"];
const maybe: Stamp | undefined = t.length > 9 ? undefined : t;
const either: Stamp | boolean | string[] = t.length > 9 ? true : t;
const list: Stamp | boolean | string[] = t.length > 9 ? true : ["x"];
const flag: Stamp | boolean | string[] = t.length > 9 ? t : false;
console.log(Array.isArray(t), Array.isArray(maybe), Array.isArray(either), Array.isArray(list), Array.isArray(flag));
