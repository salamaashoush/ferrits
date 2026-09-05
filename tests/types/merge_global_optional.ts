// A computed property that may answer nothing.
//
// `p?: T` on a stored property is a presence bit in a layout, which is why
// this was refused: there is no slot here for a bit to be about. A computed
// property is a call, so the question never reaches a layout and `?` means
// what `tsc` means by it everywhere, `T | undefined`, which is what the getter
// answers and what narrowing then takes apart.
declare global {
  interface Array<T> {
    last?: T;
  }
}

Object.defineProperty(Array.prototype, "last", {
  get: function <T>(this: T[]): T | undefined {
    return this.length === 0 ? undefined : this[this.length - 1];
  },
});

const xs = [1, 2, 3];
const empty: number[] = [];
console.log(xs.last, empty.last);
const l = xs.last;
console.log(l === undefined ? "none" : l + 1);
export {};
