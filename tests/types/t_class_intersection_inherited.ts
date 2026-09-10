class Base {
  readonly message: string = "failure";
}

class Derived extends Base {
  readonly code: number = 42;
}

type Both = Derived & Base;
type Reversed = Base & Derived;
const result: Both = new Derived();
const reversed: Reversed = result;
console.log(result.message, result.code, result instanceof Derived);
console.log(reversed.message, reversed.code, reversed instanceof Base);
