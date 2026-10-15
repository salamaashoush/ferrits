// A record of interfaces read out of a parsed document, which is upm's
// lockfile: each entry is a record cell, and a record cell is what a view's
// object is read out of, so no entry is set aside as the wrong kind.
interface Entry {
  integrity: string;
  dependencies?: Record<string, string>;
}
interface Lock {
  packages: Record<string, Entry>;
}
const u: unknown = JSON.parse('{"packages":{"a@1":{"integrity":"sha-a","dependencies":{"b":"2"}},"b@2":{"integrity":"sha-b"}}}');
const lock = u as Lock;
for (const [key, entry] of Object.entries(lock.packages)) {
  console.log(key, entry.integrity, JSON.stringify(entry.dependencies ?? {}));
}
const known = { ...lock.packages };
console.log(Object.keys(known), known["b@2"]!.integrity, "a@1" in known);
