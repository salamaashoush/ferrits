// A function read where a type of data members is wanted, out of an
// `unknown`: what it has under those names is its own `name` and `length`.
interface Named {
  name?: unknown;
  version?: unknown;
}
function text(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}
function describe(json: unknown): string {
  const m = json as Named;
  return `${text(m?.name)} ${text(m?.version)}`;
}
function greet(who: string): string {
  return `hi ${who}`;
}
const things: unknown[] = [JSON.parse('{"name":"pkg","version":"1.0.0"}'), greet, "str"];
for (const thing of things) {
  if (thing !== null && typeof thing === "object") console.log(describe(thing));
}
const fn: unknown = greet;
const viewed = fn as Named;
console.log(viewed.name, typeof viewed.version);
interface Callable {
  name: string;
  length: number;
}
const callable = fn as Callable;
console.log(callable.name, callable.length);
