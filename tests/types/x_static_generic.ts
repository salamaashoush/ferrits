class Util {
  static first<T>(xs: T[]): T | undefined { return xs[0]; }
}
console.log(Util.first([1, 2]) ?? 0, Util.first(["a"]) ?? "-");
