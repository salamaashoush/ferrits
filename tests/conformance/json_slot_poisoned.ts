// A record read out of a document keeps a property whose value its type does
// not hold, as node does: `bun.lock` writes `"name": "fl"` among records. The
// name is listed in its place, answers `in`, is copied by a spread and taken
// back by a store or a `delete`, and every other property reads as declared.
const text = '{"workspaces":{"":{"name":"fl","dependencies":{"a":"1"},"devDependencies":{"b":"2"}}}}';
type Doc = { workspaces?: Record<string, Record<string, Record<string, string>>> };

const doc = JSON.parse(text) as Doc;
const top = doc.workspaces?.[""] ?? {};
console.log(JSON.stringify(top["dependencies"]), top["optionalDependencies"]);
console.log(Object.keys(top), "name" in top, Object.hasOwn(top, "name"));
for (const key in top) console.log("key", key);
const copy = { ...top };
console.log(Object.keys(copy));
copy["name"] = { x: "y" };
console.log(copy["name"]!["x"], Object.keys(copy), Object.values(copy).length);
delete top["name"];
console.log(Object.keys(top), Object.values(top).length);

// The same through an `unknown` read at the type, and through a guard.
const u: unknown = JSON.parse(text);
const viaCast = u as Doc;
console.log(Object.keys(viaCast.workspaces![""]!), "name" in viaCast.workspaces![""]!);
function isDoc(v: unknown): v is Doc {
  return typeof v === "object" && v !== null;
}
if (isDoc(u)) console.log(u.workspaces![""]!["dependencies"]!["a"]);
