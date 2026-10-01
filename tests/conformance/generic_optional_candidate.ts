// A type parameter read inside a type argument keeps the absence it holds:
// a cache of `Promise<View | undefined>` beside a loader of `Promise<View>`
// is `T = View | undefined`, as tsc infers it.

interface View { version(v: string): string }
function memo<T>(cache: Map<string, Promise<T>>, key: string, load: () => Promise<T>): Promise<T> {
  let hit = cache.get(key);
  if (!hit) {
    hit = load();
    cache.set(key, hit);
  }
  return hit;
}
const peeks = new Map<string, Promise<View | undefined>>();
async function peek(name: string): Promise<View | undefined> {
  return name === "none" ? undefined : { version: (v) => `${name}@${v}` };
}
async function main() {
  const a = (await memo(peeks, "x", () => peek("x")))?.version("1");
  const b = (await memo(peeks, "none", () => peek("none")))?.version("1");
  console.log(a, b, peeks.size);
  const p: Promise<View | undefined> = peek("y");
  const q: Promise<View | undefined> = Promise.resolve({ version: () => "z" } as View);
  console.log((await p)?.version("2"), (await q)?.version("3"));
}
main();
