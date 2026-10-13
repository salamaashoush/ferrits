// What a `then` handler may answer, and a promise of nothing much.
//
// A handler that answers a value on one path and a promise of one on another
// settles the chained promise with the first and has it adopt the second, so
// the promise `then` makes is of the value either way. `Promise.all` over
// promises of nothing answers an array of nothing, which is a
// `Promise<unknown>` like any other and an `unknown` whose slots read as
// `undefined`.
async function vouched(wait: () => Promise<unknown>): Promise<string> {
  await wait();
  return "waited";
}
const fates = new Map<string, Promise<void>>();
fates.set("a", Promise.resolve());
console.log(await vouched(() => Promise.all(fates.values())));
interface Index { files: string[] }
const pending = new Map<string, Promise<Index>>();
async function build(n: number): Promise<Index> { return { files: ["f" + n] }; }
async function get(key: string, ok: boolean): Promise<Index> {
  const shared = pending.get(key);
  const again = () => build(2);
  const run = shared ? shared.then((index) => (ok ? index : again()), again) : again();
  return run;
}
pending.set("k", build(1));
console.log((await get("k", true)).files[0], (await get("k", false)).files[0], (await get("z", true)).files[0]);
const us: undefined[] = [undefined, undefined];
const u: unknown = us;
console.log(Array.isArray(u), JSON.stringify(u), u);
const vs: void[] = await Promise.all([nothing(), nothing()]);
const w: unknown = vs;
console.log(Array.isArray(w), w);
const all: Promise<unknown> = Promise.all([nothing()]);
console.log(await all);
async function nothing(): Promise<void> {}
export {};
