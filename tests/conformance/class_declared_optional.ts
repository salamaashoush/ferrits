// A field written `declare label?: string` defines nothing, so an object has
// the property only once something writes it, through any view that asks.
class S { side: number; declare label?: string; constructor(s: number, l?: string) { this.side = s; if (l !== undefined) this.label = l } }
const a = new S(1), b = new S(2, "b")
console.log(Object.keys(a), Object.keys(b), JSON.stringify(a), a, b, "label" in a)
class T { side = 1; label?: string }
console.log(new T(), Object.keys(new T()))
const t = new T()
console.log("label" in t, "label" in b)
t.label = "x"; delete t.label
console.log("label" in t, t)
interface Sq { readonly side: number; readonly label?: string }
class V implements Sq {
  side: number
  declare label?: string
  constructor(s: number, l?: string) { this.side = s; if (l !== undefined) this.label = l }
}
const xs: Sq[] = [new V(1), new V(2, "b")]
console.log(JSON.stringify(xs), xs.map((x) => Object.keys(x)), xs)
