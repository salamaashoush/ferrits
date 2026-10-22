// A static field holding a function is called through the value it holds,
// and is that function: node's `EventEmitter.once === once`.
function bump(n: number): number {
  return n + 1;
}
class Tools {
  static bump = bump;
  static readonly twice: (n: number) => number = (n) => n * 2;
}
class Typed<T> {
  static bump = bump;
  held: T[] = [];
}
console.log(Tools.bump(1), Tools.twice(4), Tools.bump === bump, Typed.bump(10), Typed.bump === bump);
