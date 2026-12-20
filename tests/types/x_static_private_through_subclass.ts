// ferrits-refuses: is private to `Base`, and this value may be `Sub`
// A private static belongs to the class that declares it and to no class
// below: `Sub.read()` runs with `Sub` as `this`, and node throws a
// `TypeError` at `this.#n`. Answering the base's would be a value node
// never gives, so a `this` that may be a class below is refused.
export {};
class Base {
  static #n = 1;
  static read(): number {
    return this.#n;
  }
}
class Sub extends Base {}
try {
  console.log(Sub.read());
} catch (e) {
  console.log(e instanceof TypeError);
}
