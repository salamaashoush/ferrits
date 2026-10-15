// A destructured parameter with a default: the default stands in for an
// absent argument before the pattern takes it apart, and an optional member
// the default leaves out is still `undefined`, tested by `?.` and `typeof`.
interface Parent { path: string }
interface Overrides {
  overrides: Record<string, string>;
  values?: (top: Parent | undefined, name: string) => string[] | undefined;
}
interface Opts { values?: (name: string) => string[] | undefined; n?: number }
function fit(names: string[], overridden: (name: string) => string[] = () => []): string[] {
  return names.flatMap((n) => ["r", ...overridden(n)].map((x) => `${n}:${x}`));
}
function same(names: string[], { overrides, values }: Overrides = { overrides: {} }): string[] {
  const over = (top?: Parent) => (name: string) => values?.(top, name) ?? [];
  return [...Object.keys(overrides), ...fit(names, over()), ...fit(names, over({ path: "w" }))];
}
function c({ values }: Opts = {}): string {
  return `${values === undefined} ${typeof values} ${values?.("x") ?? "none"}`;
}
function e({ n }: Opts = {}): string {
  return String(n?.toFixed(1));
}
function f(x: Opts = {}): string {
  return String(x.values?.("y"));
}
console.log(same(["a", "b"]));
console.log(same(["a"], { overrides: { x: "1" }, values: (top, name) => (name === "a" ? [top?.path ?? "root"] : undefined) }));
console.log(c(), c({ values: (n) => [n] }), e(), e({ n: 2 }), f());
export {};
