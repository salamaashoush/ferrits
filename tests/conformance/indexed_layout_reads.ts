// A layout that also takes any other key, and pairs nothing says the type of.
//
// `Record<string, unknown> & { pnpm?: P }` reads `pnpm` as the layout
// declares it and any other name as one of the record's, which a manifest
// read out of a document keeps beside what its type names.
// `Object.fromEntries` over pairs written as arrays of two different types
// is `any` to `tsc`, so its answer goes where an `any` does.
interface RootManifest { name?: string; dependencies?: Record<string, string>; pnpm?: { overrides?: Record<string, string> } }
function unapplied(manifest: RootManifest): string[] {
  const m = manifest as Record<string, unknown> & { pnpm?: Record<string, unknown> };
  const set = (value: unknown) => value !== null && typeof value === "object" && Object.keys(value).length > 0;
  return [
    ...(set(m.patchedDependencies) ? ["patchedDependencies"] : []),
    ...["packageExtensions", "patchedDependencies"].filter((key) => set(m.pnpm?.[key])),
  ];
}
const read = JSON.parse('{"name":"x","patchedDependencies":{"p":"1"},"pnpm":{"packageExtensions":{"q":{}},"overrides":{"a":"b"}}}') as RootManifest;
console.log(unapplied(read).join(","), unapplied({ name: "plain" }).length, unapplied(JSON.parse("{}") as RootManifest).length);
const GROUPS = ["dependencies", "devDependencies"] as const;
interface Specs { name?: string; dependencies?: Record<string, string>; devDependencies?: Record<string, string> }
function isRecord(v: unknown): v is Record<string, string> { return typeof v === "object" && v !== null; }
function edges(m: Specs): string[] {
  const out: string[] = [];
  for (const g of GROUPS) {
    const group = m[g];
    if (group) for (const [n, r] of Object.entries(group)) out.push(g + ":" + n + "@" + r);
  }
  return out;
}
function linked(specs: Record<string, unknown>): string {
  const groups = GROUPS.map((group) => (isRecord(specs[group]) ? specs[group] : undefined));
  return edges(Object.fromEntries(GROUPS.map((g, i) => [g, groups[i]]))).join(",");
}
console.log(linked({ dependencies: { a: "^1" }, devDependencies: 4 }), "|" + linked({}));
export {};
