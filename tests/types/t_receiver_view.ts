// A method reads `this` through its own view whichever object it is called
// on: the object arrives as it is, and the body finds the view's table from
// the layout number in the object's header, so a method written against
// `Success` and called through an `Effect`-typed slot reads the `Success`
// it was given. A discriminated union goes into a sum member by conversion.
interface Effect { readonly op: string; describe(): string }
interface Failure extends Effect { readonly _tag: "Failure"; readonly error: string }
interface Success extends Effect { readonly _tag: "Success"; readonly value: number }
type Exit = Failure | Success
type Step = symbol | Effect
function step(e: Exit): Step { return e }
function asEffect(e: Exit): Effect { return e }
function run(s: Step): string { return typeof s === "symbol" ? "sym" : s.describe() }
const ok: Success = { _tag: "Success", op: "ok", value: 1, describe() { return `ok:${this.value}` } }
const bad: Failure = { _tag: "Failure", op: "bad", error: "e", describe() { return `bad:${this.error}` } }
console.log(run(step(ok)), run(step(bad)), asEffect(bad).describe(), run(Symbol("s")))
