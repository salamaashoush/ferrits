// A document's member read at a union of an array and a layout through a
// view: each shape is read into the one member it can be, its slots
// narrowed on the way.
interface RootManifest { name?: string; version?: string; workspaces?: string[] | { packages?: string[] } }
function declaredWorkspaces(manifest: RootManifest): string[] | undefined {
  const ws = manifest.workspaces;
  return Array.isArray(ws) ? ws : ws?.packages;
}
function check(manifest: unknown): asserts manifest is RootManifest {
  if (typeof manifest !== "object" || manifest === null) throw new Error("no");
}
function parse(raw: string): RootManifest {
  const manifest: unknown = JSON.parse(raw);
  check(manifest);
  return manifest;
}
class Pkg implements RootManifest { name = "cls"; version = "1"; workspaces = ["c/*"]; }
const all: RootManifest[] = [
  { name: "lit", workspaces: { packages: ["x"] } },
  new Pkg(),
  parse('{"name":"a","workspaces":["packages/*"]}'),
  parse('{"name":"b","workspaces":{"packages":["p/*"]}}'),
  parse('{"name":"c"}'),
];
console.log(all.map((m) => declaredWorkspaces(m)));
export {};
