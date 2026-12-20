// ferrits-refuses: is a computed property with no setter
//
// A getter and no setter beside it. node answers by doing nothing at all in
// sloppy mode and throwing in strict, and a module is strict, so refusing the
// write is the program node throws on.
declare global {
  interface Array<T> {
    count: number;
  }
}

Object.defineProperty(Array.prototype, "count", {
  get() {
    return this.length;
  },
});

const a = [1, 2];
a.count = 3;
console.log(a.count);

export {};
