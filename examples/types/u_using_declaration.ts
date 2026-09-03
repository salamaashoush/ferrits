// `using`, which is Explicit Resource Management and the one language feature
// among ES2027's eleven proposals.
//
// The declaration disposes at the end of the scope that holds it, in reverse
// declaration order, on the way out by falling off the end and on the way out
// by `return` alike. `null` and `undefined` are the two values it takes
// without a `[Symbol.dispose]` to call, and they dispose nothing.
//
// It used to parse as an ordinary binding and compile as one, so the
// declaration succeeded, the body ran, and the disposal never happened: a
// program that closed a handle at scope exit leaked it and was told nothing.
// That is the failure mode the contract exists to stop, which is why it was
// refused by name until this was built.

class Handle {
  name: string;

  constructor(name: string) {
    this.name = name;
  }

  [Symbol.dispose](): void {
    console.log("closed", this.name);
  }
}

function work(): void {
  using first = new Handle("first");
  using second = new Handle("second");
  console.log("body", first.name, second.name);
}

function early(): string {
  using held = new Handle("held");
  return held.name;
}

function absent(): void {
  using nothing = null;
  console.log("nothing", nothing);
}

work();
console.log("returned", early());
absent();
