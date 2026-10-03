// The promise combinators take any iterable: a table's values, a set and a
// generator are each read as the array a spread of them builds.
const delay = (v: number, ms: number): Promise<number> => new Promise((done) => setTimeout(() => done(v), ms));
const fates = new Map<string, Promise<number>>([
  ["a", delay(1, 20)],
  ["b", delay(2, 5)],
]);
const putting = new Set<Promise<number>>([delay(3, 10), delay(4, 1)]);
function* pending(): Generator<Promise<number>> {
  yield delay(5, 3);
  yield Promise.reject(new Error("no"));
}
async function main(): Promise<void> {
  console.log(await Promise.all(fates.values()));
  console.log(await Promise.all(putting));
  console.log(await Promise.race(fates.values()));
  console.log(await Promise.any(putting));
  const settled = await Promise.allSettled(pending());
  console.log(settled.map((s) => s.status).join(","));
  while (putting.size > 0) {
    await Promise.all(putting);
    putting.clear();
  }
  console.log("flushed", putting.size);
}
main();
