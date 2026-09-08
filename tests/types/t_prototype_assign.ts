// `Object.assign(C.prototype, proto)` after declaring `C`: each property of
// the source becomes a slot of the class, held once the way a static is,
// read by an instance that has no member of the name, and a closure in one
// takes the instance as its receiver. `delete (proto as any).toString`
// before the assign leaves that one out, so `Error`'s own answers. This is
// how Effect's `internal/core.ts` builds `YieldableError`.
interface Primitive {
  readonly op: string
  describe(): string
  toJSON(): unknown
  toString(): string
}
interface YieldableError extends Error, Primitive {}
const makeProto = (op: string): Primitive => ({
  op,
  describe(this: Primitive) { return `${this.op}!` },
  toJSON(this: Primitive) { return { op: this.op } },
  toString(this: Primitive) { return `proto:${this.op}` },
})
const Yieldable: new (message?: string) => YieldableError = (function () {
  class Yieldable extends globalThis.Error {}
  const proto = makeProto("YieldableError")
  delete (proto as any).toString
  Object.assign(Yieldable.prototype, proto)
  return Yieldable as any
})()
const e = new Yieldable("boom")
console.log(e.message, e.op, e.describe(), JSON.stringify(e.toJSON()), e.toString())

interface Prim { readonly op: string; describe(): string }
class Plain {
  readonly message: string
  constructor(message: string) { this.message = message }
}
// The declaration merge that tells `tsc` what the assign put there.
interface Plain extends Prim {}
const plainProto = { op: "P", describe(this: Prim) { return `${this.op}!` } }
Object.assign(Plain.prototype, plainProto)
const p = new Plain("boom")
const asPrim: Prim = p
console.log(p.message, p.op, p.describe(), asPrim.describe())
