// tsllvm-refuses: a program cannot add `last` to `Array.prototype`
//
// The shape `NEXT-EXTEND.md`'s item 2 decides: a `declare global` giving the
// signature and a prototype write giving the body. node and bun both run this
// one, so the refusal is the gap rather than a divergence, and the line that
// would build it goes in `src/api/array.rs` until the mechanism exists.
declare global {
  interface Array<T> {
    last(): T | undefined;
  }
}

Array.prototype.last = function () {
  return this[this.length - 1];
};

console.log([1, 2, 3].last());

export {};
