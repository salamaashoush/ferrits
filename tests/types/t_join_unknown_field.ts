// A name on both sides of an `&` is the intersection of the two types, and
// `T & unknown` is `T`. That is a rule about the types rather than about a
// value of one sitting in a slot of the other: an array of layouts does not
// cross into an `unknown` cell, and here it need not, the join's field being
// the array. Effect's `Constraint` declares `"~type.parameters": any` under
// every schema that says which parameters it has.
interface Constraint {
  readonly parameters: unknown
  readonly type: unknown
  readonly tag: string
}
interface Codec<P extends ReadonlyArray<{ readonly n: number }>> {
  readonly parameters: P
  readonly type: string
  readonly tag: string
}
type Both = Codec<ReadonlyArray<{ readonly n: number }>> & Constraint
type Other = Constraint & Codec<ReadonlyArray<{ readonly n: number }>>
const b: Both = { parameters: [{ n: 1 }, { n: 2 }], type: "num", tag: "t" }
const o: Other = { parameters: [], type: "str", tag: "u" }
const count = (c: Both): number => c.parameters.length
console.log(count(b), b.type.toUpperCase(), o.parameters.length, o.type, o.tag)
