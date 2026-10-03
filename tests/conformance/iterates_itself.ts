// A generator is its own iterator: its `[Symbol.iterator]()` and an async
// generator's `[Symbol.asyncIterator]()` answer the generator itself, which is
// how a function taking an iterable steps what it was handed by hand.
async function* chunks(): AsyncGenerator<Uint8Array> {
  yield new Uint8Array([1, 2]);
  yield new Uint8Array([3]);
}
function* words(): Generator<string> {
  yield "a";
  yield "b";
}
async function total(source: AsyncIterable<Uint8Array>): Promise<number> {
  const iterator = source[Symbol.asyncIterator]();
  let n = 0;
  for (let step = await iterator.next(); !step.done; step = await iterator.next()) n += step.value.length;
  return n;
}
function first(source: Iterable<string>): string | undefined {
  const iterator = source[Symbol.iterator]();
  const step = iterator.next();
  return step.done ? undefined : step.value;
}
const g = words();
console.log(g[Symbol.iterator]() === g, first(words()));
const keys = new Map([["k", 1]]).keys();
console.log(keys[Symbol.iterator]().next().value);
total(chunks()).then((n) => console.log("bytes", n));
