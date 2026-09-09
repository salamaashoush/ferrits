// A `const` bound to `Symbol.for("s")` or `Symbol()` is a `unique symbol`:
// one symbol, known by name. As a key it names a slot, the way a string
// literal or a `declare const` unique symbol already did, so a class, an
// interface and an object literal may all write `[k]` and a call may read
// `o[k]()`. As a value it is a symbol like any other: `typeof` answers
// `"symbol"`, the registry answers its key, and `x === k` narrows a sum
// holding it beside an element, which is how a sentinel is told apart.
export const inspect = Symbol.for("acme.inspect.custom")
export const Empty: unique symbol = Symbol.for("acme/List/Empty")
export type Empty = typeof Empty
const notFound = Symbol("notFound")

interface Custom {
  [inspect](): string
  readonly label: string
}
class Point implements Custom {
  readonly x: number
  readonly y: number
  constructor(x: number, y: number) { this.x = x; this.y = y }
  get label() { return "point" }
  [inspect]() { return `Point(${this.x}, ${this.y})` }
}
const literal: Custom = {
  label: "literal",
  [inspect]() { return `Literal(${this.label})` },
}
function show(c: Custom): string { return c[inspect]() }
console.log(show(new Point(1, 2)), show(literal), new Point(3, 4)[inspect]())

function take(xs: number[]): number | Empty {
  return xs.length === 0 ? Empty : xs[0]!
}
function describe(xs: number[]): string {
  const item = take(xs)
  if (item === Empty) return "empty"
  return `first ${item * 2}`
}
console.log(describe([]), describe([21]))

function find(xs: string[], want: string): string | typeof notFound {
  for (const x of xs) if (x === want) return x
  return notFound
}
const found = find(["a", "b"], "b")
console.log(found === notFound ? "none" : found.toUpperCase(), find([], "z") === notFound)

console.log(typeof Empty, typeof inspect, Symbol.keyFor(Empty), Empty === Symbol.for("acme/List/Empty"))
console.log(Empty.toString(), inspect.description)
