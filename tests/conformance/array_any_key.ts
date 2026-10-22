// An `any` key on an array is a property key: an index's canonical form names
// the element and a key naming nothing answers `undefined`. Hono's request
// reads its param stash with a key that is a number in one router and a
// string in another.
const stash: string[] = ["zero", "one", "two"];
function read(key: any): string | undefined {
  return stash[key as any];
}
console.log(read(1), read("2"), read("01"), read("x"), read(1.5), read(-0), read(9));
const keys: any[] = [0, 2, 3, -1, NaN, 4294967295, "-0", 1e21, true, undefined, null, [2], [1, 2]];
for (const k of keys) console.log(typeof k, String(k), read(k));
