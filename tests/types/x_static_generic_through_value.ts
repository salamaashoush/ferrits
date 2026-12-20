// ferrits-refuses: a generic static through a class value is not built there
// A static with type parameters of its own is one body per set of type
// arguments, picked while compiling. Through a value that may be a class
// below declaring the static again, which body runs is known only where the
// program runs: node prints `box crate`, and picking the base's would print
// `box box`, so the call is refused.
export {};
class Box {
  static wrap<T>(value: T): { tag: string; value: T } {
    return { tag: "box", value };
  }
}
class Crate extends Box {
  static wrap<T>(value: T): { tag: string; value: T } {
    return { tag: "crate", value };
  }
}
function through(c: typeof Box): string {
  return c.wrap(1).tag;
}
console.log(through(Box), through(Crate));
