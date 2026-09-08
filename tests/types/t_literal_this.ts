// `this` in a method of an object literal is the object the method is called
// on, which is whatever the method was copied into: `{ ...proto }` is how a
// prototype is written here. So a method takes its receiver as a parameter
// ahead of its own, and reads it through a view rather than at offsets, one
// witness table per layout it is called on. A `function (this: T)` declares
// the view; a method written bare reads through the literal's own layout.
interface Primitive {
  readonly op: string
  readonly args: number
  describe(): string
}
const Proto = {
  op: "base",
  args: 0,
  describe(this: Primitive) { return `${this.op}(${this.args})` },
  toJSON(this: Primitive) { return { op: this.op, args: this.args } },
}
const succeed = { ...Proto, op: "Success", args: 42, value: "v" }
const fail = { ...Proto, op: "Failure", args: 7, reason: "why" }
const counter = {
  n: 0,
  step: 2,
  bump() { this.n += this.step; return this.n },
  tick() { this.n++; return this.n },
  label() { return `n=${this.n}` },
}
console.log(succeed.describe(), fail.describe(), JSON.stringify(succeed.toJSON()))
console.log(counter.bump(), counter.tick(), counter.n, counter.label())
const copy = { ...counter, n: 100 }
console.log(copy.bump(), copy.tick(), counter.n, copy.n, copy.label())

// A member declared as a method on a type takes its object as `this` too,
// and a literal written against the type reads `this` through that type.
interface Tally {
  count: number
  add(by: number): number
  reset(): void
}
const tally: Tally = {
  count: 1,
  add(by) { this.count += by; return this.count },
  reset() { this.count = 0 },
}
console.log(tally.add(4), tally.count)
tally.reset()
console.log(tally.count)
// A plain closure in a method slot, and a method where a plain closure is
// wanted, cross through an adapter each way; the second reads `this` as
// `undefined`, which is what node hands a method called off its object.
const plain: Tally = { count: 5, add: (by) => by * 2, reset: () => {} }
const pure = { seven() { return 7 } }
const grab: () => number = pure.seven
console.log(plain.add(3), grab())
