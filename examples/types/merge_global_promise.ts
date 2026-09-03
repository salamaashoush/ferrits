// The same member without the coroutine: an ordinary body that answers a
// promise it built. This is what a program writes today where
// `merge_global_async.ts` is refused.
declare global {
  interface Array<T> {
    firstAsync(): Promise<T | undefined>;
  }
}

Array.prototype.firstAsync = function () {
  return Promise.resolve(this[0]);
};

console.log(await [1, 2].firstAsync());
console.log(await ["a"].firstAsync());

export {};
