// A record of `unknown`s that may be absent, asserted to a layout that
// may be: present, it is read into the layout, and its members are the
// document's, read through a function over the layout and across awaits.
interface Dist { integrity?: string; tarball: string }
interface Manifest { name: string; version: string; dist: Dist; deprecated?: string }
interface Resolved { name: string; integrity: string; tarball: string }
function parseSlice(text: string): Record<string, unknown> | undefined {
  const value: unknown = JSON.parse(text);
  return value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined;
}
const literal: Manifest = { name: "lit", version: "1", dist: { tarball: "t", integrity: "sha-lit" } };
function resolve(m: Manifest): Resolved {
  return { name: m.name, integrity: m.dist.integrity ?? "none", tarball: m.dist.tarball };
}
const out: Resolved[] = [];
for (let i = 0; i < 50; i++) {
  const m = parseSlice(`{"name":"p${i}","version":"1.0.${i}","dist":{"tarball":"https://r/p${i}.tgz","integrity":"sha512-${"x".repeat(i)}"}}`) as Manifest | undefined;
  if (m) out.push(resolve(m));
  if (i % 7 === 0) out.push(resolve(literal));
}
async function add(r: Resolved): Promise<string> {
  const again = () => Promise.resolve(`${r.tarball}:${r.integrity}`);
  const hit = again().catch((error: unknown) => {
    out.length = 0;
    throw error;
  });
  const index = await hit;
  return index + r.integrity.length;
}
const done = await Promise.all(out.map((r) => add(r)));
console.log(done.length, done[3], done[done.length - 1]);
export {};
