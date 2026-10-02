// What `then` and `catch` settle with is tsc's `Promise<T | R>`: a handler
// answering `undefined` makes the value optional, one that only throws adds
// nothing, and one answering an empty array answers the array it stands in
// for.
import { readdir } from "node:fs/promises";

async function count(dir: string) {
  const found = await readdir(dir, { withFileTypes: true }).catch(() => undefined);
  return found ? found.length >= 0 : "missing";
}

function memo<T>(cache: Map<string, Promise<T>>, key: string, load: () => Promise<T>): Promise<T> {
  let hit = cache.get(key);
  if (!hit) {
    hit = load().catch((error: unknown) => {
      cache.delete(key);
      throw error;
    });
    cache.set(key, hit);
  }
  return hit;
}

const cache = new Map<string, Promise<number>>();
console.log(await count("."), await count("./no-such-directory-here"));
console.log(await memo(cache, "k", async () => 5), cache.size);
try {
  await memo(cache, "bad", async () => {
    throw new Error("load failed");
  });
} catch (e) {
  console.log((e as Error).message, cache.size);
}
const names = await readdir("./no-such-directory-here").catch(() => []);
console.log(names.length);
