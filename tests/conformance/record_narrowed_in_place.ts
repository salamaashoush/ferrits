// A document's records read at records of strings, booleans and numbers
// through a type it was asserted to: a key deleted or written through the
// typed name is in the document too, and one read is the same table twice.
interface Manifest { name?: string; dependencies?: Record<string, string>; flags?: Record<string, boolean>; sizes?: Record<string, number> }
const GROUPS = ["dependencies"] as const;
function isObject(v: unknown): v is Record<string, unknown> { return typeof v === "object" && v !== null && !Array.isArray(v); }
const doc: unknown = JSON.parse('{"name":"p","scripts":{"t":"x"},"dependencies":{"a":"1","k":"2","z":"3"},"flags":{"on":true},"sizes":{"x":1.5}}');
const m = doc as Manifest;
for (const g of GROUPS) {
  const map = m[g]!;
  delete map["k"];
  map["n"] = "9";
}
m.flags!["off"] = false;
m.sizes!["y"] = 2;
console.log(JSON.stringify(m), JSON.stringify(doc), m.dependencies === m.dependencies);
if (isObject(doc)) console.log(doc["dependencies"], doc["sizes"], doc["flags"]);
const widened: unknown = { a: "x" } as Record<string, string>;
console.log(widened);
export {};
