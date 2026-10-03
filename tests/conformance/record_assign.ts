// `Object.assign({}, record)` copies the record, which `tsc` types as
// `{} & Record<K, V>`; a store into the copy leaves the original alone.
const known: Record<string, number> = { a: 1 };
const copy = Object.assign({}, known);
copy["b"] = 2;
console.log(JSON.stringify(copy), JSON.stringify(known));
const merged = Object.assign({}, known, { c: 3 } as Record<string, number>, undefined);
console.log(merged, Object.keys(merged));
const shape = Object.assign({}, { x: 1 }, { y: "s" });
console.log(shape.x, shape.y);

// A record of string literals beside one of strings is the one record type.
interface Shape { bin?: Record<string, string>; peers?: Record<string, "optional" | "required"> }
function size(map: Record<string, string> | undefined): number {
  return Object.keys(map ?? {}).length;
}
const s: Shape = { bin: { a: "b", c: "d" }, peers: { p: "optional" } };
for (const field of ["bin", "peers"] as const) console.log(field, size(s[field]));

// A position wanting `string[]` says nothing about what `.map` was called on.
interface Entry { key: string; n: number }
const wanted = new Map<string, Entry>([["a", { key: "k1", n: 1 }], ["b", { key: "k2", n: 2 }]]);
const keys: string[] = [...wanted.values()].map((entry) => entry.key);
const unique = new Set([...wanted.values()].map((entry) => entry.key));
const filled: number[] = new Array(3).fill(0);
console.log(keys, [...unique], filled);
