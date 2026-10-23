// A subclass of a generic class with statics is the instantiation its
// heritage writes, not the one holding the statics: `extends Box<number>`
// keeps `v` a `number`, so `this.v * 2` is arithmetic.
class Box<T> {
  static made = 0;
  v: T;
  constructor(v: T) {
    Box.made++;
    this.v = v;
  }
}
class NumBox extends Box<number> {
  twice(): number {
    return this.v * 2;
  }
}
class StrBox extends Box<string> {
  shout(): string {
    return this.v.toUpperCase();
  }
}
console.log(new NumBox(21).twice(), new StrBox("hi").shout(), Box.made);
