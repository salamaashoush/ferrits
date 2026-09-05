// A member with type parameters of its own. Two sets meet here and they come
// from two places: the interface's are the receiver's and the member's are the
// call's, so `mapTo<U>` is one instantiation per element type and per `U`,
// exactly as a generic method on a class is.
declare global {
  interface Array<T> {
    mapTo<U>(f: (x: T) => U): U[];
    pairWith<U>(u: U): string;
  }
}

Array.prototype.mapTo = function (f) {
  return this.map(f);
};

Array.prototype.pairWith = function (u) {
  return String(this[0]) + "/" + String(u);
};

console.log([1, 2, 3].mapTo((x) => x * 2).join(","));
console.log([1, 2].mapTo((x) => "n" + x).join("|"));
console.log(["a"].pairWith(7), [1].pairWith("z"));

export {};
