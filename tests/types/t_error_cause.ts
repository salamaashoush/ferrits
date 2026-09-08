// `new Error(message?, options?)`: the message is optional and the empty
// string when left off, and `options.cause` is kept as the error's own,
// which is node's own `Error` since 16.9 and what `ErrorOptions` names. A
// subclass passes both through `super`, and one that declares no
// constructor forwards them.
const inner = new RangeError("deep")
const e = new Error("boom", { cause: inner })
const plain = new Error()
const opts: ErrorOptions = { cause: 42 }
const numbered = new Error("n", opts)
class Mine extends Error {
  constructor(message: string, options?: ErrorOptions) {
    super(message, options)
    this.name = "Mine"
  }
}
const m = new Mine("mine", { cause: "why" })
class Forward extends RangeError {}
const f = new Forward("fwd")
console.log(e.message, e.cause instanceof RangeError, (e.cause as Error).message)
console.log(JSON.stringify(plain.message), plain.cause === undefined, numbered.cause)
console.log(m.name, m.message, m.cause, f.name, f.message, f.cause)
try { throw new TypeError("bad", { cause: e }) } catch (err) { console.log((err as Error).name, ((err as Error).cause as Error).message) }
