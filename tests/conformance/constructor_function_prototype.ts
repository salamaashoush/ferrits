// A constructor function with its prototype set, the way Effect's
// `internal/result.ts` writes `SuccessImpl`: `new` makes an object whose
// fields are what the function writes onto `this`, and the rest is read
// through the prototype. A field written under a condition is absent until
// written.

interface Result { readonly _tag: string; readonly success: number; show(): string }
const SuccessProto = { _tag: "Success", show(this: Result) { return `Success(${this.success})` } }
const SuccessImpl = function (this: any, success: number) {
  this.success = success
} as unknown as { new (success: number): Result; prototype: any }
SuccessImpl.prototype = SuccessProto
const succeed = (n: number): Result => new SuccessImpl(n)
const r = succeed(5)
console.log(r.show(), r._tag, r, JSON.stringify(r))
interface Pair { readonly a: number; readonly b?: string; sum(): number }
const PairProto = { sum(this: Pair) { return this.a + (this.b?.length ?? 0) } }
const PairImpl = function (this: any, a: number, b?: string) {
  this.a = a
  if (b !== undefined) this.b = b
} as unknown as { new (a: number, b?: string): Pair; prototype: any }
PairImpl.prototype = PairProto
const ps: Pair[] = [new PairImpl(1), new PairImpl(2, "xyz")]
for (const p of ps) console.log(p.sum(), Object.keys(p), p)
