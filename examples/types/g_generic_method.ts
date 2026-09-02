// tsllvm-refuses: a method cannot take type parameters of its own
class Box<T> {
  constructor(private v: T) {}
  map<U>(f: (t: T) => U): Box<U> { return new Box(f(this.v)); }
  get(): T { return this.v; }
}
console.log(new Box(1).map(n => `${n}`).get());
