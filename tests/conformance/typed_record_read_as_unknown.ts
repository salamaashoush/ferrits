// A record of strings or numbers, and a layout holding one, put in an
// `unknown` and read back by key once narrowed to a record: each value
// answers as itself. An assertion under `?.` reads nothing off an absence.
const GROUPS = ["dependencies", "devDependencies", "optionalDependencies"] as const;
interface Specs {
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
  optionalDependencies?: Record<string, string>;
}
function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function walk(u: unknown): string {
  if (!isObject(u)) return "no";
  return Object.entries(u).map(([k, v]) => `${k}:${typeof v}`).join(",") + " " + typeof u["a"];
}
function strings(value: unknown, at: string): string[] {
  if (value === undefined) return [];
  if (!isObject(value)) throw new Error(`${at} must be an object`);
  return Object.entries(value).map(([key, item]) => {
    if (typeof item !== "string") throw new Error(`${at}["${key}"] must be a string`);
    return `${key}=${item}`;
  });
}
function undeclared(specs: unknown, dependencies: Record<string, string>): string[] {
  const seen: string[] = [];
  if (specs !== undefined) {
    if (!isObject(specs)) throw new Error("specs must be an object");
    for (const group of GROUPS) seen.push(...strings(specs[group], group));
  }
  const declared = new Set(GROUPS.flatMap((g) => Object.keys((specs as Specs)?.[g] ?? {})));
  return [...seen, ...Object.keys(dependencies).filter((n) => !declared.has(n))];
}
const text: Record<string, string> = { a: "x", b: "y" };
const counts: Record<string, number> = { a: 1 };
console.log(walk(text), walk(counts), text as unknown);
const deps = { a: "1", b: "2", c: "3" };
const specs: Specs = { dependencies: { a: "^1" }, devDependencies: { b: "^2" } };
console.log(undeclared(specs, deps), undeclared(undefined, deps));
const held: unknown = specs;
if (isObject(held)) console.log(held["dependencies"], held["missing"]);
export {};
