// `Object.create(P)` with `P` a module's `const`: `P` is laid out as a class
// whose prototype slots are its properties, and an object made out of it
// holds what the program writes onto it next. A name written under a
// condition, or at only some of the places `P` is created, is absent until
// written. One prototype is imported, which is how Effect's are spread over
// files.
import { ShapeProto, NoneProto, type Shape } from "./proto.ts"

interface Circle extends Shape { readonly r: number }
interface Square extends Shape { readonly side: number; readonly label?: string }

const CircleProto = {
  ...ShapeProto,
  area(this: Circle) { return Math.round(Math.PI * this.r * this.r) },
}
const circle = (r: number): Circle => {
  const self = Object.create(CircleProto)
  self._tag = "Circle"
  self.r = r
  return self
}
const SquareProto = {
  describe: ShapeProto.describe,
  area(this: Square) { return this.side * this.side },
}
function square(side: number, label?: string): Square {
  const self = Object.create(SquareProto)
  self._tag = "Square"
  self.side = side
  if (label !== undefined) self.label = label
  return self
}
const labelled = (side: number): Square => {
  const self = Object.create(SquareProto)
  self._tag = "Square"
  self.side = side
  self.label = `#${side}`
  return self
}
const none = Object.create(NoneProto)
const raw = () => { const o = Object.create(CircleProto); o._tag = "Raw"; o.r = 1; return o }

const shapes: Shape[] = [circle(2), square(3), labelled(4), square(5, "five")]
for (const s of shapes) console.log(s.describe(), s.area(), Object.keys(s))
console.log(JSON.stringify(shapes))
console.log(shapes)
console.log(raw().area(), raw().describe(), raw().kind, raw()._tag)
console.log(none._tag, String(none), Object.keys(none), none)
