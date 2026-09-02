// tsllvm-refuses: a `this` parameter needs a receiver
// A `this` parameter says what the receiver will be. A function held in a
// field is a closure here, and a closure carries its captures rather than the
// object it was read from, which is the same reason `c.m` is not a value. A
// method on a class has a receiver and is what this is written as instead.
function describe(this: { n: number }): string { return `n=${this.n}`; }
const o = { n: 5, describe };
console.log(o.describe());
