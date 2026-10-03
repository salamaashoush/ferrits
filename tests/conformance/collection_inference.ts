// `new Map` and `new Set` with no type arguments hold what the constructor's
// signature infers from the initialiser, which reads a callback's `[k, v]` as
// a pair rather than an array of the union of the two.
interface Workspace { name: string; version: string }
const workspaces: Workspace[] = [
  { name: "app", version: "1.2.0" },
  { name: "lib", version: "0.4.1" },
];
const versions = new Map(workspaces.map((ws) => [ws.name, ws.version]));
const found = versions.get("lib");
console.log(found !== undefined ? found.toUpperCase() : "none", versions.size);

const byName = new Map(workspaces.map((ws) => [ws.name, ws] as const));
console.log(byName.get("app")?.version);

const counts = new Map(Object.entries({ a: 1, b: 2 }));
console.log(counts.get("b"), [...counts.keys()].join(","));

const pairs = new Map([["x", 1], ["y", 2]]);
console.log(pairs.get("y"), pairs.size);

const doubled = new Set([1, 2, 2, 3].map((n) => n * 2));
console.log([...doubled].join(","), new Set("hello").size);

const later = new Map();
later.set("k", 3);
console.log(later.get("k"));
