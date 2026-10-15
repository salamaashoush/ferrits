// An object the program made, put into an `unknown` and asserted back to a
// record, or to an interface whose field is a record: a class field holding a
// literal is read into the record directly, and a boxed layout is the record
// of its fields, as a layout read as a record is.
interface Entry {
  integrity: string;
  dependencies?: Record<string, string>;
}
interface Lock {
  packages: Record<string, Entry>;
}
class Pkg implements Entry {
  integrity = "sha-c";
  dependencies = { z: "1" };
}

const one: unknown = new Pkg();
const entry = one as Entry;
console.log(entry.integrity, entry.dependencies?.["z"]);

const many: unknown = { k: new Pkg() };
const record = many as Record<string, Entry>;
console.log(Object.keys(record), record["k"]!.integrity);

const lockish: unknown = { packages: { "c@3": new Pkg() } };
const lock = lockish as Lock;
console.log(Object.keys(lock.packages), lock.packages["c@3"]!.integrity, lock.packages["c@3"]!.dependencies!["z"]);

interface Opts {
  name: string;
  tags: { a: string; b: string };
}
function make(n: number): Opts {
  return { name: "o" + n, tags: { a: "x", b: "y" } };
}
const boxed: unknown = make(1);
console.log(Object.keys(boxed as Record<string, unknown>));
const tags: unknown = make(2).tags;
const named = tags as Record<string, string>;
console.log(Object.keys(named), named["b"]);
