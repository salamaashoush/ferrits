const GROUPS = ["dependencies", "devDependencies", "optionalDependencies"] as const;
type Group = (typeof GROUPS)[number];
interface Dep {
  specifier?: string;
  version?: string;
}
function tops(importers: Record<string, Partial<Record<Group, Record<string, Dep>>>>) {
  const top: Partial<Record<Group, Record<string, string>>> = {};
  const versions: Record<string, string> = {};
  for (const group of GROUPS) {
    for (const [name, dep] of Object.entries(importers["."]?.[group] ?? {})) {
      (top[group] ??= {})[name] = String(dep.specifier ?? "");
      versions[name] = String(dep.version ?? "");
    }
  }
  return { top, versions };
}
const result = tops({
  ".": { dependencies: { a: { specifier: "^1", version: "1.2.0" } }, optionalDependencies: { o: { specifier: "2" } } },
});
console.log(JSON.stringify(result), Object.keys(result.top));
const counts: Partial<Record<Group, number>> = { devDependencies: 1 };
for (const group of GROUPS) counts[group] = (counts[group] ?? 0) + 1;
for (const group of GROUPS) counts[group] ||= 9;
console.log(counts);
// The same through a view: a value of another layout makes the type one.
type Tops = Partial<Record<Group, Record<string, string>>>;
function fill(top: Tops, group: Group, name: string): void {
  (top[group] ??= {})[name] = name.toUpperCase();
}
const other = { optionalDependencies: { x: "1" } as Record<string, string>, dependencies: {} as Record<string, string> };
const viewed: Tops = other;
for (const group of GROUPS) fill(viewed, group, `n-${group.length}`);
const plain: Tops = {};
fill(plain, "devDependencies", "d");
console.log(JSON.stringify(other), JSON.stringify(viewed), JSON.stringify(plain));
