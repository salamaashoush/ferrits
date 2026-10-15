// An `object` read at a record of layouts: the record it holds keeps cells,
// so each one is read into its entry rather than handed over as one. This is
// npm's package-lock.json as upm reads it.
interface NpmEntry {
  name?: string;
  version?: string;
  resolved?: string;
  dependencies?: Record<string, string>;
  bin?: unknown;
  os?: string[];
  link?: boolean;
  inBundle?: boolean;
}
const text = '{"lockfileVersion":3,"packages":{"":{"name":"fl","dependencies":{"a":"1"}},"node_modules/a":{"version":"1.0.0","resolved":"https://x/a.tgz","bin":{"a":"c.js"}}}}';
const doc = JSON.parse(text) as { lockfileVersion?: number; packages?: object };
const paths = new Map(Object.entries(doc.packages as Record<string, NpmEntry>));
const registry = (entry: NpmEntry | undefined): entry is NpmEntry & { version: string } =>
  !!entry?.version && !entry.link && (!entry.resolved || /^https?:/.test(entry.resolved));
for (const [path, entry] of paths) {
  console.log(path, entry.inBundle, registry(entry));
}

interface E2 { version?: string; inBundle?: boolean }
const a2 = JSON.parse('{"":{"name":"fl"},"x":{"version":"1"}}') as Record<string, E2>;
console.log(Object.entries(a2).length, a2["x"]!.version);
const o2: object = JSON.parse('{"":{"name":"fl"},"x":{"version":"1"}}') as object;
const b2 = o2 as Record<string, E2>;
console.log(b2["x"]!.version);
console.log(Object.entries(b2).length);
