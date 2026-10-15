// A document narrowed to a layout by an `asserts` guard keeps the
// properties its type does not name, and a read of the object at another
// type that names one finds it there.
interface RootManifest { name?: string; version?: string; dependencies?: Record<string, string> }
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
const m = parse('{"name":"p","scripts":{"hi":"echo hi"}}');
console.log(JSON.stringify(m));
console.log(readScripts(m), readScripts({ name: "x" }));
export {};
