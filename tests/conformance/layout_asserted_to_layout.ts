// `doc as Manifest`, an object of one layout asserted to another it does not
// go into. node's assertion changes nothing, so it is the same object: a
// member only the asserted type names is one the document may have held, a
// write through either name reaches the other, and a copy has everything.

interface Root {
  name?: string;
  version?: string;
  dependencies?: Record<string, string>;
  bin?: unknown;
}
interface Dist { tarball: string; integrity?: string }
interface Manifest {
  name: string;
  version: string;
  dependencies?: Record<string, string>;
  bin?: unknown;
  os?: string[];
  cpu?: string[];
  libc?: string[];
  dist: Dist;
}

function parse(raw: string): Root {
  const manifest: unknown = JSON.parse(raw);
  if (manifest === null || typeof manifest !== "object") throw new Error("not an object");
  return manifest as Root;
}

const text = '{"name":"a","scripts":{"build":"tsc"},"version":"1.0.0","os":["linux"],"cpu":"x64","dependencies":{"b":"^1"}}';
const root = parse(text);
const m = root as Manifest;

// A member read into an `unknown` is what the object holds, whatever the
// asserted type says of it, which is what lets a program ask.
for (const field of ["os", "cpu", "libc"] as const) {
  const list: unknown = m[field];
  if (typeof list === "string") m[field] = [list];
  else if (list !== undefined && !(Array.isArray(list) && list.every((x) => typeof x === "string"))) {
    throw new Error(`${field} is not a list of names`);
  }
}
console.log(m.os, m.cpu, m.libc, m.name, m.version);

// One object under two names.
m.name = "renamed";
m.libc = ["glibc"];
console.log(root.name, JSON.stringify(root));
console.log(Object.keys(m), "os" in m, "dist" in m, m.dependencies === root.dependencies);

// A copy of it at the asserted type, with what the literal adds.
const out: Manifest = { ...m, version: "2.0.0", dist: { tarball: "t" } };
console.log(JSON.stringify(out));
console.log(out.dist.tarball, out.os, out.dependencies === root.dependencies);

// A record of anything beside the members a program names.
function unapplied(manifest: Root): string[] {
  const bag = manifest as Record<string, unknown> & { pnpm?: Record<string, unknown> };
  const set = (value: unknown) => value !== null && typeof value === "object" && Object.keys(value).length > 0;
  return [
    ...["overrides", "resolutions", "patchedDependencies"].filter((key) => set(bag[key])),
    ...["overrides", "packageExtensions", "patchedDependencies"].filter((key) => set(bag.pnpm?.[key])).map((key) => `pnpm.${key}`),
  ];
}
console.log(unapplied(parse('{"name":"a","overrides":{"x":"1"},"resolutions":{},"pnpm":{"overrides":{"y":"2"},"packageExtensions":{}}}')));
console.log(unapplied(parse('{"name":"plain"}')), unapplied({ name: "written out" }));
