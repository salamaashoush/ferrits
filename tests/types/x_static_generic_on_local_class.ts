// ferrits-refuses: is a static method with type parameters of its own on a class written in a function
// A generic static is one body per set of type arguments, compiled as a
// function of its own with no receiver. A class written in a function keeps
// its captures and statics on the constructor each evaluation makes, which
// such a body has no way to reach, so the call is refused by name.
export {};
function make(tag: string) {
  return class {
    static wrap<T>(value: T): { tag: string; value: T } {
      return { tag, value };
    }
  };
}
const Made = make("m");
console.log(Made.wrap(1).tag);
