// A layout goes under a sum's member by conversion where a retag would have
// kept a pointer the member cannot read: a layout into the view the sum
// names, a class into that view. Each member of a sum, and each member of a
// discriminated union, converts on its own way in.
interface Effect { readonly op: string; describe(): string }
interface Failure extends Effect { readonly error: string }
interface Success extends Effect { readonly value: number }
class Fail implements Failure {
  readonly op = "fail"
  readonly error: string
  constructor(error: string) { this.error = error }
  describe() { return `fail:${this.error}` }
}
type Exit = Failure | Success
type Step = symbol | Effect
function step(e: Exit): Step { return e }
function run(s: Step): string { return typeof s === "symbol" ? "sym" : s.describe() }
const ok: Success = { op: "ok", value: 1, describe() { return `ok:${this.value}` } }
console.log(run(step(new Fail("x"))), run(step(ok)), run(Symbol("s")))
