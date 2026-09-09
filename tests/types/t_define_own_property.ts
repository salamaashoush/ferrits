// `Object.defineProperty(this, k, { value, enumerable: false })` in a
// constructor declares a field the way `this.k = value` would, and one that
// does not enumerate: `JSON.stringify`, a spread and `Object.keys` leave it
// out, the way node does, while a read finds it. `(this as any)[k]` reads
// through the cast to the member `this` has, which is how `Data.Error`
// hides the arguments it was built from. `Error`'s own `message` and `cause`
// never enumerated in node either, so a spread of one copies nothing.
const plainArgs = Symbol.for("acme/Data/plainArgs")
class Base extends Error {
  readonly tag = "Base"
  constructor(args: Record<string, unknown> | undefined) {
    super(args?.message as string | undefined)
    if (args) {
      Object.defineProperty(this, plainArgs, { value: args, enumerable: false })
    }
  }
  toJSON() {
    return { ...(this as any)[plainArgs], ...this }
  }
  args(): Record<string, unknown> | undefined {
    return (this as any)[plainArgs]
  }
}
const e = new Base({ message: "boom", code: 7 })
console.log(JSON.stringify(e), JSON.stringify(e.toJSON()), e.message, e.args()?.code)
const bare = new Base(undefined)
console.log(JSON.stringify(bare.toJSON()), bare.args() === undefined)

class Point {
  readonly x: number
  readonly y: number
  constructor(x: number, y: number) {
    this.x = x
    this.y = y
    Object.defineProperty(this, "id", { value: "p", enumerable: false })
  }
}
interface Point { readonly id: string }
const p = new Point(1, 2)
const copy = { ...p, z: 3 }
console.log(JSON.stringify(p), JSON.stringify(copy), p.id, copy.x + copy.y + copy.z)
console.log(JSON.stringify(new Error("x")), JSON.stringify({ ...new Error("y") }))
