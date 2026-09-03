// tsllvm-refuses: is not built as a coroutine yet
//
// An `async` body is a coroutine, and a coroutine's arguments travel in a
// frame that a spawner packs. The two spawners that exist are written for a
// free function and for a class method, and an extension's receiver is
// neither. A body that answers a promise it builds itself is what works, and
// `merge_global_promise.ts` is that.
declare global {
  interface Array<T> {
    firstAsync(): Promise<T | undefined>;
  }
}

Array.prototype.firstAsync = async function () {
  return this[0];
};

console.log(await [1, 2].firstAsync());

export {};
