// ferrits-refuses: a static written through a class that inherits it is not built
// A store through a class that inherits a static makes it that class's own
// property in JavaScript and leaves the base's as it was: node prints `1 5`.
// A class here has the slots it declares, so the store would land in the
// base's and print `5 5`, which is refused rather than answered.
class Base {
  static n = 1;
}
class Sub extends Base {}
Sub.n = 5;
console.log(Base.n, Sub.n);
