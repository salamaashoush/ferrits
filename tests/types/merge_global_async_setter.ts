// ferrits-refuses: setter cannot be a coroutine
// The write half of the one above, and the half that stays refused. A getter's
// body may be a coroutine because reading the property is the call that makes
// the promise and `await x.p` waits for it. An assignment is a statement:
// `x.p = v` answers nothing, so a promise the setter made would have nowhere
// to go and nothing could wait for it.
declare global {
  interface Array<T> {
    tail: T | undefined;
  }
}

Object.defineProperty(Array.prototype, "tail", {
  get: function <T>(this: T[]): T | undefined {
    return this[this.length - 1];
  },
  set: async function <T>(this: T[], v: T | undefined): Promise<void> {
    await new Promise((r) => setTimeout(r, 1));
    if (v !== undefined) this.push(v);
  },
});

const xs = [1];
xs.tail = 2;
console.log(xs.tail);
export {};
