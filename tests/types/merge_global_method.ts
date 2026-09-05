// A member a program adds to a builtin surface: the `declare global` gives it
// a signature, the write gives it a body, and the call is a direct call with
// the receiver as its first argument. There is no prototype object here for
// the write to have written to, so it emits nothing.
declare global {
  interface Array<T> {
    last(): T | undefined;
  }
}

Array.prototype.last = function () {
  return this[this.length - 1];
};

console.log([1, 2, 3].last());
console.log(["a", "b"].last());

export {};
