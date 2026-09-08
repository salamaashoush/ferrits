// `globalThis.Error` names node's `Error` from a module that binds the name
// to something of its own: Effect's `internal/core.ts` exports a `const
// Error` factory and writes `class YieldableError extends globalThis.Error`
// beside it. The synthesised class answers under the one namespace that is
// not a file, as a base and as a value.
class Yieldable extends globalThis.Error {
  readonly _tag = "Yieldable"
}
const Error = (reason: string): Yieldable => new Yieldable(reason, { cause: reason.length })
const y = Error("boom")
const Native = globalThis.Error
const n = new Native("native")
console.log(y.message, y._tag, y instanceof globalThis.Error, n.message, y.cause)

export {}
