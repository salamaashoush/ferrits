// A promise settles with what a promise it is handed settles with, so
// `Promise<Promise<T> | U>` holds `T | U`.
type Settles<R> = Promise<R | undefined>;
async function answer(n: number): Settles<Promise<string>> {
  if (n > 0) return "salama";
  return undefined;
}
const got = await answer(1);
console.log(got?.toUpperCase(), await answer(0));
export {};
