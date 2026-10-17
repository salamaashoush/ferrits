// Effect's `Pipeable.Class`: a function whose prototype is set, answered by
// a call that does nothing else, and extended through a namespace import.
// The class is laid out while compiling, and `pipe`'s `this` is the
// receiver's type at every level of the hierarchy, as it is in `tsc`.
import * as Pipeable from "./pipeable.ts"
class Box extends Pipeable.Class {
  readonly value: number
  constructor(value: number) { super(); this.value = value }
  double() { return this.value * 2 }
}
class Tagged extends Box { readonly tag = "t" }
const b = new Box(21)
const t = new Tagged(4)
console.log(b.pipe((x) => x.double()), t.pipe((x) => `${x.tag}${x.double()}`), b, t, Object.keys(t))
const p: Pipeable.Pipeable = t
console.log(p.pipe((x) => typeof x))
