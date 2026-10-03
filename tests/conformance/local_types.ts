// A type a function body declares, and a platform type no table here names,
// read as the check stage resolves them.
export {};
function count(doc: { importers?: Record<string, unknown> }) {
  type Importer = Record<string, Record<string, { specifier?: string; version?: string }>>;
  const importers = (doc.importers ?? {}) as Record<string, Importer>;
  let n = 0;
  for (const [, deps] of Object.entries(importers)) for (const [, d] of Object.entries(deps)) n += Object.keys(d).length;
  return n;
}
console.log(count({ importers: { ".": { dependencies: { a: { specifier: "^1", version: "1.0.0" } } } } }));
const settled = await Promise.allSettled([Promise.resolve(1)]);
for (const s of settled) if (s.status === "fulfilled") console.log((s as PromiseFulfilledResult<number>).value);

function area(w: number, h: number) {
  interface Rect { w: number; h: number }
  const r: Rect = { w, h };
  return r.w * r.h;
}
console.log(area(3, 4));
