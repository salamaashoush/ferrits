// A `this` parameter naming a real receiver: the function's entry takes the
// object it is called on, so a function held in a field reads the object the
// field was read from. `tests/conformance/function_with_receiver.ts` has the
// rest of it.
function describe(this: { n: number }): string { return `n=${this.n}`; }
const o = { n: 5, describe };
console.log(o.describe());
