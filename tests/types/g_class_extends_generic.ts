class Holder<T> {
  v: T;
  constructor(v: T) { this.v = v; }
  get(): T { return this.v; }
}
class Texts extends Holder<string[]> {
  first(): string { return this.v[0] ?? ""; }
}
console.log(new Texts(["a", "b"]).first(), new Texts(["c"]).get().length);
