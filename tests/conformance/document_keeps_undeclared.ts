// An object read out of a document keeps the properties its type does not
// declare, where the document had them. A program that reads a file as an
// interface naming the three members it cares about, changes one and writes
// the file back has to write back everything else too, in the order it was.

interface Manifest {
  name?: string;
  version?: string;
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
}

const raw = `{
  "name": "demo",
  "private": true,
  "scripts": { "build": "tsc", "test": "node --test" },
  "dependencies": { "left": "^1.0.0" },
  "2": "an index-like name sorts first",
  "license": "MIT"
}`;

const doc = JSON.parse(raw) as Manifest;

// Every walk sees them, in the document's order.
console.log(Object.keys(doc));
for (const key in doc) console.log("in:", key);
console.log(doc);
console.log(JSON.stringify(doc));
console.log(JSON.stringify(doc, undefined, 2) === JSON.stringify(JSON.parse(raw), undefined, 2));
console.log("scripts" in doc, "missing" in doc, Object.hasOwn(doc, "license"), Object.hasOwn(doc, "version"));

// A member set for the first time goes after everything the object has, one
// that was there keeps its place, and one deleted and put back goes to the end.
doc.version = "1.2.3";
doc.dependencies = { ...doc.dependencies, right: "^2.0.0" };
console.log(JSON.stringify(doc));
delete doc.name;
console.log(Object.keys(doc));
doc.name = "renamed";
doc.devDependencies = { tool: "^3.0.0" };
console.log(JSON.stringify(doc, undefined, 2));

// A copy has them, and a later entry of the literal lands where node puts it.
const copy = { ...doc };
console.log(JSON.stringify(copy), copy === doc);
const bumped: Manifest = { ...doc, version: "2.0.0" };
console.log(JSON.stringify(bumped));
const fronted: Manifest = { version: "0.0.1", ...doc };
console.log(Object.keys(fronted), fronted.version);

// Two documents spread together: the first's order, the second's values.
const other = JSON.parse('{"license":"ISC","extra":[1,{"deep":null}],"name":"other"}') as Manifest;
const merged = { ...doc, ...other };
console.log(JSON.stringify(merged));

// A literal of the same type keeps nothing and behaves as it always did.
const plain: Manifest = { version: "9.9.9", name: "plain" };
console.log(Object.keys(plain), JSON.stringify({ ...plain, ...doc }).length, JSON.stringify({ ...doc, ...plain }));

// What is left after a pattern takes a member out.
const { name, ...others } = doc;
console.log(name, Object.keys(others));

// `Object.assign` into a new object and into one that exists.
const assigned = Object.assign({}, other, { version: "3.0.0" });
console.log(JSON.stringify(assigned));
const target: Manifest = { name: "target" };
Object.assign(target, other);
console.log(JSON.stringify(target));

// A clone is a second object with its own copies.
const cloned = structuredClone(doc);
cloned.version = "clone";
console.log(JSON.stringify(cloned) !== JSON.stringify(doc), Object.keys(cloned).join());

// As a record, which is every property it has.
type Loose = { id?: number; label?: string };
const loose = JSON.parse('{"label":"l","more":[true],"id":7}') as Loose;
const record: Record<string, unknown> = loose;
console.log(Object.keys(record), record["more"], record["id"]);

// Nested documents keep theirs too, and an array of them each its own.
interface Workspace { root: Manifest; members: Manifest[] }
const space = JSON.parse('{"root":{"name":"r","x":1},"members":[{"y":2,"name":"a"},{"name":"b"}],"z":3}') as Workspace;
console.log(JSON.stringify(space), Object.keys(space.members[0]!), Object.keys(space.members[1]!));

// A replacer is handed them like any other property.
console.log(JSON.stringify(other, (key, value) => (key === "extra" ? undefined : value)));
console.table([other]);
