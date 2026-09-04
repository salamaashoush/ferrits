// A getter whose body is a coroutine.
//
// This was refused as "a property read is not a call a program can await",
// which had the argument backwards: reading the property *is* the call that
// makes the promise, and `await x.p` is how a program waits for it. The
// declaration says `Promise<T>` and the body answers a `T`, exactly as an
// `async` method does, and `accessor_result` is what the checker and the
// builder both read the difference through.
//
// A setter's body still cannot be one: `x.p = v` is a statement, so there is
// nowhere for the promise to go.
declare global {
  interface Array<T> {
    slowFirst: Promise<T | undefined>;
  }
}

Object.defineProperty(Array.prototype, "slowFirst", {
  get: async function <T>(this: T[]): Promise<T | undefined> {
    await new Promise((r) => setTimeout(r, 1));
    return this[0];
  },
});

console.log(await [7, 8].slowFirst);
export {};
