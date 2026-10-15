// A view handed over as an `object` and read at a layout naming a member
// the view does not: a document behind it has the member, and a class or a
// literal behind it answers it absent.
interface RootManifest { name?: string; version?: string }
function check(manifest: unknown): asserts manifest is RootManifest {
  if (typeof manifest !== "object" || manifest === null) throw new Error("no");
}
function parse(raw: string): RootManifest {
  const manifest: unknown = JSON.parse(raw);
  check(manifest);
  return manifest;
}
function readScripts(manifest: object): Record<string, string> {
  const { scripts } = manifest as { scripts?: unknown };
  if (scripts === undefined) return {};
  if (scripts === null || typeof scripts !== "object" || Array.isArray(scripts)) throw new Error("bad");
  return { ...(scripts as Record<string, string>) };
}
class Pkg { name = "c"; version = "1"; extra = 2 }
const all: RootManifest[] = [parse('{"name":"p","scripts":{"hi":"echo hi"}}'), new Pkg(), { name: "lit", version: "2" }];
for (const m of all) console.log(m.name, readScripts(m));
export {};
