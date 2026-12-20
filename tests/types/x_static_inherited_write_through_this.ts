// ferrits-refuses: a static written through a class that inherits it is not built
// The same store through `this`: `Sub.bump()` runs with `Sub` as `this`, so
// `this.count += 1` reads the base's and writes `Sub`'s own, and node prints
// `1 0 1`. Refused where a class below inherits the static, since the store
// would land in the base's.
export {};
class Base {
  static count = 0;
  static bump(): number {
    this.count += 1;
    return this.count;
  }
}
class Sub extends Base {}
console.log(Sub.bump(), Base.count, Sub.count);
