// tsllvm-refuses: a `this` parameter needs a receiver
// A `this` parameter naming a real receiver. A function held in a field is a
// closure here, and a closure carries its captures rather than the object it
// was read from, which is the same reason `c.m` is not a value. `this: void`
// says the opposite and is accepted; a method on a class has a receiver.
function describe(this: { n: number }): string { return `n=${this.n}`; }
const o = { n: 5, describe };
console.log(o.describe());
