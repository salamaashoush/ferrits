import { FOREIGN, type ForeignFile } from "./lock.ts";
const GROUPS = ["dependencies", "devDependencies"] as const;
type Group = (typeof GROUPS)[number];
const MANAGERS: Record<ForeignFile, string> = {
  "package-lock.json": "npm",
  "pnpm-lock.yaml": "pnpm",
  "bun.lock": "bun",
};
function run(file: ForeignFile): string {
  return MANAGERS[file];
}
const m: Partial<Record<Group, Record<string, string>>> = { dependencies: { a: "1" } };
function drop(group: Group, name: string): boolean {
  const map = m[group];
  if (!map || !Object.hasOwn(map, name)) return false;
  delete map[name];
  return true;
}
console.log(run(FOREIGN[2]), drop("dependencies", "a"), drop("devDependencies", "a"), JSON.stringify(m));
