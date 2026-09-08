// A layout a value of another layout is written into by having the members
// and not the offsets is a view from then on: every value of it a witness
// carrying the value and a table of its members, a data member read and
// written through the table's entries, a method through the entry bound to
// the value. `class FiberImpl implements Fiber` into a `Fiber` is the shape
// of it, and so is a wider literal, and so is a view into a narrower view.
// The decision is made where the assignment is and holds for the program.
interface Named { readonly name: string; describe(): string }
interface Fiber extends Named {
  readonly id: number
  interrupted: boolean
}
class FiberImpl implements Fiber {
  readonly id: number
  readonly name: string
  interrupted = false
  readonly extra = true
  constructor(id: number, name: string) { this.id = id; this.name = name }
  describe(): string { return `${this.name}#${this.id}${this.interrupted ? "!" : ""}` }
}
const lit: Fiber = { id: 9, name: "lit", interrupted: false, describe() { return `lit:${this.id}` } }
const f: Fiber = new FiberImpl(1, "main")
const fs: Fiber[] = [new FiberImpl(2, "a"), f, lit]
function show(x: Fiber): string { return `${x.id}:${x.describe()}` }
function named(n: Named): string { return n.describe() }
for (const x of fs) x.interrupted = true
console.log(fs.map(show).join(","), named(f), named(lit), f === fs[1], f.name)
const wide = { id: 3, name: "w", interrupted: false, describe() { return "wide" }, more: 1 }
const asFiber: Fiber = wide
asFiber.interrupted = true
console.log(show(asFiber), wide.interrupted, wide.more)
